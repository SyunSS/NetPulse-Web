use std::path::PathBuf;
use std::time::Duration;

use crate::capture::video::VideoCaptureConfig;
use crate::config::{AppConfig, VideoPlatformConfig};

#[derive(Debug, Clone)]
pub struct BrowserLaunchSpec {
    pub executable: PathBuf,
    pub headless: bool,
    pub extra_args: Vec<String>,
    pub launch_timeout: Duration,
    pub shutdown_timeout: Duration,
}

impl BrowserLaunchSpec {
    pub fn options(&self) -> crate::capture::browser::BrowserOptions {
        let mut options = crate::capture::browser::BrowserOptions::new(self.executable.clone())
            .with_headless(self.headless)
            .with_launch_timeout(self.launch_timeout)
            .with_shutdown_timeout(self.shutdown_timeout);
        for argument in &self.extra_args {
            options = options.with_extra_arg(argument.clone());
        }
        options
    }
}

#[derive(Debug, Clone)]
pub struct WebsitePoolSpec {
    pub hosts: usize,
    pub launch: BrowserLaunchSpec,
}

#[derive(Debug, Clone)]
pub struct VideoPoolSpec {
    pub hosts: usize,
    pub launch: BrowserLaunchSpec,
    pub user_data_dir: Option<PathBuf>,
    pub login_profile_root: Option<PathBuf>,
    pub capture: VideoCaptureConfig,
}

#[derive(Debug, Clone)]
pub struct PingSpec {
    pub executable: PathBuf,
    pub probe_interval: Duration,
    pub reply_timeout: Duration,
}

#[derive(Debug, Clone)]
pub struct ExecutorConfig {
    pub task_concurrency: usize,
    pub light_concurrency: usize,
    pub browser_concurrency: usize,
    pub queued_task_limit: usize,
    pub item_timeout: Duration,
    pub cancel_grace: Duration,
    pub shutdown_timeout: Duration,
    pub allow_private_targets: bool,
    pub http_connect_timeout: Duration,
    pub website: WebsitePoolSpec,
    pub video: VideoPoolSpec,
    pub video_platforms: Vec<VideoPlatformConfig>,
    pub ping: PingSpec,
}

impl ExecutorConfig {
    pub fn from_app_config(config: &AppConfig) -> Self {
        let concurrency = config.task.concurrency.max(1);
        let browser_timeout = Duration::from_secs(15);
        let browser_shutdown = Duration::from_secs(8);
        Self {
            task_concurrency: concurrency,
            light_concurrency: concurrency,
            browser_concurrency: concurrency,
            queued_task_limit: concurrency.saturating_mul(4).max(4),
            item_timeout: Duration::from_secs(config.task.timeout_seconds.max(1)),
            cancel_grace: Duration::from_secs(2),
            shutdown_timeout: Duration::from_secs(8),
            allow_private_targets: config.task.allow_private_targets,
            http_connect_timeout: Duration::from_secs(5),
            website: WebsitePoolSpec {
                hosts: 1,
                launch: BrowserLaunchSpec {
                    executable: PathBuf::from(&config.browser.path),
                    headless: config.browser.headless,
                    extra_args: Vec::new(),
                    launch_timeout: browser_timeout,
                    shutdown_timeout: browser_shutdown,
                },
            },
            video: VideoPoolSpec {
                hosts: 1,
                launch: BrowserLaunchSpec {
                    executable: PathBuf::from(&config.video_browser.path),
                    headless: config.video_browser.headless,
                    extra_args: Vec::new(),
                    launch_timeout: browser_timeout,
                    shutdown_timeout: browser_shutdown,
                },
                user_data_dir: config
                    .video_browser
                    .user_data_dir
                    .as_ref()
                    .map(PathBuf::from),
                login_profile_root: Some(PathBuf::from(&config.storage.secure_dir)),
                capture: VideoCaptureConfig::new(),
            },
            video_platforms: config.video_platforms.clone(),
            ping: PingSpec {
                executable: PathBuf::from("ping"),
                probe_interval: Duration::from_millis(200),
                reply_timeout: Duration::from_secs(1),
            },
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.task_concurrency == 0 {
            return Err("task_concurrency must be positive".into());
        }
        if self.light_concurrency == 0 {
            return Err("light_concurrency must be positive".into());
        }
        if self.browser_concurrency == 0 {
            return Err("browser_concurrency must be positive".into());
        }
        if self.queued_task_limit == 0 {
            return Err("queued_task_limit must be positive".into());
        }
        if self.item_timeout.is_zero() {
            return Err("item_timeout must be positive".into());
        }
        if self.website.hosts == 0 {
            return Err("website.hosts must be positive".into());
        }
        if self.video.hosts == 0 {
            return Err("video.hosts must be positive".into());
        }
        if self.website.launch.executable.as_os_str().is_empty() {
            return Err("website browser executable must not be empty".into());
        }
        if self.video.launch.executable.as_os_str().is_empty() {
            return Err("video browser executable must not be empty".into());
        }
        if self.ping.executable.as_os_str().is_empty() {
            return Err("ping executable must not be empty".into());
        }
        if self.ping.reply_timeout.is_zero() {
            return Err("ping reply_timeout must be positive".into());
        }
        Ok(())
    }
}
