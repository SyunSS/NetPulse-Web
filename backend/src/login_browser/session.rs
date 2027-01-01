use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{json, Value};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::capture::browser::{BrowserError, BrowserHost, CdpEvent, Page};
use crate::executor::target::validate_target;
use crate::measurement::model::TaskType;

use super::input;

#[derive(Debug, Clone)]
pub(crate) enum SessionEvent {
    Frame {
        image: String,
        width: u32,
        height: u32,
        sequence: u64,
    },
    State {
        url: String,
        title: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClientControl {
    Continue,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MouseButton {
    Left,
    Right,
    Middle,
}

impl MouseButton {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw {
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "middle" => Some(Self::Middle),
            _ => None,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Middle => "middle",
        }
    }

    pub(crate) fn bit(self) -> i64 {
        match self {
            Self::Left => 1,
            Self::Right => 2,
            Self::Middle => 4,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct FrameSnapshot {
    pub image: String,
    pub width: u32,
    pub height: u32,
    pub sequence: u64,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct FrameMetrics {
    pub image_width: u32,
    pub image_height: u32,
    pub device_width: f64,
    pub device_height: f64,
}

#[derive(Debug, Clone)]
struct UrlTitle {
    url: String,
    title: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EventOutcome {
    Continue,
    Close(&'static str),
}

pub(crate) struct LoginSession {
    id: String,
    user_id: String,
    platform: String,
    profile_dir: PathBuf,
    host: BrowserHost,
    page: Page,
    idle_timeout: Duration,
    allow_private_targets: bool,
    last_activity: Mutex<Instant>,
    state: Mutex<UrlTitle>,
    frame_metrics: Mutex<FrameMetrics>,
    pressed: Mutex<Option<MouseButton>>,
    latest_frame: Mutex<Option<FrameSnapshot>>,
    events_tx: broadcast::Sender<SessionEvent>,
    sequence: AtomicU64,
    cancel: CancellationToken,
    close_reason: Mutex<Option<String>>,
    pump: Mutex<Option<JoinHandle<()>>>,
    closed: AtomicBool,
    close_lock: tokio::sync::Mutex<()>,
}

impl LoginSession {
    pub(crate) fn new(
        id: String,
        user_id: String,
        platform: String,
        profile_dir: PathBuf,
        host: BrowserHost,
        page: Page,
        idle_timeout: Duration,
        allow_private_targets: bool,
        initial_url: String,
        viewport: (u32, u32),
    ) -> Self {
        let (events_tx, _) = broadcast::channel(16);
        Self {
            id,
            user_id,
            platform,
            profile_dir,
            host,
            page,
            idle_timeout,
            allow_private_targets,
            last_activity: Mutex::new(Instant::now()),
            state: Mutex::new(UrlTitle {
                url: initial_url,
                title: String::new(),
            }),
            frame_metrics: Mutex::new(FrameMetrics {
                image_width: viewport.0.max(1),
                image_height: viewport.1.max(1),
                device_width: viewport.0.max(1) as f64,
                device_height: viewport.1.max(1) as f64,
            }),
            pressed: Mutex::new(None),
            latest_frame: Mutex::new(None),
            events_tx,
            sequence: AtomicU64::new(0),
            cancel: CancellationToken::new(),
            close_reason: Mutex::new(None),
            pump: Mutex::new(None),
            closed: AtomicBool::new(false),
            close_lock: tokio::sync::Mutex::new(()),
        }
    }

    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    pub(crate) fn user_id(&self) -> &str {
        &self.user_id
    }

    pub(crate) fn platform(&self) -> &str {
        &self.platform
    }

    pub(crate) fn profile_dir(&self) -> &std::path::Path {
        &self.profile_dir
    }

    pub(crate) fn page(&self) -> &Page {
        &self.page
    }

    pub(crate) fn touch(&self) {
        *self.last_activity.lock().unwrap() = Instant::now();
    }

    pub(crate) fn remaining_idle(&self) -> Duration {
        let elapsed = self.last_activity.lock().unwrap().elapsed();
        self.idle_timeout.saturating_sub(elapsed)
    }

    pub(crate) fn expires_at(&self) -> String {
        let remaining = self.remaining_idle();
        let offset =
            chrono::Duration::from_std(remaining).unwrap_or_else(|_| chrono::Duration::zero());
        (chrono::Utc::now() + offset).to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    }

    pub(crate) fn state_pair(&self) -> (String, String) {
        let state = self.state.lock().unwrap();
        (state.url.clone(), state.title.clone())
    }

    pub(crate) fn frame_metrics(&self) -> FrameMetrics {
        *self.frame_metrics.lock().unwrap()
    }

    pub(crate) fn pressed(&self) -> Option<MouseButton> {
        *self.pressed.lock().unwrap()
    }

    pub(crate) fn set_pressed(&self, button: Option<MouseButton>) {
        *self.pressed.lock().unwrap() = button;
    }

    pub(crate) fn subscribe_events(&self) -> broadcast::Receiver<SessionEvent> {
        self.events_tx.subscribe()
    }

    pub(crate) fn latest_frame(&self) -> Option<FrameSnapshot> {
        self.latest_frame.lock().unwrap().clone()
    }

    pub(crate) async fn capture_frame_snapshot(&self) -> Result<FrameSnapshot, BrowserError> {
        let result = self
            .page
            .call(
                "Page.captureScreenshot",
                json!({ "format": "jpeg", "quality": 70, "fromSurface": true }),
            )
            .await?;
        let data = result.get("data").and_then(Value::as_str).ok_or_else(|| {
            BrowserError::Protocol("Page.captureScreenshot 缺少 data".to_string())
        })?;
        let current = self.frame_metrics();
        let dimensions = base64::engine::general_purpose::STANDARD
            .decode(data)
            .ok()
            .and_then(|bytes| jpeg_dimensions(&bytes));
        let (width, height) =
            dimensions.unwrap_or((current.image_width.max(1), current.image_height.max(1)));
        *self.frame_metrics.lock().unwrap() = FrameMetrics {
            image_width: width.max(1),
            image_height: height.max(1),
            device_width: current.device_width.max(1.0),
            device_height: current.device_height.max(1.0),
        };
        let sequence = self.sequence.fetch_add(1, Ordering::SeqCst) + 1;
        let frame = FrameSnapshot {
            image: data.to_string(),
            width,
            height,
            sequence,
        };
        *self.latest_frame.lock().unwrap() = Some(frame.clone());
        Ok(frame)
    }

    pub(crate) fn cancel_token(&self) -> CancellationToken {
        self.cancel.clone()
    }

    pub(crate) fn close_reason(&self) -> Option<String> {
        self.close_reason.lock().unwrap().clone()
    }

    pub(crate) fn set_close_reason(&self, reason: impl Into<String>) {
        let mut slot = self.close_reason.lock().unwrap();
        if slot.is_none() {
            *slot = Some(reason.into());
        }
    }

    pub(crate) fn set_pump(&self, handle: JoinHandle<()>) {
        *self.pump.lock().unwrap() = Some(handle);
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    pub(crate) async fn shutdown(&self) {
        let _guard = self.close_lock.lock().await;
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        self.cancel.cancel();
        let pump = self.pump.lock().unwrap().take();
        if let Some(handle) = pump {
            handle.abort();
        }
        let _ = self.page.close().await;
        let _ = self.host.shutdown().await;
        self.closed.store(true, Ordering::SeqCst);
    }

    pub(crate) async fn handle_client_message(&self, text: &str) -> Result<ClientControl, String> {
        let message: Value =
            serde_json::from_str(text).map_err(|_| "消息不是合法 JSON".to_string())?;
        let kind = message
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| "消息缺少 type".to_string())?;
        match kind {
            "pointer" => {
                input::dispatch_pointer(self, &message).await?;
                Ok(ClientControl::Continue)
            }
            "key" => {
                input::dispatch_key(self, &message).await?;
                Ok(ClientControl::Continue)
            }
            "navigate" => {
                let raw = message
                    .get("url")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "navigate 缺少 url".to_string())?;
                self.navigate(raw).await?;
                Ok(ClientControl::Continue)
            }
            "reload" => {
                self.page
                    .call("Page.reload", json!({}))
                    .await
                    .map_err(browser_failure)?;
                Ok(ClientControl::Continue)
            }
            "back" => {
                self.history(-1).await?;
                Ok(ClientControl::Continue)
            }
            "forward" => {
                self.history(1).await?;
                Ok(ClientControl::Continue)
            }
            "close" => Ok(ClientControl::Close),
            _ => Err("不支持的操作类型".to_string()),
        }
    }

    pub(crate) async fn navigate(&self, raw: &str) -> Result<(), String> {
        let url = validate_navigation_url(raw)?;
        validate_target(TaskType::Video, &url, self.allow_private_targets).await?;
        self.page
            .navigate(&url)
            .await
            .map_err(|error| format!("页面导航失败: {error}"))?;
        self.update_state(Some(url), None);
        Ok(())
    }

    async fn history(&self, direction: i64) -> Result<(), String> {
        let history = self
            .page
            .call("Page.getNavigationHistory", json!({}))
            .await
            .map_err(browser_failure)?;
        let current = history
            .get("currentIndex")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let entries = history
            .get("entries")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let target_index = current + direction;
        if target_index < 0 || target_index as usize >= entries.len() {
            return Err(if direction < 0 {
                "没有可后退的历史记录".to_string()
            } else {
                "没有可前进的历史记录".to_string()
            });
        }
        let entry_id = entries[target_index as usize]
            .get("id")
            .and_then(Value::as_i64)
            .ok_or_else(|| "导航历史缺少条目 ID".to_string())?;
        self.page
            .call(
                "Page.navigateToHistoryEntry",
                json!({ "entryId": entry_id }),
            )
            .await
            .map_err(browser_failure)?;
        Ok(())
    }

    pub(crate) async fn handle_event(&self, event: &CdpEvent) -> EventOutcome {
        let page_session = self.page.session_id();
        let page_target = self.page.target_id();
        match event.method.as_str() {
            "Page.screencastFrame" if event.session_id.as_deref() == Some(page_session) => {
                self.handle_screencast_frame(event).await;
                EventOutcome::Continue
            }
            "Page.frameNavigated" if event.session_id.as_deref() == Some(page_session) => {
                if let Some(frame) = event.params.get("frame") {
                    if frame.get("parentId").is_none() {
                        if let Some(url) = frame.get("url").and_then(Value::as_str) {
                            self.update_state(Some(url.to_string()), None);
                        }
                    }
                }
                EventOutcome::Continue
            }
            "Page.navigatedWithinDocument" if event.session_id.as_deref() == Some(page_session) => {
                if let Some(url) = event.params.get("url").and_then(Value::as_str) {
                    self.update_state(Some(url.to_string()), None);
                }
                EventOutcome::Continue
            }
            "Page.loadEventFired" | "Page.domContentEventFired" | "Page.frameStoppedLoading"
                if event.session_id.as_deref() == Some(page_session) =>
            {
                self.refresh_state().await;
                EventOutcome::Continue
            }
            "Target.targetInfoChanged" => {
                if let Some(info) = event.params.get("targetInfo") {
                    if info.get("targetId").and_then(Value::as_str) == Some(page_target) {
                        let url = info.get("url").and_then(Value::as_str).map(str::to_string);
                        let title = info
                            .get("title")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        self.update_state(url, title);
                    }
                }
                EventOutcome::Continue
            }
            "Target.targetDestroyed" | "Target.targetCrashed" => {
                if event.target_id.as_deref() == Some(page_target) {
                    EventOutcome::Close(if event.method == "Target.targetCrashed" {
                        "浏览器页面已崩溃"
                    } else {
                        "浏览器页面已关闭"
                    })
                } else {
                    EventOutcome::Continue
                }
            }
            "Target.detachedFromTarget" => {
                if event.target_id.as_deref() == Some(page_target) {
                    EventOutcome::Close("浏览器页面已分离")
                } else {
                    EventOutcome::Continue
                }
            }
            _ => EventOutcome::Continue,
        }
    }

    async fn handle_screencast_frame(&self, event: &CdpEvent) {
        let Some(data) = event.params.get("data").and_then(Value::as_str) else {
            return;
        };
        let metadata = event.params.get("metadata").cloned().unwrap_or(Value::Null);
        let current = self.frame_metrics();
        let device_width = metadata
            .get("deviceWidth")
            .and_then(Value::as_f64)
            .filter(|value| *value > 0.0)
            .unwrap_or(current.device_width);
        let device_height = metadata
            .get("deviceHeight")
            .and_then(Value::as_f64)
            .filter(|value| *value > 0.0)
            .unwrap_or(current.device_height);
        let dimensions = base64::engine::general_purpose::STANDARD
            .decode(data)
            .ok()
            .and_then(|bytes| jpeg_dimensions(&bytes));
        let (width, height) = dimensions.unwrap_or((
            device_width.round().max(1.0) as u32,
            device_height.round().max(1.0) as u32,
        ));
        *self.frame_metrics.lock().unwrap() = FrameMetrics {
            image_width: width.max(1),
            image_height: height.max(1),
            device_width: device_width.max(1.0),
            device_height: device_height.max(1.0),
        };
        if let Some(ack) = event.params.get("sessionId").and_then(Value::as_i64) {
            let _ = self
                .page
                .call("Page.screencastFrameAck", json!({ "sessionId": ack }))
                .await;
        }
        let sequence = self.sequence.fetch_add(1, Ordering::SeqCst) + 1;
        let frame = FrameSnapshot {
            image: data.to_string(),
            width,
            height,
            sequence,
        };
        *self.latest_frame.lock().unwrap() = Some(frame.clone());
        let _ = self.events_tx.send(SessionEvent::Frame {
            image: frame.image,
            width: frame.width,
            height: frame.height,
            sequence: frame.sequence,
        });
    }

    pub(crate) async fn refresh_state(&self) {
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            self.page
                .evaluate("({ url: location.href, title: document.title })"),
        )
        .await;
        if let Ok(Ok(value)) = result {
            let url = value.get("url").and_then(Value::as_str).map(str::to_string);
            let title = value
                .get("title")
                .and_then(Value::as_str)
                .map(str::to_string);
            self.update_state(url, title);
        }
    }

    pub(crate) fn update_state(&self, url: Option<String>, title: Option<String>) {
        let event = {
            let mut state = self.state.lock().unwrap();
            let mut changed = false;
            if let Some(url) = url {
                if state.url != url {
                    state.url = url;
                    changed = true;
                }
            }
            if let Some(title) = title {
                if state.title != title {
                    state.title = title;
                    changed = true;
                }
            }
            changed.then(|| SessionEvent::State {
                url: state.url.clone(),
                title: state.title.clone(),
            })
        };
        if let Some(event) = event {
            let _ = self.events_tx.send(event);
        }
    }
}

pub(crate) fn validate_navigation_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let parsed = Url::parse(trimmed).map_err(|_| "目标不是合法 URL".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err("目标仅支持带主机名的 HTTP 或 HTTPS URL".to_string());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("目标 URL 不允许内嵌凭据".to_string());
    }
    Ok(trimmed.to_string())
}

fn browser_failure(error: BrowserError) -> String {
    format!("浏览器操作失败: {error}")
}

fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xff || bytes[1] != 0xd8 {
        return None;
    }
    let mut index = 2;
    while index + 3 < bytes.len() {
        if bytes[index] != 0xff {
            index += 1;
            continue;
        }
        let marker = bytes[index + 1];
        if marker == 0xd8 || marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            index += 2;
            continue;
        }
        if marker == 0xd9 || marker == 0xda {
            break;
        }
        let length = ((bytes[index + 2] as usize) << 8) | bytes[index + 3] as usize;
        if length < 2 || index + 2 + length > bytes.len() {
            break;
        }
        let is_sof =
            (0xc0..=0xcf).contains(&marker) && marker != 0xc4 && marker != 0xc8 && marker != 0xcc;
        if is_sof && length >= 7 && index + 9 <= bytes.len() {
            let height = ((bytes[index + 5] as u32) << 8) | bytes[index + 6] as u32;
            let width = ((bytes[index + 7] as u32) << 8) | bytes[index + 8] as u32;
            return Some((width, height));
        }
        index += 2 + length;
    }
    None
}
