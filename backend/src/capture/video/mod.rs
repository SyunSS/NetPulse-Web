mod analyze;
mod container;
mod hints;
mod network;
mod probe;
mod report;
mod samples;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::capture::browser::{BrowserError, BrowserHost, BrowserOptions, CdpEvent, Page};
use crate::capture::outcome::CaptureOutcome;
use crate::measurement::model::{
    Artifact, ArtifactKind, ArtifactVisibility, InvalidReason, ModeKey, ModePolicy, Playback,
    PlaybackState, ReasonCode, RequestSummary, SampleStatus, Source, SourceKind,
    TimelineEvent, TimelineEventKind,
};

use analyze::{ElementAnalysis, ScenarioAnalysis};
pub use hints::VideoCaptureHints;
use network::{NetworkLedger, RequestClass, RequestRecord};
use report::{DocumentState, PlayResult, ProbeReport, ProbeStatus, StatusElement};
use samples::{attempt_error, outcome, source, timeline_event, CaptureClock, VideoSampleSet};

const DOCUMENT_STATE_EXPRESSION: &str =
    "({ href: location.href, readyState: document.readyState, hasProbe: Boolean(window.__videoProbe) })";
const STATUS_EXPRESSION: &str =
    "window.__videoProbe && window.__videoProbe.status ? window.__videoProbe.status() : null";
const REPORT_EXPRESSION: &str =
    "window.__videoProbe && window.__videoProbe.report ? window.__videoProbe.report() : null";

#[derive(Debug, Clone)]
pub struct VideoCaptureConfig {
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub document_timeout: Duration,
    pub media_wait: Duration,
    pub first_frame_timeout: Duration,
    pub quick_ceiling: Duration,
    pub poll_interval: Duration,
    pub event_capacity: usize,
    pub muted_autoplay_fallback: bool,
    pub autoplay_policy: Option<String>,
    pub extra_args: Vec<String>,
}

impl VideoCaptureConfig {
    pub fn new() -> Self {
        Self {
            viewport_width: 1280,
            viewport_height: 720,
            document_timeout: Duration::from_secs(15),
            media_wait: Duration::from_secs(3),
            first_frame_timeout: Duration::from_secs(20),
            quick_ceiling: Duration::from_secs(30),
            poll_interval: Duration::from_millis(150),
            event_capacity: 65536,
            muted_autoplay_fallback: true,
            autoplay_policy: None,
            extra_args: vec![
                "--disable-background-timer-throttling".to_string(),
                "--disable-backgrounding-occluded-windows".to_string(),
                "--disable-renderer-backgrounding".to_string(),
            ],
        }
    }
}

impl Default for VideoCaptureConfig {
    fn default() -> Self {
        Self::new()
    }
}

pub struct VideoCapture {
    host: BrowserHost,
    config: VideoCaptureConfig,
}

#[derive(Debug, Clone)]
struct ContextEntry {
    session_id: String,
    context_id: i64,
    frame_id: Option<String>,
    target_id: Option<String>,
}

#[derive(Default)]
struct CollectorState {
    ledger: NetworkLedger,
    allowed_sessions: HashSet<String>,
    contexts: BTreeMap<String, BTreeMap<i64, ContextEntry>>,
}

struct Observation {
    reports: Vec<analyze::ReportEnvelope>,
    records: Vec<RequestRecord>,
    timed_out: bool,
    window_closed: bool,
    canceled: bool,
    gate: Option<GateStop>,
    trigger_epoch_ms: Option<f64>,
    stop_epoch_ms: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GateStop {
    Login,
    Verify,
    MainNotFound,
    Canvas,
}

impl VideoCapture {
    pub async fn launch(
        mut options: BrowserOptions,
        config: VideoCaptureConfig,
    ) -> Result<Self, BrowserError> {
        options.event_capacity = options.event_capacity.max(config.event_capacity);
        for argument in &config.extra_args {
            if !options.extra_args.contains(argument) {
                options.extra_args.push(argument.clone());
            }
        }
        if let Some(policy) = &config.autoplay_policy {
            options
                .extra_args
                .push(format!("--autoplay-policy={policy}"));
        }
        let host = BrowserHost::launch(options).await?;
        Self::from_host(host, config).await
    }

    pub async fn from_host(
        host: BrowserHost,
        config: VideoCaptureConfig,
    ) -> Result<Self, BrowserError> {
        if let Err(error) = host.add_init_script(probe::SOURCE).await {
            let _ = host.shutdown().await;
            return Err(error);
        }
        Ok(Self { host, config })
    }

    pub fn host(&self) -> &BrowserHost {
        &self.host
    }

    pub fn config(&self) -> &VideoCaptureConfig {
        &self.config
    }

    pub async fn shutdown(self) -> Result<(), BrowserError> {
        self.host.shutdown().await
    }

    pub async fn capture(
        &self,
        target: &str,
        policy: &ModePolicy,
        cancel: CancellationToken,
    ) -> CaptureOutcome {
        self.capture_with_hints(target, policy, &VideoCaptureHints::default(), cancel)
            .await
    }

    pub async fn capture_with_hints(
        &self,
        target: &str,
        policy: &ModePolicy,
        hints: &VideoCaptureHints,
        cancel: CancellationToken,
    ) -> CaptureOutcome {
        self.capture_session(target, policy, hints, cancel, false)
            .await
    }

    pub async fn capture_with_hints_in_profile(
        &self,
        target: &str,
        policy: &ModePolicy,
        hints: &VideoCaptureHints,
        cancel: CancellationToken,
    ) -> CaptureOutcome {
        self.capture_session(target, policy, hints, cancel, true)
            .await
    }

    async fn capture_session(
        &self,
        target: &str,
        policy: &ModePolicy,
        hints: &VideoCaptureHints,
        cancel: CancellationToken,
        persistent: bool,
    ) -> CaptureOutcome {
        let clock = CaptureClock::start();
        let start_epoch_ms = now_epoch_ms();
        let mut samples = VideoSampleSet::new(policy);
        let event_source = source(SourceKind::Browser);
        let mut events = vec![timeline_event(
            0.0,
            TimelineEventKind::NavigateStart,
            &event_source,
            Some(target.to_string()),
            policy.metric_ids.clone(),
        )];

        if Url::parse(target)
            .map(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
            .unwrap_or(false)
            == false
        {
            let message = "视频目标仅支持带主机名的 HTTP 或 HTTPS URL".to_string();
            samples.fill_pending(SampleStatus::Blocked, ReasonCode::PolicyBlocked, message.clone());
            events.push(timeline_event(
                clock.elapsed_ms(),
                TimelineEventKind::AccessBlock,
                &event_source,
                Some(message.clone()),
                policy.metric_ids.clone(),
            ));
            return outcome(
                samples,
                &clock,
                events,
                Vec::new(),
                Some(not_started_playback()),
                Vec::new(),
                Some(attempt_error("invalid_target", message)),
            );
        }
        if cancel.is_cancelled() {
            samples.fill_pending(
                SampleStatus::NotCollected,
                ReasonCode::CanceledPartial,
                "采集在启动前收到取消",
            );
            events.push(timeline_event(
                clock.elapsed_ms(),
                TimelineEventKind::Canceled,
                &event_source,
                Some("采集在启动前收到取消".to_string()),
                policy.metric_ids.clone(),
            ));
            return outcome(
                samples,
                &clock,
                events,
                Vec::new(),
                Some(not_started_playback()),
                vec![InvalidReason::CanceledPartial],
                Some(attempt_error("canceled_by_user", "采集在启动前收到取消")),
            );
        }

        let context = if persistent {
            self.host.default_context()
        } else {
            match self.host.create_context().await {
                Ok(context) => context,
                Err(error) => {
                    let message = format!("创建浏览器上下文失败: {error}");
                    samples.fill_pending(SampleStatus::CollectionFailed, ReasonCode::ProtocolError, message.clone());
                    return outcome(
                        samples,
                        &clock,
                        events,
                        Vec::new(),
                        Some(not_started_playback()),
                        Vec::new(),
                        Some(attempt_error("browser_context", message)),
                    );
                }
            }
        };
        let page = match context.create_page().await {
            Ok(page) => page,
            Err(error) => {
                let _ = context.dispose().await;
                let message = format!("创建页面失败: {error}");
                samples.fill_pending(SampleStatus::CollectionFailed, ReasonCode::ProtocolError, message.clone());
                return outcome(
                    samples,
                    &clock,
                    events,
                    Vec::new(),
                    Some(not_started_playback()),
                    Vec::new(),
                    Some(attempt_error("browser_page", message)),
                );
            }
        };

        let collector_state = Arc::new(Mutex::new(CollectorState::default()));
        collector_state
            .lock()
            .unwrap()
            .allowed_sessions
            .insert(page.session_id().to_string());
        let stop = CancellationToken::new();
        let receiver = self.host.subscribe_events();
        let collector = spawn_collector(receiver, collector_state.clone(), stop.clone());

        let _ = page
            .call(
                "Emulation.setDeviceMetricsOverride",
                json!({
                    "width": self.config.viewport_width,
                    "height": self.config.viewport_height,
                    "deviceScaleFactor": 1,
                    "mobile": false,
                }),
            )
            .await;

        if let Err(error) = page.navigate(target).await {
            stop.cancel();
            let _ = collector.await;
            let _ = page.close().await;
            let _ = context.dispose().await;
            let message = format!("页面导航失败: {error}");
            samples.fill_pending(SampleStatus::CollectionFailed, ReasonCode::NetworkFailure, message.clone());
            events.push(timeline_event(
                clock.elapsed_ms(),
                TimelineEventKind::AccessBlock,
                &event_source,
                Some(message.clone()),
                policy.metric_ids.clone(),
            ));
            return outcome(
                samples,
                &clock,
                events,
                Vec::new(),
                Some(not_started_playback()),
                Vec::new(),
                Some(attempt_error("navigation_failed", message)),
            );
        }

        let observation = self
            .observe(&page, &collector_state, policy, hints, &cancel)
            .await;
        stop.cancel();
        let _ = collector.await;
        let request_evidence = collect_request_evidence(
            &self.host,
            &observation.records,
            &observation.reports,
        )
        .await;
        let _ = page.close().await;
        let _ = context.dispose().await;

        let analysis = analyze::analyze(
            &observation.reports,
            observation.records.clone(),
            observation.stop_epoch_ms,
            &request_evidence,
        );
        let chosen = analysis.chosen();

        if observation.canceled {
            samples.fill_pending(
                SampleStatus::NotCollected,
                ReasonCode::CanceledPartial,
                "采集在窗口内收到取消",
            );
            let mut invalid = chosen
                .map(|element| element.invalid_reasons.clone())
                .unwrap_or_default();
            if !invalid.contains(&InvalidReason::CanceledPartial) {
                invalid.push(InvalidReason::CanceledPartial);
            }
            let events = build_events(
                &analysis,
                chosen,
                &observation,
                &clock,
                &event_source,
                start_epoch_ms,
                policy,
            );
            let artifacts = vec![request_artifact(&analysis, &clock, policy)];
            return outcome(
                samples,
                &clock,
                events,
                artifacts,
                Some(playback_of(chosen)),
                invalid,
                Some(attempt_error("canceled_by_user", "采集在窗口内收到取消")),
            );
        }

        if let Some(gate) = observation.gate {
            let (sample_status, reason_code, message, error_code, playback) = match gate {
                GateStop::Login => (
                    SampleStatus::Blocked,
                    ReasonCode::AuthRequired,
                    "页面出现登录提示，未进入播放",
                    Some("auth_required"),
                    blocked_playback(),
                ),
                GateStop::Verify => (
                    SampleStatus::Blocked,
                    ReasonCode::AntiBotBlocked,
                    "页面出现验证提示，未进入播放",
                    Some("verification_required"),
                    blocked_playback(),
                ),
                GateStop::MainNotFound => (
                    SampleStatus::NotCollected,
                    ReasonCode::NotReached,
                    "平台正片定位在等待窗口内未出现",
                    Some("main_not_found"),
                    not_started_playback(),
                ),
                GateStop::Canvas => (
                    SampleStatus::Unsupported,
                    ReasonCode::NotExposed,
                    "平台以 Canvas 渲染，无媒体元素证据",
                    None,
                    not_started_playback(),
                ),
            };
            samples.fill_pending(sample_status, reason_code, message);
            let mut events = build_events(
                &analysis,
                chosen,
                &observation,
                &clock,
                &event_source,
                start_epoch_ms,
                policy,
            );
            events.push(timeline_event(
                clock.elapsed_ms(),
                TimelineEventKind::AccessBlock,
                &event_source,
                Some(message.to_string()),
                policy.metric_ids.clone(),
            ));
            events.sort_by(|left, right| left.at_ms.total_cmp(&right.at_ms));
            let error = error_code.map(|code| attempt_error(code, message));
            return outcome(
                samples,
                &clock,
                events,
                vec![request_artifact(&analysis, &clock, policy)],
                Some(playback),
                Vec::new(),
                error,
            );
        }

        apply_samples(&mut samples, chosen, policy);
        if observation.window_closed {
            samples.fill_pending(
                SampleStatus::NotCollected,
                ReasonCode::WindowClosed,
                "采集窗口结束，字段未到达观测条件",
            );
        }
        let playback = playback_of(chosen);
        let invalid = chosen
            .map(|element| element.invalid_reasons.clone())
            .unwrap_or_default();
        let error = match chosen {
            Some(element) if element.state == PlaybackState::Failed => Some(attempt_error(
                "media_error",
                element
                    .media_error_message
                    .clone()
                    .unwrap_or_else(|| "媒体元素错误".to_string()),
            )),
            Some(element) if element.state == PlaybackState::Blocked => Some(attempt_error(
                "autoplay_blocked",
                "play() 被 NotAllowedError 拒绝，未观测到起播",
            )),
            _ => None,
        };
        let events = build_events(
            &analysis,
            chosen,
            &observation,
            &clock,
            &event_source,
            start_epoch_ms,
            policy,
        );
        let artifacts = vec![request_artifact(&analysis, &clock, policy)];
        outcome(
            samples,
            &clock,
            events,
            artifacts,
            Some(playback),
            invalid,
            error,
        )
    }

    async fn observe(
        &self,
        page: &Page,
        state: &Arc<Mutex<CollectorState>>,
        policy: &ModePolicy,
        hints: &VideoCaptureHints,
        cancel: &CancellationToken,
    ) -> Observation {
        let poll = self.config.poll_interval;
        let prefer_main = hints.has_main_selector();
        let mut canceled = false;
        let mut gate = None;
        let mut configured: HashSet<(String, i64)> = HashSet::new();

        let document_deadline = tokio::time::Instant::now() + self.config.document_timeout;
        loop {
            if cancel.is_cancelled() {
                canceled = true;
                break;
            }
            if let Ok(value) = page.evaluate(DOCUMENT_STATE_EXPRESSION).await {
                if let Ok(document) = serde_json::from_value::<DocumentState>(value) {
                    if document.has_probe && document.ready_state != "loading" {
                        break;
                    }
                }
            }
            if tokio::time::Instant::now() >= document_deadline {
                break;
            }
            tokio::time::sleep(poll).await;
        }
        configure_hints(&self.host, state, hints, &mut configured).await;

        if !canceled {
            let media_deadline = tokio::time::Instant::now() + self.config.media_wait;
            loop {
                if cancel.is_cancelled() {
                    canceled = true;
                    break;
                }
                configure_hints(&self.host, state, hints, &mut configured).await;
                let snapshot = poll_status(&self.host, state).await;
                if snapshot.element_count() > 0 {
                    break;
                }
                if tokio::time::Instant::now() >= media_deadline {
                    break;
                }
                tokio::time::sleep(poll).await;
            }
        }
        if !canceled && gate.is_none() && hints.canvas_player {
            let snapshot = poll_status(&self.host, state).await;
            if snapshot.element_count() == 0 {
                gate = Some(GateStop::Canvas);
            }
        }

        let gate_start = tokio::time::Instant::now();
        let mut trigger_epoch_ms = None;
        let mut muted_attempted = false;
        if !canceled && gate.is_none() && !hints.detect_only {
            configure_hints(&self.host, state, hints, &mut configured).await;
            trigger_epoch_ms = Some(now_epoch_ms());
            let _ = trigger_play(&self.host, state, false, false).await;
        }

        let quick = policy.mode == ModeKey::VideoQuick;
        let stop_delay_ms = policy.window.stop_delay_ms.unwrap_or(0) as f64;
        let effective_play_ms = policy.window.effective_play_ms.unwrap_or(0) as f64;
        let max_wall_ms = policy
            .window
            .max_wall_ms
            .map(|value| value as f64)
            .unwrap_or(self.config.quick_ceiling.as_secs_f64() * 1000.0);
        let first_frame_timeout_ms = self.config.first_frame_timeout.as_secs_f64() * 1000.0;
        let pre_roll_timeout_ms = hints
            .pre_roll_timeout_ms
            .map(|value| value as f64)
            .unwrap_or(first_frame_timeout_ms * 2.0);
        let mut first_frame_epoch_ms = None;
        let mut timed_out = false;
        let mut window_closed = false;
        let mut ended_seen = false;
        let mut last_trigger = tokio::time::Instant::now();
        let loop_start = tokio::time::Instant::now();

        while !canceled {
            if gate.is_some() {
                break;
            }
            if cancel.is_cancelled() {
                canceled = true;
                break;
            }
            configure_hints(&self.host, state, hints, &mut configured).await;
            let snapshot = poll_status(&self.host, state).await;
            let now = now_epoch_ms();
            let wall_ms = loop_start.elapsed().as_secs_f64() * 1000.0;
            if snapshot.gate_login() {
                gate = Some(GateStop::Login);
                break;
            }
            if snapshot.gate_verify() {
                gate = Some(GateStop::Verify);
                break;
            }
            if prefer_main
                && !snapshot.main_ready()
                && gate_start.elapsed().as_secs_f64() * 1000.0 >= pre_roll_timeout_ms
            {
                gate = Some(GateStop::MainNotFound);
                break;
            }
            if snapshot.main_ended(prefer_main) {
                ended_seen = true;
                break;
            }
            if prefer_main && !snapshot.main_ready() {
                if !hints.detect_only
                    && !snapshot.main_playing(prefer_main)
                    && last_trigger.elapsed() >= Duration::from_secs(2)
                {
                    let _ = trigger_play(&self.host, state, false, false).await;
                    last_trigger = tokio::time::Instant::now();
                }
                tokio::time::sleep(poll).await;
                continue;
            }
            if !hints.detect_only
                && !muted_attempted
                && self.config.muted_autoplay_fallback
                && snapshot.autoplay_rejected()
                && !snapshot.main_playing(prefer_main)
            {
                let _ = trigger_play(&self.host, state, true, true).await;
                muted_attempted = true;
                last_trigger = tokio::time::Instant::now();
            }
            if first_frame_epoch_ms.is_none() && snapshot.first_frame_presented(prefer_main) {
                first_frame_epoch_ms = Some(now);
            }
            if quick {
                if let Some(frame_at) = first_frame_epoch_ms {
                    if now - frame_at >= stop_delay_ms {
                        break;
                    }
                } else if wall_ms >= first_frame_timeout_ms {
                    timed_out = true;
                    window_closed = true;
                    break;
                }
            } else {
                if effective_play_ms > 0.0
                    && snapshot.max_active_play_ms(prefer_main) >= effective_play_ms
                {
                    break;
                }
                if wall_ms >= max_wall_ms {
                    timed_out = true;
                    window_closed = true;
                    break;
                }
                if first_frame_epoch_ms.is_none() && wall_ms >= first_frame_timeout_ms {
                    timed_out = true;
                    window_closed = true;
                    break;
                }
            }
            if !hints.detect_only
                && !snapshot.main_playing(prefer_main)
                && !snapshot.autoplay_rejected()
                && last_trigger.elapsed() >= Duration::from_secs(2)
            {
                let _ = trigger_play(&self.host, state, false, false).await;
                last_trigger = tokio::time::Instant::now();
            }
            tokio::time::sleep(poll).await;
        }
        if ended_seen && !canceled {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;

        let reports = collect_reports(&self.host, state).await;
        let stop_epoch_ms = now_epoch_ms();
        let records = state.lock().unwrap().ledger.records();
        Observation {
            reports,
            records,
            timed_out,
            window_closed,
            canceled,
            gate,
            trigger_epoch_ms,
            stop_epoch_ms,
        }
    }
}

fn not_started_playback() -> Playback {
    Playback {
        state: PlaybackState::NotStarted,
        play_success: false,
        ended: false,
        canceled: false,
        startup_evidence: None,
    }
}

fn blocked_playback() -> Playback {
    Playback {
        state: PlaybackState::Blocked,
        play_success: false,
        ended: false,
        canceled: false,
        startup_evidence: None,
    }
}

fn playback_of(chosen: Option<&ElementAnalysis>) -> Playback {
    match chosen {
        Some(element) => Playback {
            state: element.state,
            play_success: element.state == PlaybackState::Played,
            ended: element.ended,
            canceled: element.canceled,
            startup_evidence: if element.state == PlaybackState::Played {
                element.startup_evidence
            } else {
                None
            },
        },
        None => not_started_playback(),
    }
}

fn now_epoch_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

fn spawn_collector(
    mut receiver: broadcast::Receiver<CdpEvent>,
    state: Arc<Mutex<CollectorState>>,
    stop: CancellationToken,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = stop.cancelled() => {
                    while let Ok(event) = receiver.try_recv() {
                        handle_collector_event(&state, event);
                    }
                    break;
                }
                event = receiver.recv() => match event {
                    Ok(event) => handle_collector_event(&state, event),
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    })
}

fn handle_collector_event(state: &Arc<Mutex<CollectorState>>, event: CdpEvent) {
    let mut guard = state.lock().unwrap();
    match event.method.as_str() {
        "Target.attachedToTarget" => {
            let parent_allowed = event
                .session_id
                .as_deref()
                .map(|session| guard.allowed_sessions.contains(session))
                .unwrap_or(false);
            if parent_allowed {
                if let Some(child) = event.params.get("sessionId").and_then(Value::as_str) {
                    guard.allowed_sessions.insert(child.to_string());
                }
            }
            return;
        }
        "Target.detachedFromTarget" => {
            if let Some(child) = event.params.get("sessionId").and_then(Value::as_str) {
                guard.allowed_sessions.remove(child);
                guard.contexts.remove(child);
            }
            return;
        }
        _ => {}
    }
    let Some(session_id) = event.session_id.clone() else {
        return;
    };
    if !guard.allowed_sessions.contains(&session_id) {
        return;
    }
    if event.method.starts_with("Network.") {
        guard.ledger.handle(&event);
        return;
    }
    match event.method.as_str() {
        "Runtime.executionContextCreated" => {
            let Some(context) = event.params.get("context") else {
                return;
            };
            let Some(context_id) = context.get("id").and_then(Value::as_i64) else {
                return;
            };
            let aux = context.get("auxData");
            let is_default = aux
                .and_then(|value| value.get("isDefault"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let context_type = aux
                .and_then(|value| value.get("type"))
                .and_then(Value::as_str)
                .unwrap_or("default");
            if !is_default || context_type != "default" {
                return;
            }
            let frame_id = aux
                .and_then(|value| value.get("frameId"))
                .and_then(Value::as_str)
                .map(str::to_string);
            guard
                .contexts
                .entry(session_id.clone())
                .or_default()
                .insert(
                    context_id,
                    ContextEntry {
                        session_id,
                        context_id,
                        frame_id,
                        target_id: event.target_id.clone(),
                    },
                );
        }
        "Runtime.executionContextDestroyed" => {
            let Some(context_id) = event.params.get("executionContextId").and_then(Value::as_i64)
            else {
                return;
            };
            if let Some(contexts) = guard.contexts.get_mut(&session_id) {
                contexts.remove(&context_id);
            }
        }
        "Runtime.executionContextsCleared" => {
            guard.contexts.remove(&session_id);
        }
        _ => {}
    }
}

fn context_entries(state: &Arc<Mutex<CollectorState>>) -> Vec<ContextEntry> {
    let guard = state.lock().unwrap();
    guard
        .contexts
        .values()
        .flat_map(|contexts| contexts.values().cloned())
        .collect()
}

async fn evaluate_in_context(
    host: &BrowserHost,
    entry: &ContextEntry,
    expression: &str,
) -> Result<Value, BrowserError> {
    let response = host
        .call(
            Some(&entry.session_id),
            "Runtime.evaluate",
            json!({
                "expression": expression,
                "contextId": entry.context_id,
                "returnByValue": true,
                "awaitPromise": false,
            }),
        )
        .await?;
    if let Some(exception) = response.get("exceptionDetails") {
        let message = exception
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("evaluation failed");
        return Err(BrowserError::Evaluation(message.to_string()));
    }
    Ok(response
        .get("result")
        .and_then(|result| result.get("value"))
        .cloned()
        .unwrap_or(Value::Null))
}

struct StatusSnapshot {
    statuses: Vec<(ContextEntry, ProbeStatus)>,
}

impl StatusSnapshot {
    fn elements(&self) -> impl Iterator<Item = &StatusElement> {
        self.statuses
            .iter()
            .flat_map(|(_, status)| status.elements.iter())
    }

    fn element_count(&self) -> usize {
        self.elements().count()
    }

    fn any_playing(&self) -> bool {
        self.elements().any(|element| element.playing)
    }

    fn main_playing(&self, prefer_main: bool) -> bool {
        if prefer_main {
            self.elements()
                .any(|element| element.main_marked && element.playing)
        } else {
            let non_ad: Vec<&StatusElement> = self
                .elements()
                .filter(|element| !element.ad_marked)
                .collect();
            if non_ad.is_empty() {
                self.any_playing()
            } else {
                non_ad.iter().any(|element| element.playing)
            }
        }
    }

    fn autoplay_rejected(&self) -> bool {
        self.elements().any(StatusElement::autoplay_rejected)
    }

    fn gate_login(&self) -> bool {
        self.statuses
            .iter()
            .any(|(_, status)| status.gate.login)
    }

    fn gate_verify(&self) -> bool {
        self.statuses
            .iter()
            .any(|(_, status)| status.gate.verify)
    }

    fn main_ready(&self) -> bool {
        self.statuses
            .iter()
            .any(|(_, status)| status.gate.main_ready)
    }

    fn main_ended(&self, prefer_main: bool) -> bool {
        if prefer_main {
            let played: Vec<&StatusElement> = self
                .elements()
                .filter(|element| element.main_marked && element.timeline.has_played)
                .collect();
            return !played.is_empty() && played.iter().all(|element| element.ended);
        }
        let non_ad: Vec<&StatusElement> = self
            .elements()
            .filter(|element| !element.ad_marked)
            .collect();
        if !non_ad.is_empty() {
            let played: Vec<&StatusElement> = non_ad
                .iter()
                .copied()
                .filter(|element| element.timeline.has_played)
                .collect();
            return !played.is_empty() && played.iter().all(|element| element.ended);
        }
        self.elements().any(|element| element.ended)
    }

    fn first_frame_presented(&self, prefer_main: bool) -> bool {
        if prefer_main {
            return self
                .elements()
                .filter(|element| element.main_marked)
                .any(StatusElement::first_frame_presented);
        }
        let non_ad: Vec<&StatusElement> = self
            .elements()
            .filter(|element| !element.ad_marked)
            .collect();
        if !non_ad.is_empty() {
            return non_ad
                .iter()
                .any(|element| element.first_frame_presented());
        }
        self.elements().any(StatusElement::first_frame_presented)
    }

    fn max_active_play_ms(&self, prefer_main: bool) -> f64 {
        if prefer_main {
            return self
                .elements()
                .filter(|element| element.main_marked)
                .map(|element| element.timeline.active_play_ms)
                .fold(0.0, f64::max);
        }
        let non_ad: Vec<&StatusElement> = self
            .elements()
            .filter(|element| !element.ad_marked)
            .collect();
        let candidates: Vec<&StatusElement> = if non_ad.is_empty() {
            self.elements().collect()
        } else {
            non_ad
        };
        candidates
            .iter()
            .map(|element| element.timeline.active_play_ms)
            .fold(0.0, f64::max)
    }
}

async fn poll_status(host: &BrowserHost, state: &Arc<Mutex<CollectorState>>) -> StatusSnapshot {
    let mut statuses = Vec::new();
    for entry in context_entries(state) {
        if let Ok(value) = evaluate_in_context(host, &entry, STATUS_EXPRESSION).await {
            if value.is_null() {
                continue;
            }
            if let Ok(status) = serde_json::from_value::<ProbeStatus>(value) {
                statuses.push((entry, status));
            }
        }
    }
    StatusSnapshot { statuses }
}

fn hints_json(hints: &VideoCaptureHints) -> Value {
    json!({
        "platformKey": hints.platform_key,
        "detectOnly": hints.detect_only,
        "canvasPlayer": hints.canvas_player,
        "playButtonSelectors": hints.play_button_selectors,
        "mainSelectors": hints.main_selectors,
        "adSelectors": hints.ad_selectors,
        "previewSelectors": hints.preview_selectors,
        "readySelectors": hints.ready_selectors,
        "loginTextPatterns": hints.login_text_patterns,
        "verifyTextPatterns": hints.verify_text_patterns,
    })
}

async fn configure_hints(
    host: &BrowserHost,
    state: &Arc<Mutex<CollectorState>>,
    hints: &VideoCaptureHints,
    configured: &mut HashSet<(String, i64)>,
) {
    let expression = format!(
        "window.__videoProbe && window.__videoProbe.configure ? window.__videoProbe.configure({}) : null",
        hints_json(hints)
    );
    for entry in context_entries(state) {
        let key = (entry.session_id.clone(), entry.context_id);
        if configured.contains(&key) {
            continue;
        }
        if evaluate_in_context(host, &entry, &expression).await.is_ok() {
            configured.insert(key);
        }
    }
}

async fn trigger_play(
    host: &BrowserHost,
    state: &Arc<Mutex<CollectorState>>,
    muted: bool,
    retry: bool,
) -> bool {
    let expression = format!(
        "window.__videoProbe && window.__videoProbe.playBest ? window.__videoProbe.playBest({}) : null",
        json!({ "muted": muted, "retry": retry })
    );
    let mut attempted = false;
    for entry in context_entries(state) {
        if let Ok(value) = evaluate_in_context(host, &entry, &expression).await {
            if let Ok(result) = serde_json::from_value::<PlayResult>(value) {
                attempted |= result.attempted || result.already_playing;
            }
        }
    }
    attempted
}

async fn collect_reports(
    host: &BrowserHost,
    state: &Arc<Mutex<CollectorState>>,
) -> Vec<analyze::ReportEnvelope> {
    let mut envelopes: Vec<analyze::ReportEnvelope> = Vec::new();
    for entry in context_entries(state) {
        let Ok(value) = evaluate_in_context(host, &entry, REPORT_EXPRESSION).await else {
            continue;
        };
        if value.is_null() {
            continue;
        }
        let Ok(report) = serde_json::from_value::<ProbeReport>(value) else {
            continue;
        };
        if let Some(existing) = envelopes
            .iter_mut()
            .find(|envelope| envelope.report.instance == report.instance)
        {
            existing.report = report;
            existing.session_id = entry.session_id.clone();
            existing.target_id = entry.target_id.clone();
            existing.frame_id = entry.frame_id.clone();
        } else {
            envelopes.push(analyze::ReportEnvelope {
                report,
                session_id: entry.session_id.clone(),
                target_id: entry.target_id.clone(),
                frame_id: entry.frame_id.clone(),
            });
        }
    }
    envelopes
}

const MAX_MEDIA_EVIDENCE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_MANIFEST_EVIDENCE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_MEDIA_EVIDENCE_REQUESTS: usize = 8;
const MAX_MANIFEST_EVIDENCE_REQUESTS: usize = 4;

async fn fetch_response_body(host: &BrowserHost, record: &RequestRecord) -> Option<Vec<u8>> {
    use base64::Engine as _;
    let response = host
        .call(
            Some(&record.session_id),
            "Network.getResponseBody",
            json!({ "requestId": record.request_id }),
        )
        .await
        .ok()?;
    let body = response.get("body").and_then(Value::as_str)?;
    if response
        .get("base64Encoded")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        base64::engine::general_purpose::STANDARD.decode(body).ok()
    } else {
        Some(body.as_bytes().to_vec())
    }
}

async fn collect_request_evidence(
    host: &BrowserHost,
    records: &[RequestRecord],
    reports: &[analyze::ReportEnvelope],
) -> HashMap<String, container::RequestEvidence> {
    let mse_urls = analyze::probe_fetch_urls(reports);
    let mut manifest_records: Vec<&RequestRecord> = Vec::new();
    let mut media_first_by_url: Vec<&RequestRecord> = Vec::new();
    let mut media_remaining: Vec<&RequestRecord> = Vec::new();
    let mut seen_media_urls: HashSet<String> = HashSet::new();
    for record in records {
        let (class, _) = network::classify(record, &mse_urls);
        match class {
            RequestClass::Manifest => {
                if record.data_bytes > 0 && record.data_bytes <= MAX_MANIFEST_EVIDENCE_BYTES {
                    manifest_records.push(record);
                }
            }
            RequestClass::MediaPayload => {
                if record.data_bytes == 0 || record.data_bytes > MAX_MEDIA_EVIDENCE_BYTES {
                    continue;
                }
                let url = record.url.clone().unwrap_or_else(|| record.key.clone());
                if seen_media_urls.insert(url) {
                    media_first_by_url.push(record);
                } else {
                    media_remaining.push(record);
                }
            }
            _ => {}
        }
    }
    let mut media_records = media_first_by_url;
    media_records.extend(media_remaining);
    media_records.truncate(MAX_MEDIA_EVIDENCE_REQUESTS);
    manifest_records.truncate(MAX_MANIFEST_EVIDENCE_REQUESTS);

    let mut evidence: HashMap<String, container::RequestEvidence> = HashMap::new();
    for record in manifest_records {
        let Some(bytes) = fetch_response_body(host, record).await else {
            continue;
        };
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        let url = record.url.as_deref().unwrap_or_default();
        if let Some(manifest) = container::parse_manifest(url, &text) {
            evidence
                .entry(record.key.clone())
                .or_default()
                .manifest = Some(manifest);
        }
    }
    for record in media_records {
        let Some(bytes) = fetch_response_body(host, record).await else {
            continue;
        };
        if let Some(container) = container::parse_mp4(&bytes) {
            evidence
                .entry(record.key.clone())
                .or_default()
                .container = Some(container);
        }
    }
    evidence
}

fn apply_samples(samples: &mut VideoSampleSet, chosen: Option<&ElementAnalysis>, policy: &ModePolicy) {
    let deferred: HashSet<&str> = policy
        .deferred_metric_ids
        .iter()
        .map(String::as_str)
        .collect();
    let Some(element) = chosen else {
        for metric_id in &policy.metric_ids {
            samples.unavailable(
                metric_id,
                SampleStatus::NotCollected,
                ReasonCode::NotReached,
                "未观测到可见视频元素",
            );
        }
        return;
    };
    for metric_id in &policy.metric_ids {
        if deferred.contains(metric_id.as_str()) {
            continue;
        }
        match metric_id.as_str() {
            "video.dns_ms" => match element.dns_ms {
                Some(value) => samples.observe(metric_id, value),
                None => samples.unavailable(
                    metric_id,
                    SampleStatus::Nullable,
                    ReasonCode::ResourceTimingUnavailable,
                    "主内容媒体请求缺少 Resource Timing",
                ),
            },
            "video.tcp_ms" => match element.tcp_ms {
                Some(value) => samples.observe(metric_id, value),
                None => samples.unavailable(
                    metric_id,
                    SampleStatus::Nullable,
                    ReasonCode::ResourceTimingUnavailable,
                    "主内容媒体请求缺少 Resource Timing",
                ),
            },
            "video.http_status" => match element.http_status {
                Some(value) => samples.observe(metric_id, value),
                None => samples.unavailable(
                    metric_id,
                    SampleStatus::NotCollected,
                    ReasonCode::NotReached,
                    if element.state == PlaybackState::Blocked {
                        "自动播放被阻止，未观测到主内容媒体响应"
                    } else {
                        "未观测到主内容媒体响应"
                    },
                ),
            },
            "video.startup_ms" => match element.startup_ms {
                Some(value) => samples.observe(metric_id, value),
                None => {
                    if element.state == PlaybackState::Blocked {
                        samples.unavailable(
                            metric_id,
                            SampleStatus::Blocked,
                            ReasonCode::AutoplayBlocked,
                            "play() 被 NotAllowedError 拒绝，未观测到起播",
                        );
                    } else if element.state == PlaybackState::Failed {
                        if element.media_error_code == Some(4) {
                            samples.unavailable(
                                metric_id,
                                SampleStatus::Unsupported,
                                ReasonCode::CodecUnsupported,
                                "媒体错误码 4，解码器不支持该内容",
                            );
                        } else {
                            samples.unavailable(
                                metric_id,
                                SampleStatus::NotCollected,
                                ReasonCode::NotReached,
                                "媒体加载失败，未观测到起播",
                            );
                        }
                    } else if element.state == PlaybackState::Played {
                        let message = if element.rvfc_unavailable {
                            "requestVideoFrameCallback 不可用，缺少首帧时间"
                        } else if element.first_frame_ms.is_some() {
                            "首帧早于可确认的播放起点，缺少可靠起点"
                        } else {
                            "未观测到首帧"
                        };
                        let nullable = crate::measurement::catalog::definition(metric_id)
                            .map(|definition| definition.nullable)
                            .unwrap_or(false);
                        if nullable {
                            samples.unavailable(
                                metric_id,
                                SampleStatus::Nullable,
                                ReasonCode::NoObservation,
                                message,
                            );
                        } else {
                            samples.unavailable(
                                metric_id,
                                SampleStatus::NotCollected,
                                ReasonCode::NotReached,
                                message,
                            );
                        }
                    } else {
                        samples.unavailable(
                            metric_id,
                            SampleStatus::NotCollected,
                            ReasonCode::NotReached,
                            "未观测到起播",
                        );
                    }
                }
            },
            "video.media_payload_bytes" => match element.media_payload_bytes {
                Some(value) => samples.observe(metric_id, value),
                None => {
                    if element.blob_backed {
                        samples.unavailable(
                            metric_id,
                            SampleStatus::Nullable,
                            ReasonCode::BytesUnattributedBlob,
                            "Blob 播放的媒体字节无法按播放消费归因",
                        );
                    } else if element.mse_unattributed {
                        samples.unavailable(
                            metric_id,
                            SampleStatus::Nullable,
                            ReasonCode::BytesUnattributedMse,
                            "MSE 载荷无法归属到元素",
                        );
                    } else if element.bytes_from_cache {
                        samples.unavailable(
                            metric_id,
                            SampleStatus::Nullable,
                            ReasonCode::BytesFromCache,
                            "媒体前缀来自缓存，网络字节不完整",
                        );
                    } else {
                        samples.unavailable(
                            metric_id,
                            SampleStatus::NotCollected,
                            ReasonCode::NotReached,
                            "未归属到主内容媒体请求",
                        );
                    }
                }
            },
            "video.manifest_bytes" => samples.observe(metric_id, element.manifest_bytes),
            "video.segment_count" => samples.observe(metric_id, element.segment_count),
            "video.download_rate_bytes_per_second" => match element.download_rate {
                Some(value) => samples.observe(metric_id, value),
                None => samples.unavailable(
                    metric_id,
                    SampleStatus::Nullable,
                    ReasonCode::NoObservation,
                    "缺少媒体字节或首末字节时间",
                ),
            },
            "video.rebuffer_count" => samples.observe(metric_id, element.rebuffer_count),
            "video.rebuffer_ms" => samples.observe(metric_id, element.rebuffer_ms),
            "video.active_play_ms" => samples.observe(metric_id, element.active_play_ms),
            "video.rebuffer_ratio" => samples.observe(metric_id, element.rebuffer_ratio.clamp(0.0, 1.0)),
            "video.observed_fps" => match element.observed_fps {
                Some(value) => samples.observe(metric_id, value),
                None => {
                    if element.has_media_keys {
                        samples.unavailable(
                            metric_id,
                            SampleStatus::Unsupported,
                            ReasonCode::DrmProtected,
                            "受保护媒体未暴露呈现帧",
                        );
                    } else {
                        samples.unavailable(
                            metric_id,
                            SampleStatus::Nullable,
                            ReasonCode::NoObservation,
                            "rVFC 帧数或活跃播放时长不足",
                        );
                    }
                }
            },
            "video.dropped_frames" => match element.dropped_frames {
                Some(value) => samples.observe(metric_id, value),
                None => {
                    if element.has_media_keys {
                        samples.unavailable(
                            metric_id,
                            SampleStatus::Unsupported,
                            ReasonCode::DrmProtected,
                            "受保护媒体未暴露播放质量",
                        );
                    } else {
                        samples.unavailable(
                            metric_id,
                            SampleStatus::NotCollected,
                            ReasonCode::NotReached,
                            "getVideoPlaybackQuality 不可用",
                        );
                    }
                }
            },
            "video.decoded_frames" => match element.decoded_frames {
                Some(value) => samples.observe(metric_id, value),
                None => {
                    if element.has_media_keys {
                        samples.unavailable(
                            metric_id,
                            SampleStatus::Unsupported,
                            ReasonCode::DrmProtected,
                            "受保护媒体未暴露播放质量",
                        );
                    } else {
                        samples.unavailable(
                            metric_id,
                            SampleStatus::NotCollected,
                            ReasonCode::NotReached,
                            "getVideoPlaybackQuality 不可用",
                        );
                    }
                }
            },
            "video.duration_ms" => match element.duration_ms {
                Some(value) => samples.observe(metric_id, value),
                None => samples.unavailable(
                    metric_id,
                    SampleStatus::Nullable,
                    ReasonCode::NoObservation,
                    "媒体时长不可用",
                ),
            },
            "video.width_px" | "video.height_px" => {
                let value = if metric_id == "video.width_px" {
                    element.video_width_px
                } else {
                    element.video_height_px
                };
                match value {
                    Some(value) => samples.observe(metric_id, value),
                    None => {
                        if element.media_error_code == Some(4) {
                            samples.unavailable(
                                metric_id,
                                SampleStatus::Unsupported,
                                ReasonCode::CodecUnsupported,
                                "媒体错误码 4，解码器不支持该内容，未观测到视频尺寸",
                            );
                        } else {
                            samples.unavailable(
                                metric_id,
                                SampleStatus::Nullable,
                                ReasonCode::NoObservation,
                                dimension_missing_message(element),
                            );
                        }
                    }
                }
            }
            "video.declared_bitrate_bytes_per_second" => match element.declared_bitrate {
                Some(value) => samples.observe(metric_id, value),
                None => samples.unavailable(
                    metric_id,
                    SampleStatus::Nullable,
                    ReasonCode::NoObservation,
                    declared_bitrate_missing_message(element),
                ),
            },
            _ => {}
        }
    }
}

fn dimension_missing_message(element: &ElementAnalysis) -> &'static str {
    match element.state {
        PlaybackState::Failed => "媒体加载失败，未观测到视频尺寸",
        PlaybackState::Blocked => "自动播放被阻止，未观测到视频尺寸",
        _ => "未观测到呈现帧与媒体元数据",
    }
}

fn declared_bitrate_missing_message(element: &ElementAnalysis) -> &'static str {
    match element.declared_bitrate_note {
        Some("manifest_variant_ambiguous") => "清单存在多个码率候选，未确定当前变体",
        Some("manifest_variant_unmatched") => "清单变体未匹配到实际播放内容",
        Some("manifest_without_bandwidth") => "清单未声明码率",
        Some("container_btrt_absent") => "媒体容器未声明码率",
        Some("media_body_unavailable") => "未取得媒体容器或清单响应体",
        _ => "未观测到容器或清单码率声明",
    }
}

fn doc_elapsed(doc_time_origin_ms: f64, doc_ms: f64, start_epoch_ms: f64) -> f64 {
    (doc_time_origin_ms + doc_ms - start_epoch_ms).max(0.0)
}

fn filter_metadata(value: &str) -> String {
    value
        .chars()
        .filter(|character| {
            character.is_ascii_alphanumeric()
                || matches!(character, '.' | '_' | '-' | '+' | ',')
        })
        .take(64)
        .collect()
}

fn build_events(
    analysis: &ScenarioAnalysis,
    chosen: Option<&ElementAnalysis>,
    observation: &Observation,
    clock: &CaptureClock,
    source: &Source,
    start_epoch_ms: f64,
    policy: &ModePolicy,
) -> Vec<TimelineEvent> {
    let mut events = vec![timeline_event(
        0.0,
        TimelineEventKind::NavigateStart,
        source,
        None,
        policy.metric_ids.clone(),
    )];
    if let Some(element) = chosen {
        let player_ready_ms = element
            .play_request_ms
            .or(Some(element.content_start_ms))
            .map(|doc_ms| doc_elapsed(element.doc_time_origin_ms, doc_ms, start_epoch_ms))
            .or_else(|| observation.trigger_epoch_ms.map(|epoch| (epoch - start_epoch_ms).max(0.0)));
        if let Some(player_ready_ms) = player_ready_ms {
            let excluded: Vec<String> = analysis
                .selection
                .excluded
                .iter()
                .map(|element| {
                    format!(
                        "{}:{}",
                        element
                            .label
                            .clone()
                            .unwrap_or_else(|| element.key.clone()),
                        element.reason
                    )
                })
                .collect();
            let ranked: Vec<String> = analysis
                .selection
                .ranked
                .iter()
                .map(|element| {
                    format!(
                        "{}:{:.0}",
                        element
                            .label
                            .clone()
                            .unwrap_or_else(|| element.key.clone()),
                        element.score
                    )
                })
                .collect();
            let no_evidence: Vec<String> = analysis
                .selection
                .no_evidence
                .iter()
                .map(|element| {
                    format!(
                        "{}:{}",
                        element
                            .label
                            .clone()
                            .unwrap_or_else(|| element.key.clone()),
                        element.reason
                    )
                })
                .collect();
            let codec = element
                .video_codec
                .as_deref()
                .map(filter_metadata)
                .unwrap_or_else(|| "none".to_string());
            let audio_codec = element
                .audio_codec
                .as_deref()
                .map(filter_metadata)
                .unwrap_or_else(|| "none".to_string());
            let codec_reason = if element.video_codec.is_some() {
                "none"
            } else if element.has_media_keys {
                "drm_protected"
            } else {
                "not_exposed"
            };
            let declared_bitrate_reason = if element.declared_bitrate.is_some() {
                "none"
            } else {
                element.declared_bitrate_note.unwrap_or("no_observation")
            };
            let mse_codec_note = match (&element.video_codec, &element.mse_video_codec) {
                (Some(primary), Some(mse))
                    if !primary.eq_ignore_ascii_case(mse) && !mse.is_empty() =>
                {
                    format!(";mse_codec={}", filter_metadata(mse))
                }
                _ => String::new(),
            };
            events.push(timeline_event(
                player_ready_ms,
                TimelineEventKind::PlayerReady,
                source,
                Some(format!(
                    "primary={};confirmed={};ranked=[{}];excluded=[{}];no_evidence=[{}];ambiguous={};anchor={};content_start_ms={:.1};width_source={};codec={};codec_source={};codec_reason={};audio_codec={};audio_codec_source={};declared_bitrate_source={};declared_bitrate_reason={}{}",
                    analysis
                        .selection
                        .primary_label
                        .clone()
                        .or_else(|| analysis.selection.primary_key.clone())
                        .unwrap_or_else(|| element.key.clone()),
                    analysis.selection.confirmed,
                    ranked.join(","),
                    excluded.join(","),
                    no_evidence.join(","),
                    analysis.selection.ambiguous,
                    element.startup_anchor.map(|anchor| anchor.label()).unwrap_or("none"),
                    element.content_start_ms,
                    element.dimension_source.unwrap_or("none"),
                    codec,
                    element.codec_source.unwrap_or("none"),
                    codec_reason,
                    audio_codec,
                    element.audio_codec_source.unwrap_or("none"),
                    element.declared_bitrate_source.unwrap_or("none"),
                    declared_bitrate_reason,
                    mse_codec_note
                )),
                vec!["video.startup_ms".to_string()],
            ));
        }
        if let Some(frame) = element.first_frame_ms {
            events.push(timeline_event(
                doc_elapsed(element.doc_time_origin_ms, frame, start_epoch_ms),
                TimelineEventKind::FirstFrame,
                source,
                Some(if policy.mode == ModeKey::VideoQuick {
                    "rvfc presentedFrames>0;window=first_frame".to_string()
                } else {
                    "rvfc presentedFrames>0".to_string()
                }),
                vec!["video.startup_ms".to_string()],
            ));
        }
        for (start, end) in &element.timeline.intervals {
            events.push(timeline_event(
                doc_elapsed(element.doc_time_origin_ms, *start, start_epoch_ms),
                TimelineEventKind::BufferStart,
                source,
                None,
                vec!["video.rebuffer_ms".to_string()],
            ));
            events.push(timeline_event(
                doc_elapsed(element.doc_time_origin_ms, *end, start_epoch_ms),
                TimelineEventKind::BufferEnd,
                source,
                Some(format!("duration_ms={:.1}", (end - start).max(0.0))),
                vec!["video.rebuffer_ms".to_string()],
            ));
        }
        if let Some(ended) = element.timeline.ended_event_ms {
            events.push(timeline_event(
                doc_elapsed(element.doc_time_origin_ms, ended, start_epoch_ms),
                TimelineEventKind::PlaybackEnd,
                source,
                Some("ended".to_string()),
                vec!["video.active_play_ms".to_string()],
            ));
        } else if let Some(canceled) = element.timeline.cancel_event_ms {
            events.push(timeline_event(
                doc_elapsed(element.doc_time_origin_ms, canceled, start_epoch_ms),
                TimelineEventKind::PlaybackEnd,
                source,
                Some("canceled".to_string()),
                vec!["video.active_play_ms".to_string()],
            ));
        }
        if let Some(download_start) = element.download_start_wall_ms {
            events.push(timeline_event(
                (download_start - start_epoch_ms).max(0.0),
                TimelineEventKind::DownloadStart,
                source,
                Some(element.current_src.clone()),
                vec!["video.media_payload_bytes".to_string()],
            ));
        }
        if let Some(first_byte) = element.first_byte_wall_ms {
            events.push(timeline_event(
                (first_byte - start_epoch_ms).max(0.0),
                TimelineEventKind::FirstByte,
                source,
                None,
                vec!["video.media_payload_bytes".to_string()],
            ));
        }
        if element.state == PlaybackState::Blocked {
            events.push(timeline_event(
                clock.elapsed_ms(),
                TimelineEventKind::AccessBlock,
                source,
                Some("autoplay_blocked".to_string()),
                vec!["video.startup_ms".to_string()],
            ));
        }
    }
    if observation.timed_out {
        events.push(timeline_event(
            clock.elapsed_ms(),
            TimelineEventKind::CollectTimeout,
            source,
            Some("采集窗口结束".to_string()),
            policy.metric_ids.clone(),
        ));
    }
    if observation.canceled {
        events.push(timeline_event(
            clock.elapsed_ms(),
            TimelineEventKind::Canceled,
            source,
            Some("采集收到取消".to_string()),
            policy.metric_ids.clone(),
        ));
    }
    events.sort_by(|left, right| left.at_ms.total_cmp(&right.at_ms));
    events
}

fn request_artifact(analysis: &ScenarioAnalysis, clock: &CaptureClock, policy: &ModePolicy) -> Artifact {
    let primary_key = analysis.primary().map(|element| element.key.as_str());
    let quick = policy.mode == ModeKey::VideoQuick;
    let rows: Vec<RequestSummary> = analysis
        .requests
        .iter()
        .map(|request| {
            let class = request.class.label();
            let mut resource_type = match request.attribution.element_key.as_deref() {
                Some(key) if Some(key) == primary_key => format!("{class}:primary"),
                Some(key) => {
                    match analysis.element(key) {
                        Some(element) if element.ad_marked && element.preview_marked => {
                            format!("{class}:preview")
                        }
                        Some(element) if element.ad_marked => format!("{class}:ad"),
                        _ => format!("{class}:secondary"),
                    }
                }
                None if request.class == RequestClass::MediaPayload => {
                    "media_payload:unattributed".to_string()
                }
                None => class.to_string(),
            };
            if request.attribution.shared {
                resource_type.push_str(":shared");
            }
            if request.class == RequestClass::MediaPayload && quick {
                resource_type.push_str(":window");
            }
            if request.record.canceled || request.record.failed {
                resource_type.push_str(":partial");
            }
            RequestSummary {
                request_id: request.record.key.clone(),
                status: request.record.status,
                bytes: Some(request.record.data_bytes),
                duration_ms: request.record.duration_ms(),
                resource_type,
            }
        })
        .collect();
    Artifact {
        artifact_id: format!("art_{}", uuid::Uuid::new_v4().simple()),
        kind: ArtifactKind::RequestSummary,
        created_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        captured_window: clock.window(),
        visibility: ArtifactVisibility::Restricted,
        media_type: None,
        storage_key: None,
        size_bytes: None,
        sha256: None,
        requests: Some(rows),
    }
}
