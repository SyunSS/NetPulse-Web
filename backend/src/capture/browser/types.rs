use std::path::PathBuf;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone)]
pub struct BrowserOptions {
    pub executable: PathBuf,
    pub headless: bool,
    pub extra_args: Vec<String>,
    pub user_data_dir: Option<PathBuf>,
    pub launch_timeout: Duration,
    pub shutdown_timeout: Duration,
    pub event_capacity: usize,
    pub init_scripts: Vec<String>,
}

impl BrowserOptions {
    pub fn new(executable: impl Into<PathBuf>) -> Self {
        Self {
            executable: executable.into(),
            headless: true,
            extra_args: Vec::new(),
            user_data_dir: None,
            launch_timeout: Duration::from_secs(15),
            shutdown_timeout: Duration::from_secs(8),
            event_capacity: 8192,
            init_scripts: Vec::new(),
        }
    }

    pub fn with_headless(mut self, headless: bool) -> Self {
        self.headless = headless;
        self
    }

    pub fn with_extra_arg(mut self, arg: impl Into<String>) -> Self {
        self.extra_args.push(arg.into());
        self
    }

    pub fn with_user_data_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.user_data_dir = Some(dir.into());
        self
    }

    pub fn with_init_script(mut self, script: impl Into<String>) -> Self {
        self.init_scripts.push(script.into());
        self
    }

    pub fn with_launch_timeout(mut self, timeout: Duration) -> Self {
        self.launch_timeout = timeout;
        self
    }

    pub fn with_shutdown_timeout(mut self, timeout: Duration) -> Self {
        self.shutdown_timeout = timeout;
        self
    }

    pub fn with_event_capacity(mut self, capacity: usize) -> Self {
        self.event_capacity = capacity;
        self
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CdpEvent {
    pub session_id: Option<String>,
    pub target_id: Option<String>,
    pub target_type: Option<String>,
    pub parent_session_id: Option<String>,
    pub browser_context_id: Option<String>,
    pub method: String,
    pub params: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionInfo {
    pub session_id: String,
    pub target_id: String,
    pub target_type: String,
    pub url: String,
    pub title: String,
    pub parent_session_id: Option<String>,
    pub browser_context_id: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum BrowserError {
    #[error("浏览器启动失败: {0}")]
    Launch(String),
    #[error("浏览器进程错误: {0}")]
    Io(#[from] std::io::Error),
    #[error("CDP 请求 {method} 失败 ({code}): {message}")]
    Cdp {
        method: String,
        code: i64,
        message: String,
    },
    #[error("CDP 连接已关闭: {0}")]
    Closed(String),
    #[error("操作超时: {0}")]
    Timeout(String),
    #[error("profile 已被占用: {0}")]
    ProfileInUse(PathBuf),
    #[error("页面导航失败: {0}")]
    Navigation(String),
    #[error("页面脚本异常: {0}")]
    Evaluation(String),
    #[error("CDP 协议错误: {0}")]
    Protocol(String),
    #[error("JSON 处理失败: {0}")]
    Json(String),
    #[error("WebSocket 错误: {0}")]
    WebSocket(String),
    #[error("关闭清理失败: {0}")]
    Cleanup(String),
}

impl From<serde_json::Error> for BrowserError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error.to_string())
    }
}

impl From<tokio_tungstenite::tungstenite::Error> for BrowserError {
    fn from(error: tokio_tungstenite::tungstenite::Error) -> Self {
        Self::WebSocket(error.to_string())
    }
}
