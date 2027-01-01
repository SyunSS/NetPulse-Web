use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;
use tracing::debug;

use crate::capture::browser::{BrowserHost, Page};
use crate::measurement::ids;
use crate::measurement::model::{
    Artifact, ArtifactKind, ArtifactVisibility, InvalidReason, ModePolicy, ReasonCode,
    RequestSummary, SampleStatus, SourceKind, TimelineEventKind, Window,
};

use super::probe;
use super::support::{cancelled_outcome, error, event, outcome, source, CaptureClock, SampleSet};

const SOURCE_NAME: &str = "netpulse-web-capture";

#[derive(Clone, Debug)]
struct Timing {
    dns_start: f64,
    dns_end: f64,
    connect_start: f64,
    connect_end: f64,
    ssl_start: f64,
    ssl_end: f64,
    send_start: f64,
    receive_headers_end: f64,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            dns_start: -1.0,
            dns_end: -1.0,
            connect_start: -1.0,
            connect_end: -1.0,
            ssl_start: -1.0,
            ssl_end: -1.0,
            send_start: -1.0,
            receive_headers_end: -1.0,
        }
    }
}

fn timing_from(value: &Value) -> Timing {
    let number = |key: &str| value.get(key).and_then(Value::as_f64).unwrap_or(-1.0);
    Timing {
        dns_start: number("dnsStart"),
        dns_end: number("dnsEnd"),
        connect_start: number("connectStart"),
        connect_end: number("connectEnd"),
        ssl_start: number("sslStart"),
        ssl_end: number("sslEnd"),
        send_start: number("sendStart"),
        receive_headers_end: number("receiveHeadersEnd"),
    }
}

#[derive(Clone)]
struct RequestRecord {
    key: String,
    session_id: String,
    url: String,
    method: String,
    resource_type: String,
    frame_id: Option<String>,
    status: Option<u16>,
    mime_type: Option<String>,
    protocol: Option<String>,
    from_disk_cache: bool,
    from_prefetch_cache: bool,
    from_service_worker: bool,
    served_from_cache: bool,
    failed: bool,
    complete: bool,
    transport_complete: bool,
    delegated: bool,
    delegated_to: Option<String>,
    duplicate: bool,
    canceled: bool,
    error_text: Option<String>,
    blocked_reason: Option<String>,
    data_events: u64,
    decoded_bytes: u64,
    encoded_chunk_bytes: u64,
    response_encoded_length: u64,
    transfer_bytes: Option<u64>,
    content_length: Option<u64>,
    content_encoding: bool,
    started_at_ms: f64,
    finished_at_ms: Option<f64>,
    wall_time_ms: Option<f64>,
    connection_reused: Option<bool>,
    timing: Option<Timing>,
    redirects: Vec<(String, u16)>,
}

impl RequestRecord {
    fn new(session_id: &str, request_id: &str, elapsed_ms: f64) -> Self {
        Self {
            key: format!("{session_id}:{request_id}"),
            session_id: session_id.to_string(),
            url: String::new(),
            method: String::new(),
            resource_type: String::new(),
            frame_id: None,
            status: None,
            mime_type: None,
            protocol: None,
            from_disk_cache: false,
            from_prefetch_cache: false,
            from_service_worker: false,
            served_from_cache: false,
            failed: false,
            complete: false,
            transport_complete: false,
            delegated: false,
            delegated_to: None,
            duplicate: false,
            canceled: false,
            error_text: None,
            blocked_reason: None,
            data_events: 0,
            decoded_bytes: 0,
            encoded_chunk_bytes: 0,
            response_encoded_length: 0,
            transfer_bytes: None,
            content_length: None,
            content_encoding: false,
            started_at_ms: elapsed_ms,
            finished_at_ms: None,
            wall_time_ms: None,
            connection_reused: None,
            timing: None,
            redirects: Vec::new(),
        }
    }

    fn terminal(&self) -> bool {
        self.complete || self.failed || self.transport_complete || self.delegated || self.duplicate
    }

    fn failed_resource(&self) -> bool {
        self.failed || self.status.is_some_and(|status| status >= 400)
    }

    fn bytes(&self) -> Option<u64> {
        if let Some(bytes) = self.transfer_bytes {
            return Some(bytes);
        }
        if self.transport_complete {
            return Some(self.response_encoded_length + self.encoded_chunk_bytes);
        }
        None
    }

    fn duration_ms(&self) -> Option<f64> {
        self.finished_at_ms
            .map(|finished| (finished - self.started_at_ms).max(0.0))
    }
}

struct CollectorState {
    browser_context_id: String,
    page_session_id: String,
    main_frame_id: Option<String>,
    requests: HashMap<String, RequestRecord>,
    request_order: Vec<String>,
    inflight: HashSet<String>,
    delegated_frames: HashMap<String, String>,
    known_sessions: HashSet<String>,
    load_seen: bool,
    dom_content_loaded_at_ms: Option<f64>,
    world_name: String,
    world_contexts: HashMap<u64, String>,
    initialized_context: Option<u64>,
    binding_name: String,
    last_activity: Instant,
    activity_generation: u64,
    disconnected: bool,
}

impl CollectorState {
    fn new(
        browser_context_id: String,
        page_session_id: String,
        main_frame_id: Option<String>,
        world_name: String,
        binding_name: String,
    ) -> Self {
        let mut known_sessions = HashSet::new();
        known_sessions.insert(page_session_id.clone());
        Self {
            browser_context_id,
            page_session_id,
            main_frame_id,
            requests: HashMap::new(),
            request_order: Vec::new(),
            inflight: HashSet::new(),
            delegated_frames: HashMap::new(),
            known_sessions,
            load_seen: false,
            dom_content_loaded_at_ms: None,
            world_name,
            world_contexts: HashMap::new(),
            initialized_context: None,
            binding_name,
            last_activity: Instant::now(),
            activity_generation: 0,
            disconnected: false,
        }
    }

    fn accepts(&self, event: &crate::capture::browser::CdpEvent) -> bool {
        if event.browser_context_id.as_deref() == Some(self.browser_context_id.as_str()) {
            return true;
        }
        event
            .session_id
            .as_deref()
            .is_some_and(|session| self.known_sessions.contains(session))
    }

    fn touch(&mut self) {
        self.last_activity = Instant::now();
        self.activity_generation = self.activity_generation.wrapping_add(1);
    }

    fn candidate(&self) -> bool {
        self.load_seen && self.inflight.is_empty()
    }

    fn world_context(&self) -> Option<u64> {
        let id = self.initialized_context?;
        (self.world_contexts.get(&id)? == self.main_frame_id.as_ref()?).then_some(id)
    }

    fn main_document(&self) -> Option<&RequestRecord> {
        let mut fallback = None;
        for key in self.request_order.iter().rev() {
            let record = self.requests.get(key)?;
            if record.duplicate || record.resource_type != "Document" {
                continue;
            }
            if record.session_id != self.page_session_id {
                continue;
            }
            if record.frame_id == self.main_frame_id {
                return Some(record);
            }
            if fallback.is_none() {
                fallback = Some(record);
            }
        }
        fallback
    }

    fn resource_records(&self) -> Vec<&RequestRecord> {
        let main_key = self.main_document().map(|record| record.key.clone());
        self.request_order
            .iter()
            .filter_map(|key| self.requests.get(key))
            .filter(|record| {
                !record.duplicate
                    && Some(&record.key) != main_key.as_ref()
                    && !record.url.starts_with("data:")
            })
            .collect()
    }

    fn process(&mut self, event: &crate::capture::browser::CdpEvent, clock: &CaptureClock) {
        let session_id = event.session_id.clone().unwrap_or_default();
        let params = &event.params;
        match event.method.as_str() {
            "Network.requestWillBeSent" => self.on_request(&session_id, params, clock),
            "Network.responseReceived" => self.on_response(&session_id, params, clock),
            "Network.dataReceived" => self.on_data(&session_id, params, clock),
            "Network.loadingFinished" => self.on_finished(&session_id, params, clock),
            "Network.loadingFailed" => self.on_failed(&session_id, params, clock),
            "Network.requestServedFromCache" => {
                if let Some(record) = self.record_mut(&session_id, params) {
                    record.served_from_cache = true;
                }
            }
            "Runtime.bindingCalled" => self.on_binding(&session_id, params),
            "Runtime.executionContextCreated" if session_id == self.page_session_id => {
                let context = &params["context"];
                if context["name"] == self.world_name {
                    if let (Some(frame), Some(id)) = (
                        context["auxData"]["frameId"].as_str(),
                        context["id"].as_u64(),
                    ) {
                        self.world_contexts.insert(id, frame.to_string());
                    }
                }
            }
            "Runtime.executionContextDestroyed" if session_id == self.page_session_id => {
                if let Some(id) = params.get("executionContextId").and_then(Value::as_u64) {
                    self.world_contexts.remove(&id);
                    if self.initialized_context == Some(id) {
                        self.initialized_context = None;
                    }
                }
            }
            "Runtime.executionContextsCleared" if session_id == self.page_session_id => {
                self.world_contexts.clear();
                self.initialized_context = None;
            }
            "Page.loadEventFired" => {
                if session_id == self.page_session_id {
                    self.load_seen = true;
                    self.touch();
                }
            }
            "Page.domContentEventFired" => {
                if session_id == self.page_session_id {
                    self.dom_content_loaded_at_ms = Some(clock.elapsed_ms());
                    self.touch();
                }
            }
            "Page.frameNavigated" => {
                if session_id == self.page_session_id {
                    let frame = &params["frame"];
                    if frame.get("parentId").is_none() {
                        self.main_frame_id =
                            frame.get("id").and_then(Value::as_str).map(str::to_string);
                    }
                }
            }
            "Target.attachedToTarget" => self.on_attached(params),
            "Target.detachedFromTarget" => {
                if let Some(child) = params.get("sessionId").and_then(Value::as_str) {
                    self.known_sessions.remove(child);
                }
            }
            _ => {}
        }
    }

    fn record_mut(&mut self, session_id: &str, params: &Value) -> Option<&mut RequestRecord> {
        let request_id = params.get("requestId").and_then(Value::as_str)?;
        let key = format!("{session_id}:{request_id}");
        self.requests.get_mut(&key)
    }

    fn ensure_record(
        &mut self,
        session_id: &str,
        request_id: &str,
        clock: &CaptureClock,
    ) -> &mut RequestRecord {
        let key = format!("{session_id}:{request_id}");
        if !self.requests.contains_key(&key) {
            self.request_order.push(key.clone());
            self.requests.insert(
                key.clone(),
                RequestRecord::new(session_id, request_id, clock.elapsed_ms()),
            );
        }
        self.requests
            .get_mut(&key)
            .expect("request record inserted")
    }

    fn on_request(&mut self, session_id: &str, params: &Value, clock: &CaptureClock) {
        let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        let key = format!("{session_id}:{request_id}");
        let existed = self.requests.contains_key(&key);
        let elapsed = clock.elapsed_ms();
        let url = params
            .pointer("/request/url")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let method = params
            .pointer("/request/method")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let resource_type = params
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let frame_id = params
            .get("frameId")
            .and_then(Value::as_str)
            .map(str::to_string);
        let wall_time_ms = params
            .get("wallTime")
            .and_then(Value::as_f64)
            .map(|value| value * 1000.0);

        if !existed {
            {
                let record = self.ensure_record(session_id, request_id, clock);
                record.url = url.clone();
                record.method = method;
                record.resource_type = resource_type.clone();
                record.frame_id = frame_id.clone();
                record.started_at_ms = elapsed;
                record.wall_time_ms = wall_time_ms;
            }
            if !url.starts_with("data:") {
                self.inflight.insert(key.clone());
            }
            if resource_type == "Document" {
                let delegated_child = frame_id
                    .as_deref()
                    .and_then(|frame| self.delegated_frames.get(frame))
                    .cloned();
                if let Some(child_session) = delegated_child {
                    if child_session != session_id {
                        let child_canonical = self.requests.values().any(|record| {
                            record.key != key
                                && record.resource_type == "Document"
                                && record.frame_id == frame_id
                                && record.session_id == child_session
                                && !record.duplicate
                        });
                        if child_canonical {
                            if let Some(record) = self.requests.get_mut(&key) {
                                record.duplicate = true;
                            }
                        } else if let Some(record) = self.requests.get_mut(&key) {
                            record.delegated = true;
                            record.delegated_to = Some(child_session);
                        }
                        self.inflight.remove(&key);
                    } else {
                        let parent_delegated = self.requests.values().any(|record| {
                            record.key != key
                                && record.resource_type == "Document"
                                && record.frame_id == frame_id
                                && record.delegated
                                && record.session_id != child_session
                        });
                        if parent_delegated {
                            if let Some(record) = self.requests.get_mut(&key) {
                                record.duplicate = true;
                            }
                            self.inflight.remove(&key);
                        }
                    }
                }
            }
        }
        if params.get("redirectResponse").is_some() {
            let redirect = &params["redirectResponse"];
            let status = redirect
                .get("status")
                .and_then(Value::as_u64)
                .unwrap_or_default() as u16;
            let redirect_url = redirect
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let record = self.ensure_record(session_id, request_id, clock);
            record.redirects.push((redirect_url, status));
            record.url = url;
            record.wall_time_ms = wall_time_ms;
            record.resource_type = resource_type;
            record.frame_id = frame_id;
        }
        self.touch();
    }

    fn on_response(&mut self, session_id: &str, params: &Value, clock: &CaptureClock) {
        let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        let record = self.ensure_record(session_id, request_id, clock);
        let response = &params["response"];
        if record.url.is_empty() {
            record.url = response
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
        }
        record.status = response
            .get("status")
            .and_then(Value::as_u64)
            .map(|value| value as u16);
        record.mime_type = response
            .get("mimeType")
            .and_then(Value::as_str)
            .map(str::to_string);
        record.protocol = response
            .get("protocol")
            .and_then(Value::as_str)
            .map(str::to_string);
        record.from_disk_cache = response
            .get("fromDiskCache")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        record.from_prefetch_cache = response
            .get("fromPrefetchCache")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        record.from_service_worker = response
            .get("fromServiceWorker")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        record.connection_reused = response.get("connectionReused").and_then(Value::as_bool);
        record.response_encoded_length = response
            .get("encodedDataLength")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        record.timing = response.get("timing").map(timing_from);
        if let Some(headers) = response.get("headers").and_then(Value::as_object) {
            for (name, value) in headers {
                let lower = name.to_ascii_lowercase();
                if lower == "content-length" {
                    record.content_length =
                        value.as_str().and_then(|text| text.parse::<u64>().ok());
                }
                if lower == "content-encoding" {
                    record.content_encoding = value.as_str().is_some_and(|text| !text.is_empty());
                }
            }
        }
        if record.resource_type.is_empty() {
            record.resource_type = params
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
        }
    }

    fn on_data(&mut self, session_id: &str, params: &Value, clock: &CaptureClock) {
        let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        let key = format!("{session_id}:{request_id}");
        let mut transport_complete = false;
        {
            let Some(record) = self.requests.get_mut(&key) else {
                return;
            };
            record.data_events += 1;
            record.decoded_bytes += params
                .get("dataLength")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            record.encoded_chunk_bytes += params
                .get("encodedDataLength")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let content_length = record.content_length;
            let eligible = !record.complete
                && !record.failed
                && !record.transport_complete
                && record.resource_type == "Fetch"
                && record.protocol.as_deref() == Some("http/1.1")
                && !record.content_encoding;
            if eligible
                && content_length
                    .is_some_and(|length| length > 0 && record.encoded_chunk_bytes == length)
            {
                record.transport_complete = true;
                record.finished_at_ms = Some(clock.elapsed_ms());
                transport_complete = true;
            }
        }
        if transport_complete {
            self.inflight.remove(&key);
            self.touch();
        }
    }

    fn on_finished(&mut self, session_id: &str, params: &Value, clock: &CaptureClock) {
        let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        let key = format!("{session_id}:{request_id}");
        if let Some(record) = self.requests.get_mut(&key) {
            record.complete = true;
            record.transfer_bytes = params.get("encodedDataLength").and_then(Value::as_u64);
            record.finished_at_ms = Some(clock.elapsed_ms());
            self.inflight.remove(&key);
            self.touch();
        }
    }

    fn on_failed(&mut self, session_id: &str, params: &Value, clock: &CaptureClock) {
        let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        let key = format!("{session_id}:{request_id}");
        if let Some(record) = self.requests.get_mut(&key) {
            record.failed = true;
            record.error_text = params
                .get("errorText")
                .and_then(Value::as_str)
                .map(str::to_string);
            record.canceled = params
                .get("canceled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            record.blocked_reason = params
                .get("blockedReason")
                .and_then(Value::as_str)
                .map(str::to_string);
            record.finished_at_ms = Some(clock.elapsed_ms());
            self.inflight.remove(&key);
            self.touch();
        }
    }

    fn on_binding(&mut self, session_id: &str, params: &Value) {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if name != self.binding_name {
            return;
        }
        let payload = params
            .get("payload")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let value: Value = match serde_json::from_str(payload) {
            Ok(value) => value,
            Err(_) => return,
        };
        let kind = value
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or_default();
        // 同源 iframe 可触发同名空世界，只有探针主动上报的上下文可用于采样。
        if kind == "hello" && session_id == self.page_session_id && value["payload"]["top"] == true
        {
            self.initialized_context = params["executionContextId"]
                .as_u64()
                .filter(|id| self.world_contexts.contains_key(id));
        }
        if kind == "observer" || kind == "lifecycle" {
            self.touch();
        }
    }

    fn on_attached(&mut self, params: &Value) {
        let target_info = &params["targetInfo"];
        let target_type = target_info
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let child_session = params
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_string);
        let target_id = target_info
            .get("targetId")
            .and_then(Value::as_str)
            .map(str::to_string);
        let (Some(child_session), Some(target_id)) = (child_session, target_id) else {
            return;
        };
        self.known_sessions.insert(child_session.clone());
        if target_type != "iframe" {
            return;
        }
        self.delegated_frames
            .insert(target_id.clone(), child_session.clone());
        for record in self.requests.values_mut() {
            if record.session_id == child_session {
                continue;
            }
            if record.resource_type != "Document" {
                continue;
            }
            if record.frame_id.as_deref() != Some(target_id.as_str()) {
                continue;
            }
            if record.terminal() {
                continue;
            }
            record.delegated = true;
            record.delegated_to = Some(child_session.clone());
            self.inflight.remove(&record.key);
        }
    }
}

pub(super) enum BarrierResult {
    Completed,
    Canceled,
    TimedOut,
    NotReady,
    Failed(String),
}

async fn evaluate_in_world(
    host: &BrowserHost,
    page: &Page,
    context_id: Option<u64>,
    expression: &str,
    await_promise: bool,
) -> Result<Value, String> {
    let Some(context_id) = context_id else {
        return Err("probe-context-missing".to_string());
    };
    let response = host
        .call(
            Some(page.session_id()),
            "Runtime.evaluate",
            json!({
                "contextId": context_id,
                "expression": expression,
                "returnByValue": true,
                "awaitPromise": await_promise
            }),
        )
        .await
        .map_err(|error| error.to_string())?;
    if let Some(exception) = response.get("exceptionDetails") {
        let description = exception
            .pointer("/exception/description")
            .and_then(Value::as_str)
            .or_else(|| exception.get("text").and_then(Value::as_str))
            .unwrap_or("unknown");
        return Err(description.to_string());
    }
    Ok(response
        .pointer("/result/value")
        .cloned()
        .unwrap_or(Value::Null))
}

pub(super) async fn render_barrier(
    host: &BrowserHost,
    page: &Page,
    state_name: &str,
    context_id: Option<u64>,
    require_paint: bool,
    cancel: &CancellationToken,
    deadline: tokio::time::Instant,
) -> BarrierResult {
    if context_id.is_none() {
        return BarrierResult::NotReady;
    }
    let expression = format!(
        "(function(){{var s=globalThis[{}];return s&&typeof s.nextFrame==='function'?s.nextFrame({}):Promise.resolve(-1);}})()",
        serde_json::to_string(state_name).unwrap_or_else(|_| "\"\"".into()),
        if require_paint { "true" } else { "false" }
    );
    tokio::select! {
        biased;
        _ = cancel.cancelled() => BarrierResult::Canceled,
        _ = tokio::time::sleep_until(deadline) => BarrierResult::TimedOut,
        result = evaluate_in_world(host, page, context_id, &expression, true) => match result {
            Ok(value) if value.as_f64().is_some_and(|v| v >= 0.0) => BarrierResult::Completed,
            Ok(_) => BarrierResult::NotReady,
            Err(error) if error.contains("Cannot find context") => BarrierResult::NotReady,
            Err(error) => BarrierResult::Failed(error),
        }
    }
}

fn drain_events(
    receiver: &mut tokio::sync::broadcast::Receiver<crate::capture::browser::CdpEvent>,
    state: &mut CollectorState,
    clock: &CaptureClock,
) {
    loop {
        match receiver.try_recv() {
            Ok(event) => {
                if state.accepts(&event) {
                    state.process(&event, clock);
                }
            }
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(skipped)) => {
                debug!("网页采集事件通道丢弃 {skipped} 条事件");
            }
            Err(_) => break,
        }
    }
}

fn snapshot_expression(state_name: &str) -> String {
    format!(
        "(function(){{var s=globalThis[{}];return s&&typeof s.snapshot==='function'?s.snapshot():null;}})()",
        serde_json::to_string(state_name).unwrap_or_else(|_| "\"\"".into())
    )
}

async fn take_snapshot(
    host: &BrowserHost,
    page: &Page,
    state_name: &str,
    context_id: Option<u64>,
    timeout: Duration,
) -> Option<Value> {
    let expression = snapshot_expression(state_name);
    match tokio::time::timeout(
        timeout,
        evaluate_in_world(host, page, context_id, &expression, false),
    )
    .await
    {
        Ok(Ok(value)) if !value.is_null() => Some(value),
        Ok(Ok(_)) => None,
        Ok(Err(error)) => {
            debug!("网页探针快照失败: {error}");
            None
        }
        Err(_) => {
            debug!("网页探针快照超时");
            None
        }
    }
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|value| value.is_finite())
}

fn observe_phase(
    samples: &mut SampleSet,
    metric_id: &str,
    timing: Option<&Timing>,
    kind: Phase,
    connection_reused: bool,
) {
    let Some(timing) = timing else {
        samples.unavailable(
            metric_id,
            SampleStatus::Nullable,
            ReasonCode::ResourceTimingUnavailable,
            Some("主文档响应缺少网络阶段计时".into()),
        );
        return;
    };
    let (start, end) = match kind {
        Phase::Dns => (timing.dns_start, timing.dns_end),
        Phase::Tcp => (timing.connect_start, timing.connect_end),
        Phase::Tls => (timing.ssl_start, timing.ssl_end),
    };
    if connection_reused || start < 0.0 || end < 0.0 {
        samples.unavailable(
            metric_id,
            SampleStatus::Nullable,
            ReasonCode::ConnectReused,
            Some("主文档连接复用或对应阶段未发生".into()),
        );
        return;
    }
    samples.observe(metric_id, (end - start).max(0.0));
}

enum Phase {
    Dns,
    Tcp,
    Tls,
}

fn apply_snapshot_metrics(samples: &mut SampleSet, snapshot: &Value, timed_out: bool) {
    let navigation = &snapshot["navigation"];
    let nav_present = navigation.is_object();
    if nav_present {
        let start_time = number(&navigation["startTime"]).unwrap_or(0.0);
        if let Some(value) = number(&navigation["domContentLoadedEventEnd"]) {
            if value > 0.0 {
                samples.observe(
                    "website.dom_content_loaded_ms",
                    (value - start_time).max(0.0),
                );
            }
        }
        if let Some(value) = number(&navigation["loadEventEnd"]) {
            if value > 0.0 {
                samples.observe("website.load_ms", (value - start_time).max(0.0));
            }
        }
        if let Some(value) = number(&navigation["transferSize"]) {
            samples.observe("website.transfer_bytes", value.max(0.0));
        }
        if let Some(value) = number(&navigation["responseStatus"]) {
            if value > 0.0 {
                samples.observe("website.response_status", value);
            }
        }
    }

    let paints = snapshot["paints"].as_array();
    let fcp = paints.and_then(|entries| {
        entries
            .iter()
            .find(|entry| {
                entry.get("name").and_then(Value::as_str) == Some("first-contentful-paint")
            })
            .and_then(|entry| number(&entry["startTime"]))
    });
    if let Some(value) = fcp {
        samples.observe("website.fcp_ms", value);
    } else if !timed_out {
        samples.unavailable(
            "website.fcp_ms",
            SampleStatus::Nullable,
            ReasonCode::NoPaint,
            Some("观测窗口内没有 first-contentful-paint 条目".into()),
        );
    }

    let lcp = number(&snapshot["lcp"]["entry"]["startTime"]);
    if let Some(value) = lcp {
        samples.observe("website.lcp_ms", value);
    } else if !timed_out {
        samples.unavailable(
            "website.lcp_ms",
            SampleStatus::Nullable,
            ReasonCode::NoCandidates,
            Some("观测窗口内没有 largest-contentful-paint 候选".into()),
        );
    }

    if let Some(value) = number(&snapshot["cls"]["value"]) {
        samples.observe("website.cls", value);
    }
    if let Some(value) = number(&snapshot["longtasks"]["count"]) {
        samples.observe("website.long_task_count", value);
    }
    if let Some(value) = number(&snapshot["longtasks"]["totalDuration"]) {
        samples.observe("website.long_task_total_ms", value);
    }
}

fn build_request_artifact(
    state: &CollectorState,
    window: &Window,
    clock: &CaptureClock,
) -> Option<Artifact> {
    let requests: Vec<RequestSummary> = state
        .request_order
        .iter()
        .filter_map(|key| state.requests.get(key))
        .filter(|record| !record.duplicate)
        .map(|record| RequestSummary {
            request_id: record.key.clone(),
            status: record.status,
            bytes: record.bytes(),
            duration_ms: record.duration_ms(),
            resource_type: if record.resource_type.is_empty() {
                "Other".to_string()
            } else {
                record.resource_type.clone()
            },
        })
        .collect();
    if requests.is_empty() {
        return None;
    }
    Some(Artifact {
        artifact_id: ids::artifact_id(),
        kind: ArtifactKind::RequestSummary,
        created_at: clock.now_string(),
        captured_window: window.clone(),
        visibility: ArtifactVisibility::User,
        media_type: None,
        storage_key: None,
        size_bytes: None,
        sha256: None,
        requests: Some(requests),
    })
}

pub(crate) async fn run(
    host: &BrowserHost,
    page: &Page,
    target: &str,
    policy: &ModePolicy,
    clock: &CaptureClock,
    cancel: CancellationToken,
) -> crate::capture::outcome::CaptureOutcome {
    let mut samples = SampleSet::new(&policy.metric_ids, SOURCE_NAME);
    let event_source = source(SourceKind::Browser, SOURCE_NAME);
    let mut events = Vec::new();
    let max_wall_ms = policy.window.max_wall_ms.unwrap_or(30_000);
    let deadline = tokio::time::Instant::now() + Duration::from_millis(max_wall_ms);
    let stop_delay = Duration::from_millis(policy.window.stop_delay_ms.unwrap_or(0));

    let main_frame_id = host
        .call(Some(page.session_id()), "Page.getFrameTree", json!({}))
        .await
        .ok()
        .and_then(|value| {
            value
                .pointer("/frameTree/frame/id")
                .and_then(Value::as_str)
                .map(str::to_string)
        });

    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let state_name = format!("__npState_{nonce}");
    let binding_name = format!("__npBind_{nonce}");
    let world_name = format!("netpulse-probe-{nonce}");
    let source = probe::render(&state_name, &binding_name);

    let setup = async {
        host.add_binding(&binding_name).await?;
        page.add_init_script_in_world(&world_name, &source).await
    };
    if let Err(failure) = setup.await {
        samples.fill_pending(
            SampleStatus::CollectionFailed,
            ReasonCode::ProtocolError,
            Some(format!("注册网页探针失败: {failure}")),
        );
        let window = clock.window(clock.started_at(), &clock.now_string());
        return outcome(
            samples,
            window,
            events,
            Some(error("protocol_error", failure.to_string())),
        );
    }
    let _ = page.call("Page.bringToFront", json!({})).await;

    let mut receiver = host.subscribe_events();
    let mut state = CollectorState::new(
        page.browser_context_id().to_string(),
        page.session_id().to_string(),
        main_frame_id,
        world_name,
        binding_name,
    );
    let window_start = clock.now_string();
    events.push(event(
        TimelineEventKind::NavigateStart,
        &event_source,
        clock,
        Some(target.to_string()),
        &policy.metric_ids,
    ));

    let navigate = page.navigate(target);
    tokio::pin!(navigate);
    let mut canceled = false;
    let mut timed_out = false;
    let mut timeout_at = None;
    tokio::select! {
        biased;
        _ = cancel.cancelled() => canceled = true,
        _ = tokio::time::sleep_until(deadline) => {
            timed_out = true;
            timeout_at = Some(clock.now_string());
        }
        result = &mut navigate => {
            if let Err(failure) = result {
                samples.fill_pending(
                    SampleStatus::CollectionFailed,
                    ReasonCode::NetworkFailure,
                    Some(format!("页面导航失败: {failure}")),
                );
                let window = clock.window(&window_start, &clock.now_string());
                return outcome(samples, window, events, Some(error("unknown", failure.to_string())));
            }
        }
    }

    if canceled {
        events.push(event(
            TimelineEventKind::Canceled,
            &event_source,
            clock,
            Some("网页采集在导航期间被取消".into()),
            &policy.metric_ids,
        ));
        let window = clock.window(&window_start, &clock.now_string());
        return cancelled_outcome(samples, window, events, "网页采集被取消".into());
    }
    if timed_out {
        events.push(event(
            TimelineEventKind::CollectTimeout,
            &event_source,
            clock,
            Some("网页导航命令未在窗口内返回".into()),
            &policy.metric_ids,
        ));
        samples.fill_pending(
            SampleStatus::NotCollected,
            ReasonCode::WindowClosed,
            Some("导航命令在窗口截止前未确认".into()),
        );
        let window = clock.window(
            &window_start,
            &timeout_at.unwrap_or_else(|| clock.now_string()),
        );
        return outcome(
            samples,
            window,
            events,
            Some(error("timeout", "网页导航命令超时")),
        );
    }

    let full = !stop_delay.is_zero();
    let mut barrier_failed = false;
    loop {
        if cancel.is_cancelled() {
            canceled = true;
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            timed_out = true;
            timeout_at = Some(clock.now_string());
            break;
        }
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                canceled = true;
                break;
            }
            _ = tokio::time::sleep_until(deadline) => {
                timed_out = true;
                timeout_at = Some(clock.now_string());
                break;
            }
            received = receiver.recv() => {
                match received {
                    Ok(event) => {
                        if !state.accepts(&event) {
                            continue;
                        }
                        state.process(&event, clock);
                        if state.candidate() {
                            let require_paint = policy.metric_ids.iter().any(|metric_id| {
                                metric_id == "website.fcp_ms" || metric_id == "website.lcp_ms"
                            });
                            let ready = match render_barrier(host, page, &state_name, state.world_context(), require_paint, &cancel, deadline).await {
                                BarrierResult::Canceled => { canceled = true; break; }
                                BarrierResult::TimedOut => { timed_out = true; timeout_at = Some(clock.now_string()); break; }
                                BarrierResult::Failed(message) => { barrier_failed = true; debug!("网页渲染屏障失败: {message}"); false }
                                BarrierResult::NotReady => false,
                                BarrierResult::Completed => true,
                            };
                            if barrier_failed {
                                break;
                            }
                            if !ready {
                                continue;
                            }
                            drain_events(&mut receiver, &mut state, clock);
                            if state.candidate() {
                                break;
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        debug!("网页采集事件通道丢弃 {skipped} 条事件");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        state.disconnected = true;
                        break;
                    }
                }
            }
        }
    }

    if canceled {
        events.push(event(
            TimelineEventKind::Canceled,
            &event_source,
            clock,
            Some("网页采集被取消".into()),
            &policy.metric_ids,
        ));
        let window = clock.window(&window_start, &clock.now_string());
        return cancelled_outcome(samples, window, events, "网页采集被取消".into());
    }
    if barrier_failed {
        samples.fill_pending(
            SampleStatus::CollectionFailed,
            ReasonCode::ProtocolError,
            Some("页面渲染屏障失败".into()),
        );
        let window = clock.window(&window_start, &clock.now_string());
        return outcome(
            samples,
            window,
            events,
            Some(error("protocol_error", "页面渲染屏障失败")),
        );
    }
    if state.disconnected {
        samples.fill_pending(
            SampleStatus::CollectionFailed,
            ReasonCode::ProcessExit,
            Some("浏览器事件通道关闭".into()),
        );
        let window = clock.window(&window_start, &clock.now_string());
        return outcome(
            samples,
            window,
            events,
            Some(error("process_exit", "浏览器事件通道关闭")),
        );
    }

    if full && !timed_out {
        state.last_activity = Instant::now();
        loop {
            if cancel.is_cancelled() {
                canceled = true;
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                timed_out = true;
                timeout_at = Some(clock.now_string());
                break;
            }
            let now = Instant::now();
            if state.inflight.is_empty() {
                let quiet_end = state.last_activity + stop_delay;
                if now >= quiet_end {
                    let generation = state.activity_generation;
                    let ready = match render_barrier(
                        host,
                        page,
                        &state_name,
                        state.world_context(),
                        false,
                        &cancel,
                        deadline,
                    )
                    .await
                    {
                        BarrierResult::Canceled => {
                            canceled = true;
                            break;
                        }
                        BarrierResult::TimedOut => {
                            timed_out = true;
                            timeout_at = Some(clock.now_string());
                            break;
                        }
                        BarrierResult::Failed(message) => {
                            barrier_failed = true;
                            debug!("网页观察窗口屏障失败: {message}");
                            false
                        }
                        BarrierResult::NotReady => false,
                        BarrierResult::Completed => true,
                    };
                    if barrier_failed {
                        break;
                    }
                    drain_events(&mut receiver, &mut state, clock);
                    if !ready {
                        state.last_activity = Instant::now();
                        continue;
                    }
                    if !state.inflight.is_empty() || state.activity_generation != generation {
                        continue;
                    }
                    if Instant::now() < state.last_activity + stop_delay {
                        continue;
                    }
                    break;
                }
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => { canceled = true; break; }
                    _ = tokio::time::sleep_until(tokio::time::Instant::from_std(quiet_end).min(deadline)) => {}
                    received = receiver.recv() => {
                        match received {
                            Ok(event) => {
                                if state.accepts(&event) {
                                    state.process(&event, clock);
                                }
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                                debug!("网页采集事件通道丢弃 {skipped} 条事件");
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                                state.disconnected = true;
                                break;
                            }
                        }
                    }
                }
            } else {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => { canceled = true; break; }
                    _ = tokio::time::sleep_until(deadline) => {
                        timed_out = true;
                        timeout_at = Some(clock.now_string());
                        break;
                    }
                    received = receiver.recv() => {
                        match received {
                            Ok(event) => {
                                if state.accepts(&event) {
                                    state.process(&event, clock);
                                }
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                                debug!("网页采集事件通道丢弃 {skipped} 条事件");
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                                state.disconnected = true;
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    if canceled {
        events.push(event(
            TimelineEventKind::Canceled,
            &event_source,
            clock,
            Some("网页采集被取消".into()),
            &policy.metric_ids,
        ));
        let window = clock.window(&window_start, &clock.now_string());
        return cancelled_outcome(samples, window, events, "网页采集被取消".into());
    }
    if barrier_failed {
        samples.fill_pending(
            SampleStatus::CollectionFailed,
            ReasonCode::ProtocolError,
            Some("页面观察窗口屏障失败".into()),
        );
        let window = clock.window(&window_start, &clock.now_string());
        return outcome(
            samples,
            window,
            events,
            Some(error("protocol_error", "页面观察窗口屏障失败")),
        );
    }
    if state.disconnected {
        samples.fill_pending(
            SampleStatus::CollectionFailed,
            ReasonCode::ProcessExit,
            Some("浏览器事件通道关闭".into()),
        );
        let window = clock.window(&window_start, &clock.now_string());
        return outcome(
            samples,
            window,
            events,
            Some(error("process_exit", "浏览器事件通道关闭")),
        );
    }

    let snapshot = if timed_out {
        take_snapshot(
            host,
            page,
            &state_name,
            state.world_context(),
            Duration::from_millis(300),
        )
        .await
    } else {
        take_snapshot(
            host,
            page,
            &state_name,
            state.world_context(),
            Duration::from_millis(1500),
        )
        .await
    };
    let ended_at = if timed_out {
        timeout_at.unwrap_or_else(|| clock.now_string())
    } else {
        clock.now_string()
    };
    let window = clock.window(&window_start, &ended_at);

    let main_document = state.main_document().cloned();
    let connection_reused = main_document
        .as_ref()
        .and_then(|record| record.connection_reused)
        .unwrap_or(false);
    if let Some(record) = main_document.as_ref() {
        observe_phase(
            &mut samples,
            "website.dns_ms",
            record.timing.as_ref(),
            Phase::Dns,
            connection_reused,
        );
        observe_phase(
            &mut samples,
            "website.tcp_ms",
            record.timing.as_ref(),
            Phase::Tcp,
            connection_reused,
        );
        let tls_expected = target.starts_with("https://");
        if tls_expected {
            observe_phase(
                &mut samples,
                "website.tls_ms",
                record.timing.as_ref(),
                Phase::Tls,
                connection_reused,
            );
        } else {
            samples.unavailable(
                "website.tls_ms",
                SampleStatus::Nullable,
                ReasonCode::ConnectReused,
                Some("目标为 HTTP，未发生 TLS 握手".into()),
            );
        }
    } else {
        for metric_id in ["website.dns_ms", "website.tcp_ms", "website.tls_ms"] {
            samples.unavailable(
                metric_id,
                SampleStatus::Nullable,
                ReasonCode::ResourceTimingUnavailable,
                Some("未捕获到主文档网络请求".into()),
            );
        }
    }

    if let Some(snapshot) = snapshot.as_ref() {
        apply_snapshot_metrics(&mut samples, snapshot, timed_out);
    }

    if let Some(record) = main_document.as_ref() {
        if let Some(status) = record.status {
            samples.observe("website.response_status", f64::from(status));
        } else if !timed_out {
            samples.unavailable(
                "website.response_status",
                SampleStatus::CollectionFailed,
                ReasonCode::NetworkFailure,
                Some("主文档没有收到 HTTP 响应状态".into()),
            );
        }
    } else if !timed_out {
        samples.unavailable(
            "website.response_status",
            SampleStatus::CollectionFailed,
            ReasonCode::NetworkFailure,
            Some("未捕获到主文档请求".into()),
        );
    }

    let navigation = snapshot.as_ref().map(|snapshot| &snapshot["navigation"]);
    let navigation_present = navigation.is_some_and(Value::is_object);
    let ttfb = navigation
        .filter(|navigation| navigation.is_object())
        .and_then(|navigation| {
            let request_start = number(&navigation["requestStart"])?;
            let response_start = number(&navigation["responseStart"])?;
            (response_start > 0.0).then(|| (response_start - request_start).max(0.0))
        })
        .or_else(|| {
            main_document.as_ref().and_then(|record| {
                let timing = record.timing.as_ref()?;
                (timing.receive_headers_end >= 0.0 && timing.send_start >= 0.0)
                    .then(|| (timing.receive_headers_end - timing.send_start).max(0.0))
            })
        });
    if let Some(value) = ttfb {
        samples.observe("website.ttfb_ms", value);
    } else if !timed_out {
        samples.unavailable(
            "website.ttfb_ms",
            SampleStatus::Nullable,
            ReasonCode::ResourceTimingUnavailable,
            Some("缺少可用的首字节时间".into()),
        );
    }

    if main_document
        .as_ref()
        .and_then(RequestRecord::bytes)
        .is_some_and(|_| !navigation_present)
    {
        if let Some(record) = main_document.as_ref() {
            if let Some(bytes) = record.bytes() {
                samples.observe("website.transfer_bytes", bytes as f64);
            }
        }
    }

    if snapshot.is_none() && !timed_out {
        samples.fill_pending(
            SampleStatus::CollectionFailed,
            ReasonCode::ProtocolError,
            Some("未取得网页探针快照".into()),
        );
    }

    let resources = state.resource_records();
    let resource_count = resources.len() as f64;
    let failed_count = resources
        .iter()
        .filter(|record| record.failed_resource())
        .count() as f64;
    if snapshot.is_some() || !state.request_order.is_empty() {
        samples.observe("website.resource_count", resource_count);
        samples.observe("website.failed_resource_count", failed_count);
    } else if !timed_out {
        samples.unavailable(
            "website.resource_count",
            SampleStatus::CollectionFailed,
            ReasonCode::NetworkFailure,
            Some("未捕获到网页资源请求".into()),
        );
        samples.unavailable(
            "website.failed_resource_count",
            SampleStatus::CollectionFailed,
            ReasonCode::NetworkFailure,
            Some("未捕获到网页资源请求".into()),
        );
    }

    let mut result = if timed_out {
        events.push(event(
            TimelineEventKind::CollectTimeout,
            &event_source,
            clock,
            Some(format!("网页采集在 {max_wall_ms}ms 窗口内未确认全部指标")),
            &policy.metric_ids,
        ));
        samples.fill_pending(
            SampleStatus::NotCollected,
            ReasonCode::WindowClosed,
            Some("观测窗口在指标确认前截止".into()),
        );
        outcome(
            samples,
            window.clone(),
            events,
            Some(error("timeout", "网页采集超过最大窗口")),
        )
    } else {
        outcome(samples, window.clone(), events, None)
    };
    if let Some(snapshot) = snapshot.as_ref() {
        if snapshot.get("visibility").and_then(Value::as_str) == Some("hidden") {
            result.validity = crate::measurement::model::Validity::Invalid;
            result.invalid_reasons.push(InvalidReason::DocumentHidden);
        }
    }
    if let Some(artifact) = build_request_artifact(&state, &window, clock) {
        result.artifacts.push(artifact);
    }
    result
}
