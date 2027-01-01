use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::capture::browser::{BrowserError, BrowserHost, BrowserOptions};
use crate::capture::video::VideoCaptureConfig;
use crate::config::AppConfig;
use crate::executor::target::validate_target;
use crate::measurement::model::TaskType;
use crate::platforms::PlatformRegistry;

use super::profile::{self, normalize_platform_key};
use super::session::{validate_navigation_url, EventOutcome, LoginSession};

#[derive(Debug, Clone)]
pub struct LoginBrowserConfig {
    pub secure_dir: PathBuf,
    pub executable: PathBuf,
    pub headless: bool,
    pub extra_args: Vec<String>,
    pub explicit_user_data_dir: Option<PathBuf>,
    pub platforms: Vec<crate::config::VideoPlatformConfig>,
    pub idle_timeout: Duration,
    pub launch_timeout: Duration,
    pub shutdown_timeout: Duration,
    pub allow_private_targets: bool,
    pub viewport: (u32, u32),
}

impl LoginBrowserConfig {
    pub fn from_app_config(config: &AppConfig) -> Self {
        let capture = VideoCaptureConfig::new();
        Self {
            secure_dir: PathBuf::from(&config.storage.secure_dir),
            executable: PathBuf::from(&config.video_browser.path),
            headless: config.video_browser.headless,
            extra_args: capture.extra_args,
            explicit_user_data_dir: config
                .video_browser
                .user_data_dir
                .as_ref()
                .map(PathBuf::from),
            platforms: config.video_platforms.clone(),
            idle_timeout: Duration::from_secs(15 * 60),
            launch_timeout: Duration::from_secs(15),
            shutdown_timeout: Duration::from_secs(8),
            allow_private_targets: config.task.allow_private_targets,
            viewport: (1280, 800),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSnapshot {
    pub session_id: String,
    pub state: String,
    pub profile_platform: String,
    pub current_url: String,
    pub title: String,
    pub expires_at: String,
    pub websocket_path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionList {
    pub items: Vec<SessionSnapshot>,
    pub total: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum LoginBrowserError {
    #[error("{0}")]
    InvalidRequest(String),
    #[error("浏览器登录会话不存在或已结束")]
    NotFound,
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    Unavailable(String),
    #[error("{0}")]
    Internal(String),
}

pub struct LoginBrowserManager {
    config: LoginBrowserConfig,
    platforms: PlatformRegistry,
    sessions: Mutex<HashMap<String, Arc<LoginSession>>>,
}

impl LoginBrowserManager {
    pub fn new(config: LoginBrowserConfig) -> Self {
        let platforms = PlatformRegistry::from_platforms(&config.platforms);
        Self {
            config,
            platforms,
            sessions: Mutex::new(HashMap::new()),
        }
    }

    pub fn config(&self) -> &LoginBrowserConfig {
        &self.config
    }

    pub async fn create_session(
        self: &Arc<Self>,
        user_id: &str,
        target_url: &str,
        platform: Option<&str>,
    ) -> Result<SessionSnapshot, LoginBrowserError> {
        let target =
            validate_navigation_url(target_url).map_err(LoginBrowserError::InvalidRequest)?;
        validate_target(TaskType::Video, &target, self.config.allow_private_targets)
            .await
            .map_err(LoginBrowserError::InvalidRequest)?;
        let platform_key = self.resolve_platform(platform, &target)?;
        let profile_dir = self.resolve_profile_dir(user_id, &platform_key)?;
        {
            let sessions = self.sessions.lock().unwrap();
            if sessions
                .values()
                .any(|session| session.profile_dir() == profile_dir.as_path())
            {
                return Err(LoginBrowserError::Conflict(
                    "该登录资料已有活动会话".to_string(),
                ));
            }
        }
        let mut options = BrowserOptions::new(self.config.executable.clone())
            .with_headless(self.config.headless)
            .with_user_data_dir(profile_dir.clone())
            .with_launch_timeout(self.config.launch_timeout)
            .with_shutdown_timeout(self.config.shutdown_timeout);
        for argument in &self.config.extra_args {
            options = options.with_extra_arg(argument.clone());
        }
        let host = match BrowserHost::launch(options).await {
            Ok(host) => host,
            Err(BrowserError::ProfileInUse(_)) => {
                return Err(LoginBrowserError::Conflict(
                    "该登录资料正被其他会话或任务占用".to_string(),
                ));
            }
            Err(error) => {
                return Err(LoginBrowserError::Unavailable(format!(
                    "浏览器启动失败: {error}"
                )));
            }
        };
        let context = host.default_context();
        let page = match context.create_page().await {
            Ok(page) => page,
            Err(error) => {
                let _ = host.shutdown().await;
                return Err(LoginBrowserError::Unavailable(format!(
                    "创建登录页面失败: {error}"
                )));
            }
        };
        let _ = page.call("Page.bringToFront", json!({})).await;
        let (width, height) = self.config.viewport;
        if let Err(error) = page
            .call(
                "Emulation.setDeviceMetricsOverride",
                json!({
                    "width": width,
                    "height": height,
                    "deviceScaleFactor": 1,
                    "mobile": false
                }),
            )
            .await
        {
            let _ = page.close().await;
            let _ = host.shutdown().await;
            return Err(LoginBrowserError::Unavailable(format!(
                "设置登录页面视口失败: {error}"
            )));
        }
        let events = host.subscribe_events();
        if let Err(error) = page
            .call(
                "Page.startScreencast",
                json!({
                    "format": "jpeg",
                    "quality": 70,
                    "maxWidth": width,
                    "maxHeight": height,
                    "everyNthFrame": 1
                }),
            )
            .await
        {
            let _ = page.close().await;
            let _ = host.shutdown().await;
            return Err(LoginBrowserError::Unavailable(format!(
                "启动页面截帧失败: {error}"
            )));
        }
        if let Err(error) = page.navigate(&target).await {
            let _ = page.close().await;
            let _ = host.shutdown().await;
            return Err(LoginBrowserError::Unavailable(format!(
                "登录页面导航失败: {error}"
            )));
        }
        let session_id = format!("lbs_{}", Uuid::new_v4().simple());
        let session = Arc::new(LoginSession::new(
            session_id.clone(),
            user_id.to_string(),
            platform_key.clone(),
            profile_dir,
            host,
            page,
            self.config.idle_timeout,
            self.config.allow_private_targets,
            target,
            self.config.viewport,
        ));
        {
            let mut sessions = self.sessions.lock().unwrap();
            sessions.insert(session_id, session.clone());
        }
        let pump_session = session.clone();
        let weak = Arc::downgrade(self);
        let handle = tokio::spawn(async move {
            run_pump(weak, pump_session, events).await;
        });
        session.set_pump(handle);
        Ok(snapshot_of(&session))
    }

    pub fn list_sessions(&self, user_id: &str) -> SessionList {
        let sessions = self.sessions.lock().unwrap();
        let mut items: Vec<SessionSnapshot> = sessions
            .values()
            .filter(|session| {
                session.user_id() == user_id
                    && !session.is_closed()
                    && !session.remaining_idle().is_zero()
            })
            .map(|session| snapshot_of(session))
            .collect();
        items.sort_by(|left, right| left.session_id.cmp(&right.session_id));
        SessionList {
            total: items.len(),
            items,
        }
    }

    pub async fn get_session(
        &self,
        user_id: &str,
        session_id: &str,
    ) -> Result<SessionSnapshot, LoginBrowserError> {
        let session = self.find_owned(user_id, session_id)?;
        if session.remaining_idle().is_zero() {
            self.close_session_by_id(session_id).await;
            return Err(LoginBrowserError::NotFound);
        }
        Ok(snapshot_of(&session))
    }

    pub async fn close_session(
        &self,
        user_id: &str,
        session_id: &str,
    ) -> Result<(), LoginBrowserError> {
        let session = self.find_owned(user_id, session_id)?;
        if session.remaining_idle().is_zero() {
            self.close_session_by_id(session_id).await;
            return Err(LoginBrowserError::NotFound);
        }
        self.close_session_by_id(session_id).await;
        Ok(())
    }

    pub async fn session_for_user(
        &self,
        user_id: &str,
        session_id: &str,
    ) -> Result<Arc<LoginSession>, LoginBrowserError> {
        let session = self.find_owned(user_id, session_id)?;
        if session.remaining_idle().is_zero() {
            self.close_session_by_id(session_id).await;
            return Err(LoginBrowserError::NotFound);
        }
        Ok(session)
    }

    pub async fn close_session_by_id(&self, session_id: &str) {
        let session = {
            let mut sessions = self.sessions.lock().unwrap();
            sessions.remove(session_id)
        };
        if let Some(session) = session {
            session.shutdown().await;
        }
    }

    pub async fn shutdown(&self) {
        let sessions: Vec<Arc<LoginSession>> = {
            let mut guard = self.sessions.lock().unwrap();
            guard.drain().map(|(_, session)| session).collect()
        };
        for session in sessions {
            session.shutdown().await;
        }
    }

    fn find_owned(
        &self,
        user_id: &str,
        session_id: &str,
    ) -> Result<Arc<LoginSession>, LoginBrowserError> {
        let sessions = self.sessions.lock().unwrap();
        match sessions.get(session_id) {
            Some(session) if session.user_id() == user_id && !session.is_closed() => {
                Ok(session.clone())
            }
            _ => Err(LoginBrowserError::NotFound),
        }
    }

    fn resolve_platform(
        &self,
        requested: Option<&str>,
        target: &str,
    ) -> Result<String, LoginBrowserError> {
        match requested {
            Some(raw) => {
                let key = normalize_platform_key(raw).ok_or_else(|| {
                    LoginBrowserError::InvalidRequest("platform 值不合法".to_string())
                })?;
                if !self.platforms.has_platform(&key) && key != "generic" && key != "unknown" {
                    return Err(LoginBrowserError::InvalidRequest(
                        "未知的视频平台".to_string(),
                    ));
                }
                Ok(key)
            }
            None => Ok(self.platforms.platform_key_or_unknown(target)),
        }
    }

    fn resolve_profile_dir(
        &self,
        user_id: &str,
        platform_key: &str,
    ) -> Result<PathBuf, LoginBrowserError> {
        if let Some(explicit) = &self.config.explicit_user_data_dir {
            return Ok(explicit.clone());
        }
        let root = self.config.secure_dir.join(profile::PROFILE_ROOT_DIR);
        let dir = profile::profile_dir(&self.config.secure_dir, user_id, platform_key);
        if !dir.starts_with(&root) {
            return Err(LoginBrowserError::Internal(
                "派生登录资料目录越界".to_string(),
            ));
        }
        profile::prepare_profile_dir(&dir).map_err(|error| {
            LoginBrowserError::Internal(format!("创建登录资料目录失败: {error}"))
        })?;
        Ok(dir)
    }
}

fn snapshot_of(session: &LoginSession) -> SessionSnapshot {
    let (current_url, title) = session.state_pair();
    SessionSnapshot {
        session_id: session.id().to_string(),
        state: "active".to_string(),
        profile_platform: session.platform().to_string(),
        current_url,
        title,
        expires_at: session.expires_at(),
        websocket_path: format!("/api/v2/browser-sessions/{}/stream", session.id()),
    }
}

const STATE_REFRESH_INTERVAL: Duration = Duration::from_millis(300);

async fn run_pump(
    weak: Weak<LoginBrowserManager>,
    session: Arc<LoginSession>,
    mut events: broadcast::Receiver<crate::capture::browser::CdpEvent>,
) {
    let cancel = session.cancel_token();
    loop {
        let remaining = session.remaining_idle();
        tokio::select! {
            _ = cancel.cancelled() => break,
            message = events.recv() => {
                match message {
                    Ok(event) => match session.handle_event(&event).await {
                        EventOutcome::Continue => {}
                        EventOutcome::Close(reason) => {
                            session.set_close_reason(reason);
                            schedule_close(&weak, session.id());
                            break;
                        }
                    },
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => {
                        if !cancel.is_cancelled() {
                            session.set_close_reason("浏览器连接已断开");
                            schedule_close(&weak, session.id());
                        }
                        break;
                    }
                }
            }
            _ = tokio::time::sleep(remaining) => {
                if session.remaining_idle().is_zero() {
                    session.set_close_reason("会话空闲超时");
                    schedule_close(&weak, session.id());
                    break;
                }
            }
            _ = tokio::time::sleep(STATE_REFRESH_INTERVAL) => {
                session.refresh_state().await;
            }
        }
    }
}

fn schedule_close(weak: &Weak<LoginBrowserManager>, session_id: &str) {
    let session_id = session_id.to_string();
    let weak = weak.clone();
    tokio::spawn(async move {
        if let Some(manager) = weak.upgrade() {
            manager.close_session_by_id(&session_id).await;
        }
    });
}
