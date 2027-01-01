mod process;
mod types;

#[cfg(test)]
mod tests;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;
use tracing::debug;

use process::{warn_cleanup_errors, ChromeProcess, ProfileLease};
pub use types::{BrowserError, BrowserOptions, CdpEvent, SessionInfo};

#[derive(Clone)]
pub struct BrowserHost {
    inner: Arc<HostInner>,
}

#[derive(Clone)]
pub struct BrowserContext {
    host: BrowserHost,
    id: String,
}

#[derive(Clone)]
pub struct Page {
    host: BrowserHost,
    target_id: String,
    session_id: String,
    browser_context_id: String,
}

struct PendingCall {
    method: String,
    session_id: Option<String>,
    tx: oneshot::Sender<Result<Value, BrowserError>>,
}

#[derive(Clone)]
struct TargetRecord {
    target_id: String,
    target_type: String,
    url: String,
    title: String,
    browser_context_id: Option<String>,
}

#[derive(Default)]
struct SessionState {
    scripts: HashMap<String, Vec<InitScript>>,
    sessions: HashMap<String, SessionInfo>,
    targets: HashMap<String, TargetRecord>,
}

#[derive(Clone)]
struct InitScript {
    source: String,
    world_name: Option<String>,
}

impl InitScript {
    fn main(source: &str) -> Self {
        Self {
            source: source.to_string(),
            world_name: None,
        }
    }

    fn in_world(world_name: &str, source: &str) -> Self {
        Self {
            source: source.to_string(),
            world_name: Some(world_name.to_string()),
        }
    }

    fn params(&self) -> Value {
        match &self.world_name {
            Some(world_name) => json!({ "source": self.source, "worldName": world_name }),
            None => json!({ "source": self.source }),
        }
    }
}

struct HostInner {
    process: ChromeProcess,
    write_tx: mpsc::UnboundedSender<String>,
    pending: Mutex<HashMap<u64, PendingCall>>,
    next_id: AtomicU64,
    state: Mutex<SessionState>,
    events_tx: broadcast::Sender<CdpEvent>,
    init_scripts: Mutex<Vec<InitScript>>,
    bindings: Mutex<Vec<String>>,
    disconnected: AtomicBool,
    closed_tx: watch::Sender<bool>,
    cleanup_lock: tokio::sync::Mutex<()>,
    cleanup_done: AtomicBool,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    shutdown_timeout: Duration,
}

#[derive(Serialize)]
struct Outgoing<'a> {
    id: u64,
    method: &'a str,
    params: Value,
    #[serde(rename = "sessionId", skip_serializing_if = "Option::is_none")]
    session_id: Option<&'a str>,
}

impl BrowserHost {
    pub async fn launch(options: BrowserOptions) -> Result<Self, BrowserError> {
        let profile = ProfileLease::acquire(options.user_data_dir.clone())?;
        let process = ChromeProcess::launch(&options, profile).await?;
        let websocket_url = match process.websocket_url() {
            Ok(url) => url,
            Err(error) => {
                process.cleanup(options.shutdown_timeout).await;
                return Err(error);
            }
        };
        let (websocket, _) = match tokio_tungstenite::connect_async(&websocket_url).await {
            Ok(connected) => connected,
            Err(error) => {
                process.cleanup(options.shutdown_timeout).await;
                return Err(BrowserError::WebSocket(error.to_string()));
            }
        };
        let (mut sink, mut stream) = websocket.split();
        let (write_tx, mut write_rx) = mpsc::unbounded_channel::<String>();
        let writer = tokio::spawn(async move {
            while let Some(text) = write_rx.recv().await {
                if sink.send(Message::Text(text.into())).await.is_err() {
                    break;
                }
            }
            let _ = sink.close().await;
        });
        let (events_tx, _) = broadcast::channel(options.event_capacity.max(1));
        let (closed_tx, _) = watch::channel(false);
        let inner = Arc::new(HostInner {
            process,
            write_tx,
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            state: Mutex::new(SessionState::default()),
            events_tx,
            init_scripts: Mutex::new(
                options
                    .init_scripts
                    .iter()
                    .map(|source| InitScript::main(source))
                    .collect(),
            ),
            bindings: Mutex::new(Vec::new()),
            disconnected: AtomicBool::new(false),
            closed_tx,
            cleanup_lock: tokio::sync::Mutex::new(()),
            cleanup_done: AtomicBool::new(false),
            tasks: Mutex::new(vec![writer]),
            shutdown_timeout: options.shutdown_timeout,
        });
        let weak = Arc::downgrade(&inner);
        let reader = tokio::spawn(async move {
            while let Some(message) = stream.next().await {
                match message {
                    Ok(Message::Text(text)) => {
                        if let Some(inner) = weak.upgrade() {
                            inner.handle_message(&text.to_string());
                        }
                    }
                    Ok(Message::Binary(binary)) => {
                        if let Some(inner) = weak.upgrade() {
                            inner.handle_message(&String::from_utf8_lossy(&binary));
                        }
                    }
                    Ok(Message::Close(_)) => break,
                    Ok(_) => {}
                    Err(error) => {
                        debug!("CDP WebSocket 读取错误: {error}");
                        break;
                    }
                }
            }
            if let Some(inner) = weak.upgrade() {
                inner.mark_disconnected("WebSocket 已关闭");
                let cleanup_weak = Arc::downgrade(&inner);
                tokio::spawn(async move {
                    if let Some(inner) = cleanup_weak.upgrade() {
                        inner.cleanup_after_disconnect().await;
                    }
                });
            }
        });
        inner.tasks.lock().unwrap().push(reader);
        let host = Self { inner };
        if let Err(error) = host
            .call(
                None,
                "Target.setDiscoverTargets",
                json!({ "discover": true }),
            )
            .await
        {
            let _ = host.shutdown().await;
            return Err(error);
        }
        if let Err(error) = host.wait_for_startup_window(options.launch_timeout).await {
            let _ = host.shutdown().await;
            return Err(error);
        }
        Ok(host)
    }

    async fn wait_for_startup_window(&self, timeout: Duration) -> Result<(), BrowserError> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let targets = self.call(None, "Target.getTargets", json!({})).await?;
            let has_page = targets
                .get("targetInfos")
                .and_then(Value::as_array)
                .map(|targets| {
                    targets
                        .iter()
                        .any(|target| target.get("type").and_then(Value::as_str) == Some("page"))
                })
                .unwrap_or(false);
            if has_page {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(BrowserError::Timeout(
                    "等待 Chrome 启动窗口超时；不要通过 extra_args 传入 --no-startup-window"
                        .to_string(),
                ));
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    pub async fn create_context(&self) -> Result<BrowserContext, BrowserError> {
        let result = self
            .call(
                None,
                "Target.createBrowserContext",
                json!({ "disposeOnDetach": false }),
            )
            .await?;
        let id = required_str(&result, "browserContextId")?;
        Ok(BrowserContext {
            host: self.clone(),
            id,
        })
    }

    pub fn default_context(&self) -> BrowserContext {
        BrowserContext {
            host: self.clone(),
            id: String::new(),
        }
    }

    pub async fn call(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
    ) -> Result<Value, BrowserError> {
        self.inner.send_raw(session_id, method, params).await
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<CdpEvent> {
        self.inner.events_tx.subscribe()
    }

    pub async fn add_init_script(&self, source: &str) -> Result<(), BrowserError> {
        self.inner
            .add_global_init_script(InitScript::main(source))
            .await
    }

    pub async fn add_init_script_in_world(
        &self,
        world_name: &str,
        source: &str,
    ) -> Result<(), BrowserError> {
        self.inner
            .add_global_init_script(InitScript::in_world(world_name, source))
            .await
    }

    pub async fn add_binding(&self, name: &str) -> Result<(), BrowserError> {
        self.inner.add_binding(name).await
    }

    pub async fn version(&self) -> Result<String, BrowserError> {
        let result = self.call(None, "Browser.getVersion", json!({})).await?;
        Ok(result
            .get("product")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string())
    }

    pub fn session(&self, session_id: &str) -> Option<SessionInfo> {
        self.inner
            .state
            .lock()
            .unwrap()
            .sessions
            .get(session_id)
            .cloned()
    }

    pub fn pid(&self) -> u32 {
        self.inner.process.pid()
    }

    pub fn profile_dir(&self) -> PathBuf {
        self.inner.process.profile_dir().to_path_buf()
    }

    pub fn is_closed(&self) -> bool {
        *self.inner.closed_tx.borrow()
    }

    pub async fn wait_closed(&self) {
        let mut receiver = self.inner.closed_tx.subscribe();
        if *receiver.borrow() {
            return;
        }
        let _ = receiver.wait_for(|closed| *closed).await;
    }

    pub async fn shutdown(&self) -> Result<(), BrowserError> {
        let _ = tokio::time::timeout(
            self.inner.shutdown_timeout,
            self.inner.send_raw(None, "Browser.close", json!({})),
        )
        .await;
        self.inner.mark_disconnected("浏览器关闭");
        self.inner.cleanup_after_disconnect().await;
        Ok(())
    }
}

impl BrowserContext {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub async fn create_page(&self) -> Result<Page, BrowserError> {
        self.create_page_with_new_window(true).await
    }

    pub async fn create_page_in_window(&self) -> Result<Page, BrowserError> {
        self.create_page_with_new_window(true).await
    }

    /// 同窗口 tab 可能处于 hidden；仅在单个活动页面场景使用。
    pub async fn create_page_in_tab(&self) -> Result<Page, BrowserError> {
        self.create_page_with_new_window(false).await
    }

    async fn create_page_with_new_window(&self, new_window: bool) -> Result<Page, BrowserError> {
        let mut params = json!({
            "url": "about:blank",
            "background": false
        });
        if !self.id.is_empty() {
            params["browserContextId"] = json!(self.id);
        }
        // Chrome 131 对新 BrowserContext 显式传 newWindow=false 会返回 -32000；省略该参数保留 tab 行为。
        if new_window {
            params["newWindow"] = json!(true);
        }
        let created = self.host.call(None, "Target.createTarget", params).await?;
        let target_id = required_str(&created, "targetId")?;
        let attached = self
            .host
            .call(
                None,
                "Target.attachToTarget",
                json!({ "targetId": target_id, "flatten": true }),
            )
            .await?;
        let session_id = required_str(&attached, "sessionId")?;
        let info = self
            .host
            .call(
                None,
                "Target.getTargetInfo",
                json!({ "targetId": target_id }),
            )
            .await?;
        let target_info = info.get("targetInfo").ok_or_else(|| {
            BrowserError::Protocol("Target.getTargetInfo 缺少 targetInfo".to_string())
        })?;
        let record = target_record_from(Some(target_info))
            .ok_or_else(|| BrowserError::Protocol("targetInfo 缺少 targetId".to_string()))?;
        let browser_context_id = record
            .browser_context_id
            .clone()
            .or_else(|| (!self.id.is_empty()).then(|| self.id.clone()));
        self.host.inner.register_page_session(
            &session_id,
            &record,
            browser_context_id.as_deref(),
        );
        self.host.inner.configure_page(&session_id).await?;
        Ok(Page {
            host: self.host.clone(),
            target_id,
            session_id,
            browser_context_id: browser_context_id.unwrap_or_default(),
        })
    }

    pub async fn dispose(&self) -> Result<(), BrowserError> {
        if self.id.is_empty() {
            return Ok(());
        }
        self.host
            .call(
                None,
                "Target.disposeBrowserContext",
                json!({ "browserContextId": self.id }),
            )
            .await?;
        let deadline = tokio::time::Instant::now() + self.host.inner.shutdown_timeout;
        loop {
            let remaining = {
                let state = self.host.inner.state.lock().unwrap();
                state
                    .sessions
                    .values()
                    .any(|info| info.browser_context_id.as_deref() == Some(self.id.as_str()))
                    || state.targets.values().any(|target| {
                        target.browser_context_id.as_deref() == Some(self.id.as_str())
                    })
            };
            if !remaining {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(BrowserError::Timeout(format!(
                    "等待 BrowserContext {} 释放超时",
                    self.id
                )));
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

impl Page {
    pub fn target_id(&self) -> &str {
        &self.target_id
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn browser_context_id(&self) -> &str {
        &self.browser_context_id
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value, BrowserError> {
        self.host.call(Some(&self.session_id), method, params).await
    }

    pub async fn navigate(&self, url: &str) -> Result<(), BrowserError> {
        let result = self.call("Page.navigate", json!({ "url": url })).await?;
        if let Some(error_text) = result.get("errorText").and_then(Value::as_str) {
            if !error_text.is_empty() {
                return Err(BrowserError::Navigation(error_text.to_string()));
            }
        }
        Ok(())
    }

    pub async fn evaluate(&self, expression: &str) -> Result<Value, BrowserError> {
        let response = self
            .call(
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "returnByValue": true,
                    "awaitPromise": true
                }),
            )
            .await?;
        if let Some(exception) = response.get("exceptionDetails") {
            let description = exception
                .get("exception")
                .and_then(|value| value.get("description"))
                .and_then(Value::as_str)
                .or_else(|| exception.get("text").and_then(Value::as_str))
                .unwrap_or("unknown");
            return Err(BrowserError::Evaluation(description.to_string()));
        }
        Ok(response
            .get("result")
            .and_then(|result| result.get("value"))
            .cloned()
            .unwrap_or(Value::Null))
    }

    pub async fn visibility_state(&self) -> Result<String, BrowserError> {
        let response = self
            .call(
                "Runtime.evaluate",
                json!({
                    "expression": "document.visibilityState",
                    "returnByValue": true
                }),
            )
            .await?;
        Ok(response
            .get("result")
            .and_then(|result| result.get("value"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string())
    }

    pub async fn add_init_script(&self, source: &str) -> Result<(), BrowserError> {
        self.add_init_script_record(InitScript::main(source)).await
    }

    pub async fn add_init_script_in_world(
        &self,
        world_name: &str,
        source: &str,
    ) -> Result<(), BrowserError> {
        self.add_init_script_record(InitScript::in_world(world_name, source))
            .await
    }

    async fn add_init_script_record(&self, script: InitScript) -> Result<(), BrowserError> {
        let sessions = {
            let mut state = self.host.inner.state.lock().unwrap();
            let mut queue = VecDeque::from([self.session_id.clone()]);
            let mut sessions = Vec::new();
            while let Some(session_id) = queue.pop_front() {
                let page_like = state
                    .sessions
                    .get(&session_id)
                    .map(|info| info.target_type == "page" || info.target_type == "iframe")
                    .unwrap_or(false);
                if page_like {
                    state
                        .scripts
                        .entry(session_id.clone())
                        .or_default()
                        .push(script.clone());
                    sessions.push(session_id.clone());
                }
                for info in state.sessions.values() {
                    if info.parent_session_id.as_deref() == Some(session_id.as_str()) {
                        queue.push_back(info.session_id.clone());
                    }
                }
            }
            sessions
        };
        let params = script.params();
        for session_id in sessions {
            self.host
                .inner
                .send_raw(
                    Some(&session_id),
                    "Page.addScriptToEvaluateOnNewDocument",
                    params.clone(),
                )
                .await?;
        }
        Ok(())
    }

    pub async fn stop_loading(&self) -> Result<(), BrowserError> {
        self.call("Page.stopLoading", json!({})).await.map(|_| ())
    }

    pub async fn close(&self) -> Result<(), BrowserError> {
        let result = self
            .host
            .call(
                None,
                "Target.closeTarget",
                json!({ "targetId": self.target_id }),
            )
            .await?;
        if !result
            .get("success")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return Err(BrowserError::Protocol(format!(
                "Target.closeTarget 未关闭 {}",
                self.target_id
            )));
        }
        let deadline = tokio::time::Instant::now() + self.host.inner.shutdown_timeout;
        loop {
            let present = {
                let state = self.host.inner.state.lock().unwrap();
                state.targets.contains_key(&self.target_id)
                    || state
                        .sessions
                        .values()
                        .any(|info| info.target_id == self.target_id)
            };
            if !present {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(BrowserError::Timeout(format!(
                    "等待 target {} 销毁超时",
                    self.target_id
                )));
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

impl HostInner {
    fn page_like_sessions(&self) -> Vec<String> {
        self.state
            .lock()
            .unwrap()
            .sessions
            .values()
            .filter(|info| info.target_type == "page" || info.target_type == "iframe")
            .map(|info| info.session_id.clone())
            .collect()
    }

    fn scripts_for(&self, session_id: &str) -> Vec<InitScript> {
        let mut scripts = self.init_scripts.lock().unwrap().clone();
        if let Some(session_scripts) = self.state.lock().unwrap().scripts.get(session_id).cloned() {
            scripts.extend(session_scripts);
        }
        scripts
    }

    async fn add_global_init_script(&self, script: InitScript) -> Result<(), BrowserError> {
        self.init_scripts.lock().unwrap().push(script.clone());
        let params = script.params();
        for session_id in self.page_like_sessions() {
            self.send_raw(
                Some(&session_id),
                "Page.addScriptToEvaluateOnNewDocument",
                params.clone(),
            )
            .await?;
        }
        Ok(())
    }

    async fn add_binding(&self, name: &str) -> Result<(), BrowserError> {
        if !self
            .bindings
            .lock()
            .unwrap()
            .iter()
            .any(|binding| binding == name)
        {
            self.bindings.lock().unwrap().push(name.to_string());
        }
        for session_id in self.page_like_sessions() {
            self.send_raw(
                Some(&session_id),
                "Runtime.addBinding",
                json!({ "name": name }),
            )
            .await?;
        }
        Ok(())
    }

    async fn send_raw(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
    ) -> Result<Value, BrowserError> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let text = serde_json::to_string(&Outgoing {
            id,
            method,
            params,
            session_id,
        })?;
        let (tx, rx) = oneshot::channel();
        {
            let mut pending = self.pending.lock().unwrap();
            if self.disconnected.load(Ordering::SeqCst) {
                return Err(BrowserError::Closed("连接已断开".to_string()));
            }
            pending.insert(
                id,
                PendingCall {
                    method: method.to_string(),
                    session_id: session_id.map(str::to_string),
                    tx,
                },
            );
        }
        let _guard = PendingGuard(self, id);
        self.write_tx
            .send(text)
            .map_err(|_| BrowserError::Closed("写入通道已关闭".into()))?;
        tokio::time::timeout(Duration::from_secs(30), rx)
            .await
            .map_err(|_| BrowserError::Timeout(method.to_owned()))?
            .map_err(|_| BrowserError::Closed("命令响应通道已关闭".into()))?
    }

    fn enqueue(&self, session_id: Option<&str>, method: &str, params: Value) {
        if self.disconnected.load(Ordering::SeqCst) {
            return;
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        match serde_json::to_string(&Outgoing {
            id,
            method,
            params,
            session_id,
        }) {
            Ok(text) => {
                let _ = self.write_tx.send(text);
            }
            Err(error) => debug!("序列化 CDP 命令失败: {error}"),
        }
    }

    async fn configure_page(&self, session_id: &str) -> Result<(), BrowserError> {
        for method in ["Page.enable", "Runtime.enable", "Network.enable"] {
            self.send_raw(Some(session_id), method, json!({})).await?;
        }
        if let Err(error) = self
            .send_raw(Some(session_id), "Performance.enable", json!({}))
            .await
        {
            debug!("Performance.enable 失败: {error}");
        }
        let bindings = self.bindings.lock().unwrap().clone();
        for name in bindings {
            self.send_raw(
                Some(session_id),
                "Runtime.addBinding",
                json!({ "name": name }),
            )
            .await?;
        }
        let scripts = self.scripts_for(session_id);
        for script in scripts {
            self.send_raw(
                Some(session_id),
                "Page.addScriptToEvaluateOnNewDocument",
                script.params(),
            )
            .await?;
        }
        self.send_raw(
            Some(session_id),
            "Target.setAutoAttach",
            json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true }),
        )
        .await?;
        Ok(())
    }

    fn register_page_session(
        &self,
        session_id: &str,
        record: &TargetRecord,
        browser_context_id: Option<&str>,
    ) {
        let mut state = self.state.lock().unwrap();
        state
            .targets
            .insert(record.target_id.clone(), record.clone());
        state.sessions.insert(
            session_id.to_string(),
            SessionInfo {
                session_id: session_id.to_string(),
                target_id: record.target_id.clone(),
                target_type: record.target_type.clone(),
                url: record.url.clone(),
                title: record.title.clone(),
                parent_session_id: None,
                browser_context_id: browser_context_id.map(str::to_string),
            },
        );
    }

    fn configure_attached(&self, session_id: &str, target_type: &str, waiting: bool) {
        if self.disconnected.load(Ordering::SeqCst) {
            return;
        }
        if target_type == "page" || target_type == "iframe" {
            self.enqueue(Some(session_id), "Page.enable", json!({}));
            self.enqueue(Some(session_id), "Runtime.enable", json!({}));
            for name in self.bindings.lock().unwrap().clone() {
                self.enqueue(
                    Some(session_id),
                    "Runtime.addBinding",
                    json!({ "name": name }),
                );
            }
            self.enqueue(Some(session_id), "Network.enable", json!({}));
            self.enqueue(Some(session_id), "Performance.enable", json!({}));
            let scripts = self.scripts_for(session_id);
            for script in scripts {
                self.enqueue(
                    Some(session_id),
                    "Page.addScriptToEvaluateOnNewDocument",
                    script.params(),
                );
            }
            self.enqueue(
                Some(session_id),
                "Target.setAutoAttach",
                json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true }),
            );
        } else {
            self.enqueue(Some(session_id), "Runtime.enable", json!({}));
        }
        if waiting {
            self.enqueue(
                Some(session_id),
                "Runtime.runIfWaitingForDebugger",
                json!({}),
            );
        }
    }

    fn handle_message(&self, text: &str) {
        let value: Value = match serde_json::from_str(text) {
            Ok(value) => value,
            Err(error) => {
                debug!("CDP 消息解析失败: {error}");
                return;
            }
        };
        if let Some(id) = value.get("id").and_then(Value::as_u64) {
            let pending = self.pending.lock().unwrap().remove(&id);
            let Some(pending) = pending else {
                return;
            };
            if let Some(error) = value.get("error") {
                let code = error.get("code").and_then(Value::as_i64).unwrap_or(0);
                let message = error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_string();
                let _ = pending.tx.send(Err(BrowserError::Cdp {
                    method: pending.method,
                    code,
                    message,
                }));
            } else {
                let result = value.get("result").cloned().unwrap_or(Value::Null);
                let _ = pending.tx.send(Ok(result));
            }
            return;
        }
        let Some(method) = value.get("method").and_then(Value::as_str) else {
            return;
        };
        let params = value.get("params").cloned().unwrap_or(Value::Null);
        let session_id = value
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_string);
        self.handle_event(method, params, session_id);
    }

    fn handle_event(&self, method: &str, params: Value, session_id: Option<String>) {
        let mut attached_child: Option<(String, String, bool)> = None;
        let mut failed_sessions: Vec<(String, &'static str)> = Vec::new();
        let event = {
            let mut state = self.state.lock().unwrap();
            let session = session_id
                .as_ref()
                .and_then(|session_id| state.sessions.get(session_id).cloned());
            let mut event = CdpEvent {
                session_id: session_id.clone(),
                target_id: session.as_ref().map(|info| info.target_id.clone()),
                target_type: session.as_ref().map(|info| info.target_type.clone()),
                parent_session_id: session
                    .as_ref()
                    .and_then(|info| info.parent_session_id.clone()),
                browser_context_id: session
                    .as_ref()
                    .and_then(|info| info.browser_context_id.clone()),
                method: method.to_string(),
                params: params.clone(),
            };
            match method {
                "Target.targetCreated" | "Target.targetInfoChanged" => {
                    if let Some(record) = target_record_from(params.get("targetInfo")) {
                        if event.target_id.is_none() {
                            event.target_id = Some(record.target_id.clone());
                            event.target_type = Some(record.target_type.clone());
                            event.browser_context_id = record.browser_context_id.clone();
                        }
                        for info in state
                            .sessions
                            .values_mut()
                            .filter(|info| info.target_id == record.target_id)
                        {
                            info.target_type = record.target_type.clone();
                            info.url = record.url.clone();
                            info.title = record.title.clone();
                            info.browser_context_id = record.browser_context_id.clone();
                        }
                        state.targets.insert(record.target_id.clone(), record);
                    }
                }
                "Target.attachedToTarget" => {
                    let child_session = params.get("sessionId").and_then(Value::as_str);
                    if let (Some(child_session), Some(record)) =
                        (child_session, target_record_from(params.get("targetInfo")))
                    {
                        let waiting = params
                            .get("waitingForDebugger")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        if event.target_id.is_none() {
                            event.target_id = Some(record.target_id.clone());
                            event.target_type = Some(record.target_type.clone());
                            event.browser_context_id = record.browser_context_id.clone();
                        }
                        state
                            .targets
                            .insert(record.target_id.clone(), record.clone());
                        state.sessions.insert(
                            child_session.to_string(),
                            SessionInfo {
                                session_id: child_session.to_string(),
                                target_id: record.target_id.clone(),
                                target_type: record.target_type.clone(),
                                url: record.url.clone(),
                                title: record.title.clone(),
                                parent_session_id: session_id.clone(),
                                browser_context_id: record.browser_context_id.clone(),
                            },
                        );
                        if let Some(parent) = &session_id {
                            if let Some(scripts) = state.scripts.get(parent).cloned() {
                                state.scripts.insert(child_session.to_owned(), scripts);
                            }
                            attached_child = Some((
                                child_session.to_string(),
                                record.target_type.clone(),
                                waiting,
                            ));
                        }
                    }
                }
                "Target.detachedFromTarget" => {
                    if let Some(child_session) = params.get("sessionId").and_then(Value::as_str) {
                        state.scripts.remove(child_session);
                        if let Some(info) = state.sessions.remove(child_session) {
                            if event.target_id.is_none() {
                                event.target_id = Some(info.target_id.clone());
                                event.target_type = Some(info.target_type.clone());
                                event.browser_context_id = info.browser_context_id.clone();
                            }
                            failed_sessions.push((child_session.to_string(), "target 已分离"));
                        }
                    }
                }
                "Target.targetDestroyed" => {
                    if let Some(target_id) = params.get("targetId").and_then(Value::as_str) {
                        let record = state.targets.remove(target_id);
                        let sessions: Vec<SessionInfo> = state
                            .sessions
                            .values()
                            .filter(|info| info.target_id == target_id)
                            .cloned()
                            .collect();
                        for info in &sessions {
                            state.sessions.remove(&info.session_id);
                            state.scripts.remove(&info.session_id);
                            failed_sessions.push((info.session_id.clone(), "target 已销毁"));
                        }
                        if event.target_id.is_none() {
                            event.target_id = Some(target_id.to_string());
                            event.target_type = record
                                .as_ref()
                                .map(|record| record.target_type.clone())
                                .or_else(|| sessions.first().map(|info| info.target_type.clone()));
                            event.browser_context_id = record
                                .as_ref()
                                .and_then(|record| record.browser_context_id.clone())
                                .or_else(|| {
                                    sessions
                                        .first()
                                        .and_then(|info| info.browser_context_id.clone())
                                });
                        }
                    }
                }
                "Target.targetCrashed" => {
                    if let Some(target_id) = params.get("targetId").and_then(Value::as_str) {
                        let record = state.targets.get(target_id);
                        if event.target_id.is_none() {
                            event.target_id = Some(target_id.to_string());
                            event.target_type = record.map(|record| record.target_type.clone());
                            event.browser_context_id =
                                record.and_then(|record| record.browser_context_id.clone());
                        }
                        let sessions: Vec<String> = state
                            .sessions
                            .values()
                            .filter(|info| info.target_id == target_id)
                            .map(|info| info.session_id.clone())
                            .collect();
                        for session_id in sessions {
                            failed_sessions.push((session_id, "target 已崩溃"));
                        }
                    }
                }
                _ => {}
            }
            event
        };
        for (session_id, reason) in failed_sessions {
            self.fail_pending_session(&session_id, reason);
        }
        if let Some((session_id, target_type, waiting)) = attached_child {
            self.configure_attached(&session_id, &target_type, waiting);
        }
        let _ = self.events_tx.send(event);
    }

    fn fail_pending_session(&self, session_id: &str, reason: &str) {
        let mut pending = self.pending.lock().unwrap();
        let ids: Vec<u64> = pending
            .iter()
            .filter(|(_, call)| call.session_id.as_deref() == Some(session_id))
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            if let Some(call) = pending.remove(&id) {
                let _ = call.tx.send(Err(BrowserError::Closed(reason.to_string())));
            }
        }
    }

    fn fail_all_pending(&self, reason: &str) {
        let mut pending = self.pending.lock().unwrap();
        for (_, call) in pending.drain() {
            let _ = call.tx.send(Err(BrowserError::Closed(reason.to_string())));
        }
    }

    fn mark_disconnected(&self, reason: &str) {
        if self.disconnected.swap(true, Ordering::SeqCst) {
            return;
        }
        self.fail_all_pending(reason);
        let mut state = self.state.lock().unwrap();
        state.sessions.clear();
        state.targets.clear();
    }

    async fn cleanup_after_disconnect(&self) {
        let _guard = self.cleanup_lock.lock().await;
        if self.cleanup_done.load(Ordering::SeqCst) {
            return;
        }
        let errors = self.process.cleanup(self.shutdown_timeout).await;
        warn_cleanup_errors(&errors);
        self.cleanup_done.store(true, Ordering::SeqCst);
        self.closed_tx.send_replace(true);
        let tasks = {
            let mut tasks = self.tasks.lock().unwrap();
            std::mem::take(&mut *tasks)
        };
        for task in tasks {
            task.abort();
        }
    }
}

struct PendingGuard<'a>(&'a HostInner, u64);
impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        self.0.pending.lock().unwrap().remove(&self.1);
    }
}

impl Drop for HostInner {
    fn drop(&mut self) {
        self.process.emergency_cleanup();
        if let Ok(mut tasks) = self.tasks.lock() {
            for task in tasks.drain(..) {
                task.abort();
            }
        }
    }
}

fn required_str(value: &Value, field: &str) -> Result<String, BrowserError> {
    value
        .get(field)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| BrowserError::Protocol(format!("缺少字段 {field}")))
}

fn target_record_from(value: Option<&Value>) -> Option<TargetRecord> {
    let value = value?;
    Some(TargetRecord {
        target_id: value.get("targetId")?.as_str()?.to_string(),
        target_type: value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        url: value
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        title: value
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        browser_context_id: value
            .get("browserContextId")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}
