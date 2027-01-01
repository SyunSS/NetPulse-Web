use std::collections::{HashSet, VecDeque};
use std::fs::{self, DirBuilder};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tokio::io::AsyncBufReadExt;
use tokio::process::{Child, Command};
use tracing::{debug, warn};

use super::types::{BrowserError, BrowserOptions};

static ACTIVE_PROFILES: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

struct ProfileGuard {
    path: PathBuf,
}

impl ProfileGuard {
    fn acquire(path: PathBuf) -> Result<Self, BrowserError> {
        let profiles = ACTIVE_PROFILES.get_or_init(|| Mutex::new(HashSet::new()));
        let mut active = profiles.lock().unwrap();
        if !active.insert(path.clone()) {
            return Err(BrowserError::ProfileInUse(path));
        }
        Ok(Self { path })
    }
}

impl Drop for ProfileGuard {
    fn drop(&mut self) {
        if let Some(profiles) = ACTIVE_PROFILES.get() {
            profiles.lock().unwrap().remove(&self.path);
        }
    }
}

pub(crate) struct ProfileLease {
    dir: PathBuf,
    remove_on_shutdown: bool,
    guard: Mutex<Option<ProfileGuard>>,
}

impl ProfileLease {
    pub(crate) fn acquire(user_data_dir: Option<PathBuf>) -> Result<Self, BrowserError> {
        let (dir, remove_on_shutdown) = match user_data_dir {
            Some(dir) => {
                fs::create_dir_all(&dir)?;
                (dir, false)
            }
            None => {
                let dir =
                    std::env::temp_dir().join(format!("netpulse-browser-{}", uuid::Uuid::new_v4()));
                DirBuilder::new().mode(0o700).create(&dir)?;
                (dir, true)
            }
        };
        let dir = fs::canonicalize(&dir)?;
        let guard = ProfileGuard::acquire(dir.clone())?;
        if let Some(pid) = live_singleton_pid(&dir) {
            debug!("profile {} 已被进程 {} 占用", dir.display(), pid);
            return Err(BrowserError::ProfileInUse(dir));
        }
        Ok(Self {
            dir,
            remove_on_shutdown,
            guard: Mutex::new(Some(guard)),
        })
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    fn release_guard(&self) {
        self.guard.lock().unwrap().take();
    }

    async fn remove_dir(&self) -> Vec<String> {
        if !self.remove_on_shutdown {
            return Vec::new();
        }
        let mut last_error = None;
        for _ in 0..20 {
            match fs::remove_dir_all(&self.dir) {
                Ok(()) => return Vec::new(),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
                Err(error) => {
                    last_error = Some(error);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
        vec![format!(
            "删除临时 profile {} 失败: {}",
            self.dir.display(),
            last_error
                .map(|error| error.to_string())
                .unwrap_or_default()
        )]
    }
}

fn live_singleton_pid(profile: &Path) -> Option<u32> {
    let target = fs::read_link(profile.join("SingletonLock")).ok()?;
    let target = target.to_string_lossy();
    let (_, pid_text) = target.rsplit_once('-')?;
    let pid: u32 = pid_text.parse().ok()?;
    let result = unsafe { libc::kill(pid as i32, 0) };
    if result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) {
        Some(pid)
    } else {
        None
    }
}

pub(crate) struct ChromeProcess {
    child: Mutex<Option<Child>>,
    pid: u32,
    profile: ProfileLease,
    ws_url: String,
    closed: AtomicBool,
}

impl ChromeProcess {
    pub(crate) async fn launch(
        options: &BrowserOptions,
        profile: ProfileLease,
    ) -> Result<Self, BrowserError> {
        let active_port_path = profile.dir().join("DevToolsActivePort");
        let prior = fs::read_to_string(&active_port_path).ok();
        let mut command = Command::new(&options.executable);
        command.arg("--no-sandbox");
        command.arg("--disable-gpu");
        command.arg("--no-first-run");
        command.arg("--no-default-browser-check");
        command.arg("--disable-background-networking");
        command.arg("--disable-component-update");
        command.arg("--disable-default-apps");
        command.arg("--disable-sync");
        command.arg("--metrics-recording-only");
        command.arg("--mute-audio");
        command.arg("--hide-scrollbars");
        command.arg("--window-size=1280,800");
        if options.headless {
            command.arg("--headless=new");
        }
        command.arg(format!("--user-data-dir={}", profile.dir().display()));
        command.arg("--remote-debugging-port=0");
        for arg in &options.extra_args {
            command.arg(arg);
        }
        command.arg("about:blank");
        command.stdin(Stdio::null());
        command.stdout(Stdio::null());
        command.stderr(Stdio::piped());
        command.process_group(0);
        command.kill_on_drop(true);

        let mut child = command.spawn().map_err(|error| {
            BrowserError::Launch(format!("{}: {error}", options.executable.display()))
        })?;
        let pid = child
            .id()
            .ok_or_else(|| BrowserError::Launch("Chrome 进程缺少 PID".to_string()))?;
        let stderr_tail = Arc::new(Mutex::new(VecDeque::new()));
        if let Some(stderr) = child.stderr.take() {
            let tail = Arc::clone(&stderr_tail);
            tokio::spawn(async move {
                let mut lines = tokio::io::BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let mut tail = tail.lock().unwrap();
                    if tail.len() >= 100 {
                        tail.pop_front();
                    }
                    tail.push_back(line);
                }
            });
        }

        let deadline = tokio::time::Instant::now() + options.launch_timeout;
        let ws_url = loop {
            if let Some(status) = child.try_wait()? {
                let tail = stderr_text(&stderr_tail);
                cleanup_failed_launch(&mut child, pid, &profile, options.shutdown_timeout).await;
                return Err(BrowserError::Launch(format!(
                    "Chrome 提前退出: {status}; stderr: {tail}"
                )));
            }
            if let Ok(text) = fs::read_to_string(&active_port_path) {
                if let Some((port, path)) =
                    parse_active_port(&text, pid).filter(|_| Some(&text) != prior.as_ref())
                {
                    break format!("ws://127.0.0.1:{port}{path}");
                }
            }
            if tokio::time::Instant::now() >= deadline {
                let tail = stderr_text(&stderr_tail);
                cleanup_failed_launch(&mut child, pid, &profile, options.shutdown_timeout).await;
                return Err(BrowserError::Timeout(format!(
                    "等待 DevToolsActivePort 超时; stderr: {tail}"
                )));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        };

        Ok(Self {
            child: Mutex::new(Some(child)),
            pid,
            profile,
            ws_url,
            closed: AtomicBool::new(false),
        })
    }

    pub(crate) fn pid(&self) -> u32 {
        self.pid
    }

    pub(crate) fn profile_dir(&self) -> &Path {
        self.profile.dir()
    }

    pub(crate) fn websocket_url(&self) -> Result<String, BrowserError> {
        Ok(self.ws_url.clone())
    }

    pub(crate) async fn cleanup(&self, timeout: Duration) -> Vec<String> {
        let mut errors = Vec::new();
        let child = self.child.lock().unwrap().take();
        if let Some(mut child) = child {
            let exited = matches!(
                tokio::time::timeout(timeout.min(Duration::from_secs(2)), child.wait()).await,
                Ok(Ok(_))
            );
            if !exited {
                unsafe {
                    libc::kill(-(self.pid as i32), libc::SIGTERM);
                }
                let deadline = tokio::time::Instant::now() + timeout;
                let mut exited = false;
                while tokio::time::Instant::now() < deadline {
                    match child.try_wait() {
                        Ok(Some(_)) => {
                            exited = true;
                            break;
                        }
                        Ok(None) => tokio::time::sleep(Duration::from_millis(25)).await,
                        Err(error) => {
                            errors.push(format!("等待浏览器退出失败: {error}"));
                            break;
                        }
                    }
                }
                if !exited {
                    unsafe {
                        libc::kill(-(self.pid as i32), libc::SIGKILL);
                    }
                    if let Err(error) = child.wait().await {
                        errors.push(format!("回收浏览器进程失败: {error}"));
                    }
                }
            }
        }

        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let pids: Vec<_> = profile_processes(self.profile.dir())
                .into_iter()
                .filter(|pid| unsafe { libc::getpgid(*pid as i32) } == self.pid as i32)
                .collect();
            if pids.is_empty() {
                break;
            }
            unsafe {
                libc::kill(-(self.pid as i32), libc::SIGKILL);
            }
            if tokio::time::Instant::now() >= deadline {
                errors.push(format!("profile 仍有残留进程: {pids:?}"));
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        errors.extend(self.profile.remove_dir().await);
        self.profile.release_guard();
        self.closed.store(true, Ordering::SeqCst);
        errors
    }

    pub(crate) fn emergency_cleanup(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        unsafe {
            libc::kill(-(self.pid as i32), libc::SIGKILL);
        }
        if let Some(mut child) = self.child.lock().unwrap().take() {
            let _ = child.start_kill();
        }
        if self.profile.remove_on_shutdown {
            if let Err(error) = fs::remove_dir_all(self.profile.dir()) {
                debug!("释放 profile 目录失败: {error}");
            }
        }
        self.profile.release_guard();
    }
}

impl Drop for ChromeProcess {
    fn drop(&mut self) {
        self.emergency_cleanup();
    }
}

fn parse_active_port(text: &str, expected_pid: u32) -> Option<(u16, String)> {
    let mut lines = text.trim().split('\n');
    let port = lines.next()?.trim().parse::<u16>().ok()?;
    let path = lines.next()?.trim().to_string();
    if !path.starts_with("/devtools/browser/") {
        return None;
    }
    if !Path::new(&format!("/proc/{expected_pid}")).exists() {
        return None;
    }
    Some((port, path))
}

fn stderr_text(tail: &Arc<Mutex<VecDeque<String>>>) -> String {
    tail.lock()
        .unwrap()
        .iter()
        .rev()
        .take(8)
        .cloned()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join(" | ")
}

async fn cleanup_failed_launch(
    child: &mut Child,
    pid: u32,
    profile: &ProfileLease,
    timeout: Duration,
) {
    unsafe {
        libc::kill(-(pid as i32), libc::SIGTERM);
    }
    let deadline = tokio::time::Instant::now() + timeout.min(Duration::from_secs(2));
    while tokio::time::Instant::now() < deadline {
        if matches!(child.try_wait(), Ok(Some(_))) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    unsafe {
        libc::kill(-(pid as i32), libc::SIGKILL);
    }
    let _ = child.wait().await;
    let _ = profile.remove_dir().await;
    profile.release_guard();
}

pub(crate) fn profile_processes(profile: &Path) -> Vec<u32> {
    let needle = format!("--user-data-dir={}", profile.display());
    let self_pid = std::process::id();
    let mut pids = Vec::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return pids;
    };
    for entry in entries.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        if pid == self_pid {
            continue;
        }
        let Ok(cmdline) = fs::read(format!("/proc/{pid}/cmdline")) else {
            continue;
        };
        let joined = String::from_utf8_lossy(&cmdline).replace('\0', " ");
        if joined.contains(&needle) {
            pids.push(pid);
        }
    }
    pids
}

pub(crate) fn warn_cleanup_errors(errors: &[String]) {
    for error in errors {
        warn!("{error}");
    }
}
