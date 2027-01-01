use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::process::{Child, Command};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::capture::video::VideoCaptureConfig;
use crate::measurement::model::{
    AttemptStatus, CreateTaskRequest, InvalidReason, Mode, PlaybackState, ReasonCode,
    RetryTaskRequest, SampleStatus, TaskStatus, TaskType, Validity,
};
use crate::measurement::repository::{
    create_task as create_measurement_task, ensure_schema, read_task_detail, read_task_results,
    set_task_status,
};
use crate::v2::executor::TaskExecutor;
use crate::v2::lifecycle;

use super::attempt;
use super::config::{BrowserLaunchSpec, ExecutorConfig, PingSpec, VideoPoolSpec, WebsitePoolSpec};
use super::engine::Executor;
use super::store;

static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn chrome_path() -> PathBuf {
    std::env::var("NETPULSE_CHROME_PATH")
        .or_else(|_| std::env::var("CHROME_PATH"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/home/fjgt/.local/bin/google-chrome"))
}

fn repo_root() -> PathBuf {
    let mut candidates = vec![std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))];
    candidates.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")));
    for mut candidate in candidates {
        loop {
            if candidate.join("tests/fixtures/server.mjs").exists() {
                return candidate;
            }
            if !candidate.pop() {
                break;
            }
        }
    }
    panic!("未找到 tests/fixtures/server.mjs");
}

fn base_config() -> ExecutorConfig {
    let chrome = chrome_path();
    let launch = BrowserLaunchSpec {
        executable: chrome.clone(),
        headless: true,
        extra_args: vec!["--no-proxy-server".to_string()],
        launch_timeout: Duration::from_secs(15),
        shutdown_timeout: Duration::from_secs(8),
    };
    ExecutorConfig {
        task_concurrency: 2,
        light_concurrency: 1,
        browser_concurrency: 1,
        queued_task_limit: 8,
        item_timeout: Duration::from_secs(60),
        cancel_grace: Duration::from_secs(2),
        shutdown_timeout: Duration::from_secs(8),
        allow_private_targets: true,
        http_connect_timeout: Duration::from_secs(3),
        website: WebsitePoolSpec {
            hosts: 1,
            launch: launch.clone(),
        },
        video: VideoPoolSpec {
            hosts: 1,
            launch,
            user_data_dir: None,
            login_profile_root: None,
            capture: VideoCaptureConfig::new(),
        },
        video_platforms: Vec::new(),
        ping: PingSpec {
            executable: PathBuf::from("/usr/bin/ping"),
            probe_interval: Duration::from_millis(50),
            reply_timeout: Duration::from_millis(500),
        },
    }
}

async fn temporary_pool() -> (PathBuf, SqlitePool) {
    let path = std::env::temp_dir().join(format!(
        "netpulse-executor-{}-{}.sqlite",
        std::process::id(),
        Uuid::new_v4().simple()
    ));
    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await
        .expect("临时 SQLite 初始化失败");
    sqlx::query("PRAGMA journal_mode=WAL;")
        .execute(&pool)
        .await
        .expect("WAL 初始化失败");
    ensure_schema(&pool).await.expect("v2 schema 初始化失败");
    (path, pool)
}

async fn cleanup_database(path: PathBuf, pool: SqlitePool) {
    pool.close().await;
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(format!("{}-wal", path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", path.display()));
}

async fn wait_for<F, Fut>(timeout: Duration, mut condition: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if condition().await {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn wait_task_status(pool: &SqlitePool, task_id: &str, expected: TaskStatus) -> bool {
    wait_for(Duration::from_secs(60), || async {
        read_task_detail(pool, task_id)
            .await
            .map(|detail| detail.task.status == expected)
            .unwrap_or(false)
    })
    .await
}

async fn create_queued(
    pool: &SqlitePool,
    task_type: TaskType,
    mode: Mode,
    target: &str,
    max_attempts: u32,
) -> String {
    let detail = create_measurement_task(
        pool,
        "user-1",
        &CreateTaskRequest {
            task_type: Some(task_type),
            mode: Some(mode),
            targets: Some(vec![target.to_string()]),
            repeat_count: Some(1),
            max_attempts: Some(max_attempts),
            metric_ids: None,
        },
        &attempt::now_utc(),
    )
    .await
    .expect("创建任务失败");
    detail.task.task_id
}

async fn create_queued_targets(
    pool: &SqlitePool,
    task_type: TaskType,
    mode: Mode,
    targets: &[String],
    repeat_count: u32,
    max_attempts: u32,
) -> String {
    let detail = create_measurement_task(
        pool,
        "user-1",
        &CreateTaskRequest {
            task_type: Some(task_type),
            mode: Some(mode),
            targets: Some(targets.to_vec()),
            repeat_count: Some(repeat_count),
            max_attempts: Some(max_attempts),
            metric_ids: None,
        },
        &attempt::now_utc(),
    )
    .await
    .expect("创建任务失败");
    detail.task.task_id
}

struct FixtureServer {
    child: Child,
    url: String,
}

impl FixtureServer {
    async fn start() -> Self {
        let root = repo_root();
        let state_file = std::env::temp_dir().join(format!(
            "np-executor-fixture-{}-{}.json",
            std::process::id(),
            Uuid::new_v4().simple()
        ));
        let mut command = Command::new("node");
        command
            .current_dir(&root)
            .arg("tests/fixtures/server.mjs")
            .arg("--port")
            .arg("0")
            .arg("--state-file")
            .arg(&state_file)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = command.spawn().expect("启动 fixture 服务失败");
        let stdout = child.stdout.take().expect("fixture 服务缺少 stdout");
        let mut lines = BufReader::new(stdout).lines();
        let url = tokio::time::timeout(Duration::from_secs(180), async {
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(index) = line.find("url=") {
                    let rest = &line[index + 4..];
                    let candidate = rest.split_whitespace().next().unwrap_or_default();
                    if candidate.starts_with("http://") {
                        return candidate.to_string();
                    }
                }
            }
            panic!("fixture 服务未输出监听地址");
        })
        .await
        .expect("等待 fixture 服务超时");
        Self { child, url }
    }

    async fn stop(mut self) {
        let _ = self.child.kill().await;
        let _ = self.child.wait().await;
    }
}

fn response(body: &[u8]) -> Vec<u8> {
    let mut result = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    result.extend_from_slice(body);
    result
}

fn looks_like_http_prefix(buffer: &[u8]) -> bool {
    const METHODS: [&[u8]; 8] = [
        b"GET ",
        b"POST ",
        b"HEAD ",
        b"PUT ",
        b"DELETE ",
        b"OPTIONS ",
        b"PATCH ",
        b"CONNECT ",
    ];
    METHODS.iter().any(|method| {
        let shared = buffer.len().min(method.len());
        buffer[..shared] == method[..shared]
    })
}

async fn read_request(stream: &mut tokio::net::TcpStream) -> Option<Vec<u8>> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 2048];
    loop {
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return None,
            Ok(read) => {
                buffer.extend_from_slice(&chunk[..read]);
                if !looks_like_http_prefix(&buffer) {
                    return None;
                }
                if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                    buffer.truncate(position + 4);
                    return Some(buffer);
                }
                if buffer.len() > 65_536 {
                    return None;
                }
            }
        }
    }
}

async fn spawn_flaky_server() -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定本地端口失败");
    let address = listener.local_addr().expect("读取本地端口失败");
    let accepted = Arc::new(AtomicUsize::new(0));
    let accepted_clone = accepted.clone();
    let handle = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let accepted = accepted_clone.clone();
            tokio::spawn(async move {
                if read_request(&mut stream).await.is_none() {
                    return;
                }
                let index = accepted.fetch_add(1, Ordering::SeqCst);
                if index == 0 {
                    drop(stream);
                    return;
                }
                let _ = stream.write_all(&response(&vec![7u8; 4096])).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    (format!("http://{address}/file.bin"), handle)
}

async fn spawn_concurrency_server(
    delay: Duration,
) -> (String, Arc<AtomicUsize>, Arc<AtomicUsize>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定本地端口失败");
    let address = listener.local_addr().expect("读取本地端口失败");
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let active_clone = active.clone();
    let peak_clone = peak.clone();
    let handle = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let active = active_clone.clone();
            let peak = peak_clone.clone();
            tokio::spawn(async move {
                if read_request(&mut stream).await.is_none() {
                    return;
                }
                let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(current, Ordering::SeqCst);
                tokio::time::sleep(delay).await;
                active.fetch_sub(1, Ordering::SeqCst);
                let _ = stream.write_all(&response(&vec![3u8; 2048])).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    (format!("http://{address}/file.bin"), active, peak, handle)
}

#[derive(Default)]
struct TrackerState {
    active: HashMap<String, usize>,
    peak: HashMap<String, usize>,
    requests: Vec<String>,
    global_active: usize,
    global_peak: usize,
}

#[derive(Default)]
struct RequestTracker {
    state: Mutex<TrackerState>,
}

impl RequestTracker {
    fn enter(&self, path: &str) {
        let mut state = self.state.lock().expect("请求跟踪锁失效");
        state.requests.push(path.to_string());
        let active = state.active.entry(path.to_string()).or_insert(0);
        *active += 1;
        let current = *active;
        let peak = state.peak.entry(path.to_string()).or_insert(0);
        if current > *peak {
            *peak = current;
        }
        state.global_active += 1;
        if state.global_active > state.global_peak {
            state.global_peak = state.global_active;
        }
    }

    fn leave(&self, path: &str) {
        let mut state = self.state.lock().expect("请求跟踪锁失效");
        if let Some(active) = state.active.get_mut(path) {
            *active = active.saturating_sub(1);
        }
        state.global_active = state.global_active.saturating_sub(1);
    }

    fn global_peak(&self) -> usize {
        self.state.lock().expect("请求跟踪锁失效").global_peak
    }

    fn peak_for(&self, path: &str) -> usize {
        self.state
            .lock()
            .expect("请求跟踪锁失效")
            .peak
            .get(path)
            .copied()
            .unwrap_or(0)
    }

    fn requests(&self) -> Vec<String> {
        self.state.lock().expect("请求跟踪锁失效").requests.clone()
    }
}

fn request_path(request: &[u8]) -> String {
    let text = String::from_utf8_lossy(request);
    text.lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or_default()
        .to_string()
}

async fn spawn_tracking_server(delay: Duration) -> (String, Arc<RequestTracker>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定本地端口失败");
    let address = listener.local_addr().expect("读取本地端口失败");
    let tracker = Arc::new(RequestTracker::default());
    let tracker_clone = tracker.clone();
    let handle = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let tracker = tracker_clone.clone();
            tokio::spawn(async move {
                let Some(request) = read_request(&mut stream).await else {
                    return;
                };
                let path = request_path(&request);
                tracker.enter(&path);
                tokio::time::sleep(delay).await;
                let _ = stream.write_all(&response(&vec![3u8; 2048])).await;
                let _ = stream.shutdown().await;
                tracker.leave(&path);
            });
        }
    });
    (format!("http://{address}"), tracker, handle)
}

async fn spawn_throttled_server() -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定本地端口失败");
    let address = listener.local_addr().expect("读取本地端口失败");
    let handle = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                if read_request(&mut stream).await.is_none() {
                    return;
                }
                let total: usize = 10_000_000;
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                );
                if stream.write_all(header.as_bytes()).await.is_err() {
                    return;
                }
                let chunk = vec![5u8; 1024];
                for _ in 0..total / 1024 {
                    if stream.write_all(&chunk).await.is_err() {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                let _ = stream.shutdown().await;
            });
        }
    });
    (format!("http://{address}/slow.bin"), handle)
}

async fn start_executor(pool: SqlitePool, config: ExecutorConfig) -> Arc<Executor> {
    let executor = Arc::new(Executor::new(pool, config).expect("构造执行器失败"));
    executor.start().await.expect("启动执行器失败");
    executor
}

async fn latest_attempt(pool: &SqlitePool, task_id: &str) -> crate::measurement::model::Attempt {
    let results = read_task_results(pool, task_id, &attempt::now_utc())
        .await
        .expect("读取结果失败");
    let item = &results.tasks[0].items[0];
    item.attempts.last().cloned().expect("Item 缺少 Attempt")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn download_task_completes_with_real_capture_and_samples() {
    let _guard = TEST_LOCK.lock().await;
    let (path, pool) = temporary_pool().await;
    let (url, _active, _peak, server) = spawn_concurrency_server(Duration::from_millis(10)).await;
    let task_id = create_queued(
        &pool,
        TaskType::Download,
        Mode::Quick,
        &format!("{url}?case=success"),
        1,
    )
    .await;
    let executor = start_executor(pool.clone(), base_config()).await;
    let _ = executor.submit_task(&task_id).await;
    assert!(wait_task_status(&pool, &task_id, TaskStatus::Completed).await);
    let results = read_task_results(&pool, &task_id, &attempt::now_utc())
        .await
        .expect("读取结果失败");
    let task = &results.tasks[0].task;
    assert_eq!(task.execution.completed, 1);
    assert_eq!(task.execution.failed, 0);
    let attempt = &results.tasks[0].items[0].attempts[0];
    assert_eq!(attempt.status, AttemptStatus::Completed);
    assert_eq!(attempt.samples.len(), task.metric_ids.len());
    assert!(attempt
        .samples
        .iter()
        .any(|sample| sample.status == SampleStatus::Observed));
    assert!(attempt
        .samples
        .iter()
        .all(|sample| task.metric_ids.contains(&sample.metric_id)));
    server.abort();
    executor.shutdown().await.expect("关闭执行器失败");
    cleanup_database(path, pool).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_capture_is_not_counted_as_completed() {
    let _guard = TEST_LOCK.lock().await;
    let (path, pool) = temporary_pool().await;
    let (url, server) = spawn_flaky_server().await;
    let task_id = create_queued(&pool, TaskType::Download, Mode::Quick, &url, 2).await;
    let executor = start_executor(pool.clone(), base_config()).await;
    let _ = executor.submit_task(&task_id).await;
    assert!(wait_task_status(&pool, &task_id, TaskStatus::Completed).await);
    let results = read_task_results(&pool, &task_id, &attempt::now_utc())
        .await
        .expect("读取结果失败");
    let task = &results.tasks[0].task;
    assert_eq!(task.execution.failed, 1);
    assert_eq!(task.execution.completed, 0);
    assert_eq!(task.completeness.numerator, 0);
    let attempt = &results.tasks[0].items[0].attempts[0];
    assert_eq!(attempt.status, AttemptStatus::Failed);
    assert!(attempt.error.is_some());
    assert_eq!(attempt.samples.len(), task.metric_ids.len());
    assert!(attempt
        .samples
        .iter()
        .any(|sample| sample.status == SampleStatus::CollectionFailed));
    server.abort();
    executor.shutdown().await.expect("关闭执行器失败");
    cleanup_database(path, pool).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retry_claims_precreated_running_attempt_and_succeeds() {
    let _guard = TEST_LOCK.lock().await;
    let (path, pool) = temporary_pool().await;
    let (url, server) = spawn_flaky_server().await;
    let executor = start_executor(pool.clone(), base_config()).await;
    let trait_handle: Arc<dyn TaskExecutor> = executor.clone();
    let detail = lifecycle::create_task(
        &pool,
        Some(&trait_handle),
        "user-1",
        &CreateTaskRequest {
            task_type: Some(TaskType::Download),
            mode: Some(Mode::Quick),
            targets: Some(vec![url]),
            repeat_count: Some(1),
            max_attempts: Some(2),
            metric_ids: None,
        },
        &attempt::now_utc(),
    )
    .await
    .expect("创建任务失败");
    let task_id = detail.task.task_id.clone();
    assert!(wait_task_status(&pool, &task_id, TaskStatus::Completed).await);
    let first = latest_attempt(&pool, &task_id).await;
    assert_eq!(first.status, AttemptStatus::Failed);

    lifecycle::retry_task(
        &pool,
        Some(&trait_handle),
        "user-1",
        &task_id,
        &RetryTaskRequest {
            item_ids: Vec::new(),
        },
        &attempt::now_utc(),
    )
    .await
    .expect("按失败项重试失败");

    assert!(
        wait_for(Duration::from_secs(30), || async {
            let results = match read_task_results(&pool, &task_id, &attempt::now_utc()).await {
                Ok(results) => results,
                Err(_) => return false,
            };
            let item = &results.tasks[0].items[0];
            item.attempts.len() == 2
                && item
                    .attempts
                    .last()
                    .is_some_and(|attempt| attempt.status != AttemptStatus::Running)
        })
        .await
    );
    let results = read_task_results(&pool, &task_id, &attempt::now_utc())
        .await
        .expect("读取结果失败");
    let item = &results.tasks[0].items[0];
    assert_eq!(item.attempts.len(), 2);
    assert_eq!(item.attempts[1].kind, "retry");
    assert_eq!(item.attempts[1].sequence, 2);
    assert_eq!(
        item.attempts[1].retry_of_attempt_id.as_deref(),
        Some(item.attempts[0].attempt_id.as_str())
    );
    assert_eq!(item.attempts[1].status, AttemptStatus::Completed);
    assert_eq!(results.tasks[0].task.status, TaskStatus::Completed);
    server.abort();
    executor.shutdown().await.expect("关闭执行器失败");
    cleanup_database(path, pool).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_propagates_token_and_keeps_cancelled_evidence() {
    let _guard = TEST_LOCK.lock().await;
    let (path, pool) = temporary_pool().await;
    let (url, server) = spawn_throttled_server().await;
    let executor = start_executor(pool.clone(), base_config()).await;
    let trait_handle: Arc<dyn TaskExecutor> = executor.clone();
    let detail = lifecycle::create_task(
        &pool,
        Some(&trait_handle),
        "user-1",
        &CreateTaskRequest {
            task_type: Some(TaskType::Download),
            mode: Some(Mode::Quick),
            targets: Some(vec![url]),
            repeat_count: Some(1),
            max_attempts: Some(1),
            metric_ids: None,
        },
        &attempt::now_utc(),
    )
    .await
    .expect("创建任务失败");
    let task_id = detail.task.task_id.clone();
    assert!(
        wait_for(Duration::from_secs(20), || async {
            read_task_detail(&pool, &task_id)
                .await
                .ok()
                .and_then(|detail| detail.items[0].latest_attempt_id.clone())
                .is_some()
        })
        .await
    );
    let cancelled = lifecycle::cancel_task(
        &pool,
        Some(&trait_handle),
        "user-1",
        &task_id,
        &attempt::now_utc(),
    )
    .await
    .expect("取消任务失败");
    assert_eq!(cancelled.task.status, TaskStatus::Cancelled);
    assert!(
        wait_for(Duration::from_secs(20), || async {
            let results = match read_task_results(&pool, &task_id, &attempt::now_utc()).await {
                Ok(results) => results,
                Err(_) => return false,
            };
            results.tasks[0].items[0]
                .attempts
                .last()
                .is_some_and(|attempt| attempt.status != AttemptStatus::Running)
        })
        .await
    );
    let attempt = latest_attempt(&pool, &task_id).await;
    assert_eq!(attempt.status, AttemptStatus::Cancelled);
    assert_eq!(attempt.validity, Validity::Invalid);
    assert!(attempt
        .invalid_reasons
        .contains(&crate::measurement::model::InvalidReason::CanceledPartial));
    assert_eq!(
        attempt.error.as_ref().map(|error| error.code.as_str()),
        Some("canceled_by_user")
    );
    let results = read_task_results(&pool, &task_id, &attempt::now_utc())
        .await
        .expect("读取结果失败");
    let task = &results.tasks[0].task;
    assert_eq!(attempt.samples.len(), task.metric_ids.len());
    assert!(attempt
        .samples
        .iter()
        .all(|sample| sample.status != SampleStatus::Observed || sample.value.is_some()));
    server.abort();
    executor.shutdown().await.expect("关闭执行器失败");
    cleanup_database(path, pool).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_target_is_blocked_without_network_access() {
    let _guard = TEST_LOCK.lock().await;
    let (path, pool) = temporary_pool().await;
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定本地端口失败");
    let address = listener.local_addr().expect("读取本地端口失败");
    let accepts = Arc::new(AtomicUsize::new(0));
    let accept_clone = accepts.clone();
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            accept_clone.fetch_add(1, Ordering::SeqCst);
            drop(stream);
        }
    });
    let mut config = base_config();
    config.allow_private_targets = false;
    let task_id = create_queued(
        &pool,
        TaskType::Download,
        Mode::Quick,
        &format!("http://{address}/private.bin"),
        1,
    )
    .await;
    let executor = start_executor(pool.clone(), config).await;
    let _ = executor.submit_task(&task_id).await;
    assert!(wait_task_status(&pool, &task_id, TaskStatus::Completed).await);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(accepts.load(Ordering::SeqCst), 0);
    let results = read_task_results(&pool, &task_id, &attempt::now_utc())
        .await
        .expect("读取结果失败");
    let task = &results.tasks[0].task;
    assert_eq!(task.completeness.numerator, 0);
    let attempt = &results.tasks[0].items[0].attempts[0];
    assert_eq!(attempt.status, AttemptStatus::Completed);
    assert!(attempt.error.is_none());
    assert_eq!(attempt.samples.len(), task.metric_ids.len());
    assert!(attempt.samples.iter().all(|sample| {
        sample.status == SampleStatus::Blocked
            && sample
                .reason
                .as_ref()
                .is_some_and(|reason| reason.code == ReasonCode::PolicyBlocked)
    }));
    server.abort();
    executor.shutdown().await.expect("关闭执行器失败");
    cleanup_database(path, pool).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn light_concurrency_is_bounded_and_real() {
    let _guard = TEST_LOCK.lock().await;
    let (path, pool) = temporary_pool().await;
    let (url, _active, peak, server) = spawn_concurrency_server(Duration::from_millis(250)).await;
    let mut config = base_config();
    config.task_concurrency = 2;
    config.light_concurrency = 1;
    config.browser_concurrency = 1;
    let executor = start_executor(pool.clone(), config).await;
    let first = create_queued(
        &pool,
        TaskType::Download,
        Mode::Quick,
        &format!("{url}?a=1"),
        1,
    )
    .await;
    let second = create_queued(
        &pool,
        TaskType::Download,
        Mode::Quick,
        &format!("{url}?a=2"),
        1,
    )
    .await;
    let _ = executor.submit_task(&first).await;
    let _ = executor.submit_task(&second).await;
    assert!(wait_task_status(&pool, &first, TaskStatus::Completed).await);
    assert!(wait_task_status(&pool, &second, TaskStatus::Completed).await);
    assert_eq!(peak.load(Ordering::SeqCst), 1);
    server.abort();
    executor.shutdown().await.expect("关闭执行器失败");
    cleanup_database(path, pool).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_task_is_recovered_on_start() {
    let _guard = TEST_LOCK.lock().await;
    let (path, pool) = temporary_pool().await;
    let (url, _active, _peak, server) = spawn_concurrency_server(Duration::from_millis(5)).await;
    let task_id = create_queued(&pool, TaskType::Download, Mode::Quick, &url, 1).await;
    let executor = start_executor(pool.clone(), base_config()).await;
    assert!(wait_task_status(&pool, &task_id, TaskStatus::Completed).await);
    let results = read_task_results(&pool, &task_id, &attempt::now_utc())
        .await
        .expect("读取结果失败");
    assert_eq!(results.tasks[0].task.execution.completed, 1);
    server.abort();
    executor.shutdown().await.expect("关闭执行器失败");
    cleanup_database(path, pool).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn running_attempt_is_failed_as_process_exit_on_recovery() {
    let _guard = TEST_LOCK.lock().await;
    let (path, pool) = temporary_pool().await;
    let task_id = create_queued(
        &pool,
        TaskType::Download,
        Mode::Quick,
        "http://127.0.0.1:9/never-run.bin",
        1,
    )
    .await;
    set_task_status(&pool, &task_id, TaskStatus::Running, &attempt::now_utc())
        .await
        .expect("标记任务 running 失败");
    let task = store::load_task(&pool, &task_id)
        .await
        .expect("读取任务失败")
        .expect("任务不存在");
    let items = store::load_items(&pool, &task_id)
        .await
        .expect("读取任务项失败");
    store::create_initial_attempt(&pool, &task, &items[0].item_id, &attempt::now_utc())
        .await
        .expect("创建 running Attempt 失败");
    let executor = start_executor(pool.clone(), base_config()).await;
    assert!(wait_task_status(&pool, &task_id, TaskStatus::Completed).await);
    let results = read_task_results(&pool, &task_id, &attempt::now_utc())
        .await
        .expect("读取结果失败");
    let task_result = &results.tasks[0].task;
    assert_eq!(task_result.execution.failed, 1);
    assert_eq!(task_result.execution.completed, 0);
    assert_eq!(task_result.completeness.numerator, 0);
    let attempt = &results.tasks[0].items[0].attempts[0];
    assert_eq!(attempt.status, AttemptStatus::Failed);
    assert_eq!(
        attempt.error.as_ref().map(|error| error.code.as_str()),
        Some("process_exit")
    );
    assert_eq!(attempt.samples.len(), task_result.metric_ids.len());
    assert!(attempt.samples.iter().all(|sample| {
        sample.status == SampleStatus::CollectionFailed
            && sample
                .reason
                .as_ref()
                .is_some_and(|reason| reason.code == ReasonCode::ProcessExit)
    }));
    executor.shutdown().await.expect("关闭执行器失败");
    cleanup_database(path, pool).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_continues_unstarted_items_after_failing_interrupted_attempt() {
    let _guard = TEST_LOCK.lock().await;
    let (path, pool) = temporary_pool().await;
    let (url, _active, _peak, server) = spawn_concurrency_server(Duration::from_millis(5)).await;
    let detail = create_measurement_task(
        &pool,
        "user-1",
        &CreateTaskRequest {
            task_type: Some(TaskType::Download),
            mode: Some(Mode::Quick),
            targets: Some(vec![url]),
            repeat_count: Some(2),
            max_attempts: Some(1),
            metric_ids: None,
        },
        &attempt::now_utc(),
    )
    .await
    .expect("创建任务失败");
    let task_id = detail.task.task_id.clone();
    set_task_status(&pool, &task_id, TaskStatus::Running, &attempt::now_utc())
        .await
        .expect("标记任务 running 失败");
    let task = store::load_task(&pool, &task_id)
        .await
        .expect("读取任务失败")
        .expect("任务不存在");
    let items = store::load_items(&pool, &task_id)
        .await
        .expect("读取任务项失败");
    assert_eq!(items.len(), 2);
    store::create_initial_attempt(&pool, &task, &items[0].item_id, &attempt::now_utc())
        .await
        .expect("创建 running Attempt 失败");
    let executor = start_executor(pool.clone(), base_config()).await;
    assert!(wait_task_status(&pool, &task_id, TaskStatus::Completed).await);
    let results = read_task_results(&pool, &task_id, &attempt::now_utc())
        .await
        .expect("读取结果失败");
    let task_result = &results.tasks[0].task;
    assert_eq!(task_result.execution.failed, 1);
    assert_eq!(task_result.execution.completed, 1);
    assert_eq!(task_result.completeness.denominator, 2);
    let interrupted = &results.tasks[0].items[0].attempts[0];
    assert_eq!(interrupted.status, AttemptStatus::Failed);
    assert_eq!(
        interrupted.error.as_ref().map(|error| error.code.as_str()),
        Some("process_exit")
    );
    let resumed = &results.tasks[0].items[1].attempts[0];
    assert_eq!(resumed.status, AttemptStatus::Completed);
    server.abort();
    executor.shutdown().await.expect("关闭执行器失败");
    cleanup_database(path, pool).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_queued_task_prevents_execution_after_start() {
    let _guard = TEST_LOCK.lock().await;
    let (path, pool) = temporary_pool().await;
    let (url, _active, _peak, server) = spawn_concurrency_server(Duration::from_millis(5)).await;
    let task_id = create_queued(&pool, TaskType::Download, Mode::Quick, &url, 1).await;
    let executor = Arc::new(Executor::new(pool.clone(), base_config()).expect("构造执行器失败"));
    let trait_handle: Arc<dyn TaskExecutor> = executor.clone();
    let cancelled = lifecycle::cancel_task(
        &pool,
        Some(&trait_handle),
        "user-1",
        &task_id,
        &attempt::now_utc(),
    )
    .await
    .expect("取消排队任务失败");
    assert_eq!(cancelled.task.status, TaskStatus::Cancelled);
    executor.start().await.expect("启动执行器失败");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let detail = read_task_detail(&pool, &task_id)
        .await
        .expect("读取任务失败");
    assert_eq!(detail.task.status, TaskStatus::Cancelled);
    assert!(detail.items[0].latest_attempt_id.is_none());
    server.abort();
    executor.shutdown().await.expect("关闭执行器失败");
    cleanup_database(path, pool).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ping_task_uses_real_ping_capture() {
    let _guard = TEST_LOCK.lock().await;
    let (path, pool) = temporary_pool().await;
    let task_id = create_queued(&pool, TaskType::Ping, Mode::Quick, "127.0.0.1", 1).await;
    let executor = start_executor(pool.clone(), base_config()).await;
    let _ = executor.submit_task(&task_id).await;
    assert!(wait_task_status(&pool, &task_id, TaskStatus::Completed).await);
    let results = read_task_results(&pool, &task_id, &attempt::now_utc())
        .await
        .expect("读取结果失败");
    let task = &results.tasks[0].task;
    let attempt = &results.tasks[0].items[0].attempts[0];
    assert_eq!(attempt.status, AttemptStatus::Completed);
    assert_eq!(attempt.samples.len(), task.metric_ids.len());
    assert!(attempt
        .samples
        .iter()
        .any(|sample| sample.status == SampleStatus::Observed));
    executor.shutdown().await.expect("关闭执行器失败");
    cleanup_database(path, pool).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn website_task_reuses_shared_browser_host_and_completes() {
    let _guard = TEST_LOCK.lock().await;
    let fixture = FixtureServer::start().await;
    let (path, pool) = temporary_pool().await;
    let executor = start_executor(pool.clone(), base_config()).await;
    let first = create_queued(
        &pool,
        TaskType::Website,
        Mode::Quick,
        &format!("{}/site/standard.html", fixture.url),
        1,
    )
    .await;
    let second = create_queued(
        &pool,
        TaskType::Website,
        Mode::Quick,
        &format!("{}/site/metrics.html", fixture.url),
        1,
    )
    .await;
    let _ = executor.submit_task(&first).await;
    let _ = executor.submit_task(&second).await;
    assert!(wait_task_status(&pool, &first, TaskStatus::Completed).await);
    assert!(wait_task_status(&pool, &second, TaskStatus::Completed).await);
    for task_id in [&first, &second] {
        let results = read_task_results(&pool, task_id, &attempt::now_utc())
            .await
            .expect("读取结果失败");
        let task = &results.tasks[0].task;
        let attempt = &results.tasks[0].items[0].attempts[0];
        assert_eq!(attempt.status, AttemptStatus::Completed);
        assert_eq!(attempt.samples.len(), task.metric_ids.len());
        assert_eq!(task.completeness.numerator, 1);
        assert!(attempt
            .samples
            .iter()
            .any(|sample| sample.status == SampleStatus::Observed));
    }
    fixture.stop().await;
    executor.shutdown().await.expect("关闭执行器失败");
    cleanup_database(path, pool).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn video_task_dispatches_to_real_video_capture() {
    let _guard = TEST_LOCK.lock().await;
    let fixture = FixtureServer::start().await;
    let (path, pool) = temporary_pool().await;
    let mut config = base_config();
    config.item_timeout = Duration::from_secs(45);
    config.browser_concurrency = 2;
    let executor = start_executor(pool.clone(), config).await;
    let task_id = create_queued(
        &pool,
        TaskType::Video,
        Mode::Quick,
        &format!("{}/video/feed.html", fixture.url),
        1,
    )
    .await;
    let _ = executor.submit_task(&task_id).await;
    assert!(wait_task_status(&pool, &task_id, TaskStatus::Completed).await);
    let results = read_task_results(&pool, &task_id, &attempt::now_utc())
        .await
        .expect("读取结果失败");
    let task = &results.tasks[0].task;
    let attempt = &results.tasks[0].items[0].attempts[0];
    assert_eq!(attempt.status, AttemptStatus::Completed);
    assert_eq!(attempt.samples.len(), task.metric_ids.len());
    let playback = attempt.playback.as_ref().expect("视频缺少 playback");
    assert_eq!(playback.state, PlaybackState::Played);
    assert!(playback.play_success);
    assert!(attempt
        .samples
        .iter()
        .any(|sample| sample.status == SampleStatus::Observed));
    fixture.stop().await;
    executor.shutdown().await.expect("关闭执行器失败");
    cleanup_database(path, pool).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browser_and_light_tasks_use_separate_concurrency_quotas() {
    let _guard = TEST_LOCK.lock().await;
    let fixture = FixtureServer::start().await;
    let (path, pool) = temporary_pool().await;
    let (url, _active, _peak, server) = spawn_concurrency_server(Duration::from_millis(600)).await;
    let mut config = base_config();
    config.task_concurrency = 2;
    config.browser_concurrency = 1;
    config.light_concurrency = 1;
    config.item_timeout = Duration::from_secs(45);
    let executor = start_executor(pool.clone(), config).await;
    let browser_task = create_queued(
        &pool,
        TaskType::Website,
        Mode::Quick,
        &format!("{}/site/slow.html", fixture.url),
        1,
    )
    .await;
    let light_task = create_queued(&pool, TaskType::Download, Mode::Quick, &url, 1).await;
    let _ = executor.submit_task(&browser_task).await;
    let _ = executor.submit_task(&light_task).await;
    assert!(wait_task_status(&pool, &light_task, TaskStatus::Completed).await);
    let browser_detail = read_task_detail(&pool, &browser_task)
        .await
        .expect("读取任务失败");
    assert_eq!(browser_detail.task.status, TaskStatus::Running);
    assert!(wait_task_status(&pool, &browser_task, TaskStatus::Completed).await);
    server.abort();
    fixture.stop().await;
    executor.shutdown().await.expect("关闭执行器失败");
    cleanup_database(path, pool).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn distinct_targets_run_concurrently_within_light_quota() {
    let _guard = TEST_LOCK.lock().await;
    let (path, pool) = temporary_pool().await;
    let (base, tracker, server) = spawn_tracking_server(Duration::from_millis(250)).await;
    let mut config = base_config();
    config.task_concurrency = 1;
    config.light_concurrency = 2;
    let target_paths: Vec<String> = (1..=4).map(|index| format!("/peak/{index}")).collect();
    let targets: Vec<String> = target_paths
        .iter()
        .map(|target_path| format!("{base}{target_path}"))
        .collect();
    let task_id =
        create_queued_targets(&pool, TaskType::Download, Mode::Quick, &targets, 1, 1).await;
    let executor = start_executor(pool.clone(), config).await;
    let _ = executor.submit_task(&task_id).await;
    assert!(wait_task_status(&pool, &task_id, TaskStatus::Completed).await);
    assert_eq!(tracker.global_peak(), 2);
    let requests = tracker.requests();
    assert_eq!(requests.len(), 4);
    for target_path in &target_paths {
        assert_eq!(tracker.peak_for(target_path), 1);
        assert!(requests.iter().any(|request| request == target_path));
    }
    let results = read_task_results(&pool, &task_id, &attempt::now_utc())
        .await
        .expect("读取结果失败");
    assert_eq!(results.tasks[0].task.execution.completed, 4);
    server.abort();
    executor.shutdown().await.expect("关闭执行器失败");
    cleanup_database(path, pool).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn same_target_repeats_run_sequentially() {
    let _guard = TEST_LOCK.lock().await;
    let (path, pool) = temporary_pool().await;
    let (base, tracker, server) = spawn_tracking_server(Duration::from_millis(120)).await;
    let mut config = base_config();
    config.task_concurrency = 1;
    config.light_concurrency = 3;
    let targets = vec![format!("{base}/repeat/1")];
    let task_id =
        create_queued_targets(&pool, TaskType::Download, Mode::Quick, &targets, 3, 1).await;
    let executor = start_executor(pool.clone(), config).await;
    let _ = executor.submit_task(&task_id).await;
    assert!(wait_task_status(&pool, &task_id, TaskStatus::Completed).await);
    assert_eq!(tracker.global_peak(), 1);
    assert_eq!(tracker.peak_for("/repeat/1"), 1);
    assert_eq!(
        tracker.requests(),
        vec![
            "/repeat/1".to_string(),
            "/repeat/1".to_string(),
            "/repeat/1".to_string()
        ]
    );
    let results = read_task_results(&pool, &task_id, &attempt::now_utc())
        .await
        .expect("读取结果失败");
    assert_eq!(results.tasks[0].task.execution.completed, 3);
    server.abort();
    executor.shutdown().await.expect("关闭执行器失败");
    cleanup_database(path, pool).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_multi_target_task_stops_in_flight_and_pending_items() {
    let _guard = TEST_LOCK.lock().await;
    let (path, pool) = temporary_pool().await;
    let (base, tracker, server) = spawn_tracking_server(Duration::from_millis(500)).await;
    let mut config = base_config();
    config.task_concurrency = 1;
    config.light_concurrency = 2;
    let targets: Vec<String> = (1..=3)
        .map(|index| format!("{base}/cancel/{index}"))
        .collect();
    let task_id =
        create_queued_targets(&pool, TaskType::Download, Mode::Quick, &targets, 1, 1).await;
    let executor = start_executor(pool.clone(), config).await;
    let trait_handle: Arc<dyn TaskExecutor> = executor.clone();
    let _ = executor.submit_task(&task_id).await;
    assert!(
        wait_for(Duration::from_secs(20), || async {
            tracker.requests().len() == 2
        })
        .await
    );
    let cancelled = lifecycle::cancel_task(
        &pool,
        Some(&trait_handle),
        "user-1",
        &task_id,
        &attempt::now_utc(),
    )
    .await
    .expect("取消任务失败");
    assert_eq!(cancelled.task.status, TaskStatus::Cancelled);
    assert!(
        wait_for(Duration::from_secs(20), || async {
            let results = match read_task_results(&pool, &task_id, &attempt::now_utc()).await {
                Ok(results) => results,
                Err(_) => return false,
            };
            results.tasks[0].items.iter().all(|item| {
                item.attempts
                    .iter()
                    .all(|attempt| attempt.status != AttemptStatus::Running)
            })
        })
        .await
    );
    tokio::time::sleep(Duration::from_millis(600)).await;
    let requests = tracker.requests();
    assert_eq!(requests.len(), 2);
    assert!(!requests.iter().any(|request| request == "/cancel/3"));
    let results = read_task_results(&pool, &task_id, &attempt::now_utc())
        .await
        .expect("读取结果失败");
    assert_eq!(results.tasks[0].task.status, TaskStatus::Cancelled);
    for item in &results.tasks[0].items[..2] {
        let attempt = item.attempts.last().expect("在途项缺少 Attempt");
        assert_eq!(attempt.status, AttemptStatus::Cancelled);
        assert!(attempt
            .invalid_reasons
            .contains(&InvalidReason::CanceledPartial));
        assert_eq!(
            attempt.error.as_ref().map(|error| error.code.as_str()),
            Some("canceled_by_user")
        );
    }
    assert!(results.tasks[0].items[2].attempts.is_empty());
    server.abort();
    executor.shutdown().await.expect("关闭执行器失败");
    cleanup_database(path, pool).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn item_quota_is_shared_fairly_between_tasks() {
    let _guard = TEST_LOCK.lock().await;
    let (path, pool) = temporary_pool().await;
    let (base, tracker, server) = spawn_tracking_server(Duration::from_millis(200)).await;
    let mut config = base_config();
    config.task_concurrency = 2;
    config.light_concurrency = 2;
    let first_targets: Vec<String> = (1..=3)
        .map(|index| format!("{base}/fair/a/{index}"))
        .collect();
    let second_targets: Vec<String> = (1..=3)
        .map(|index| format!("{base}/fair/b/{index}"))
        .collect();
    let first =
        create_queued_targets(&pool, TaskType::Download, Mode::Quick, &first_targets, 1, 1).await;
    let second = create_queued_targets(
        &pool,
        TaskType::Download,
        Mode::Quick,
        &second_targets,
        1,
        1,
    )
    .await;
    let executor = start_executor(pool.clone(), config).await;
    let _ = executor.submit_task(&first).await;
    let _ = executor.submit_task(&second).await;
    assert!(wait_task_status(&pool, &first, TaskStatus::Completed).await);
    assert!(wait_task_status(&pool, &second, TaskStatus::Completed).await);
    assert_eq!(tracker.global_peak(), 2);
    let requests = tracker.requests();
    assert_eq!(requests.len(), 6);
    let owner = |request: &str| {
        if request.starts_with("/fair/a/") {
            "a"
        } else {
            "b"
        }
    };
    let first_two: Vec<&str> = requests[..2].iter().map(|request| owner(request)).collect();
    assert!(
        first_two.contains(&"a") && first_two.contains(&"b"),
        "前两次请求未在任务间分配: {first_two:?}"
    );
    let first_four_first = requests[..4]
        .iter()
        .filter(|request| owner(request) == "a")
        .count();
    assert_eq!(first_four_first, 2, "前四次请求分配不均: {requests:?}");
    for task_id in [&first, &second] {
        let results = read_task_results(&pool, task_id, &attempt::now_utc())
            .await
            .expect("读取结果失败");
        assert_eq!(results.tasks[0].task.execution.completed, 3);
    }
    server.abort();
    executor.shutdown().await.expect("关闭执行器失败");
    cleanup_database(path, pool).await;
}
