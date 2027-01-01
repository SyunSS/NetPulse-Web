use std::path::PathBuf;
use std::time::Duration;

use tokio_util::sync::CancellationToken;
use url::Url;

use crate::capture::browser::{BrowserHost, BrowserOptions};
use crate::capture::outcome::CaptureOutcome;
use crate::measurement::model::{
    ModePolicy, ReasonCode, SampleStatus, SourceKind, TimelineEventKind,
};

use super::collector;
use super::support::{error, event, outcome, source, CaptureClock, SampleSet};

const SOURCE_NAME: &str = "netpulse-web-capture";

#[derive(Clone)]
pub struct WebCapture {
    pub executable: PathBuf,
    pub headless: bool,
    pub extra_args: Vec<String>,
    pub launch_timeout: Duration,
    pub shutdown_timeout: Duration,
}

impl WebCapture {
    pub fn new(executable: impl Into<PathBuf>) -> Self {
        Self {
            executable: executable.into(),
            headless: true,
            extra_args: vec![
                "--disable-background-timer-throttling".to_string(),
                "--disable-backgrounding-occluded-windows".to_string(),
                "--disable-renderer-backgrounding".to_string(),
            ],
            launch_timeout: Duration::from_secs(15),
            shutdown_timeout: Duration::from_secs(8),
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

    pub fn with_launch_timeout(mut self, timeout: Duration) -> Self {
        self.launch_timeout = timeout;
        self
    }

    pub fn with_shutdown_timeout(mut self, timeout: Duration) -> Self {
        self.shutdown_timeout = timeout;
        self
    }

    pub async fn capture(
        &self,
        target: &str,
        policy: &ModePolicy,
        cancel: CancellationToken,
    ) -> CaptureOutcome {
        let clock = CaptureClock::start();
        if let Some(outcome) = preflight(&clock, target, policy) {
            return outcome;
        }
        let mut options = BrowserOptions::new(self.executable.clone())
            .with_headless(self.headless)
            .with_launch_timeout(self.launch_timeout)
            .with_shutdown_timeout(self.shutdown_timeout);
        let mut seen = std::collections::HashSet::new();
        for arg in &self.extra_args {
            if seen.insert(arg.as_str()) {
                options = options.with_extra_arg(arg.clone());
            }
        }
        let host = match BrowserHost::launch(options).await {
            Ok(host) => host,
            Err(failure) => {
                let mut samples = SampleSet::new(&policy.metric_ids, SOURCE_NAME);
                samples.fill_pending(
                    SampleStatus::CollectionFailed,
                    ReasonCode::EngineNotAvailable,
                    Some(format!("Chrome 启动失败: {failure}")),
                );
                let window = clock.window(clock.started_at(), &clock.now_string());
                return outcome(
                    samples,
                    window,
                    Vec::new(),
                    Some(error("engine_not_available", failure.to_string())),
                );
            }
        };
        let result = self.capture_in_host(&host, target, policy, cancel).await;
        let _ = host.shutdown().await;
        result
    }

    pub async fn capture_in_host(
        &self,
        host: &BrowserHost,
        target: &str,
        policy: &ModePolicy,
        cancel: CancellationToken,
    ) -> CaptureOutcome {
        let clock = CaptureClock::start();
        if let Some(outcome) = preflight(&clock, target, policy) {
            return outcome;
        }
        let context = match host.create_context().await {
            Ok(context) => context,
            Err(failure) => {
                let mut samples = SampleSet::new(&policy.metric_ids, SOURCE_NAME);
                samples.fill_pending(
                    SampleStatus::CollectionFailed,
                    ReasonCode::EngineNotAvailable,
                    Some(format!("创建浏览器上下文失败: {failure}")),
                );
                let window = clock.window(clock.started_at(), &clock.now_string());
                return outcome(
                    samples,
                    window,
                    Vec::new(),
                    Some(error("engine_not_available", failure.to_string())),
                );
            }
        };
        let page = match context.create_page().await {
            Ok(page) => page,
            Err(failure) => {
                let _ = context.dispose().await;
                let mut samples = SampleSet::new(&policy.metric_ids, SOURCE_NAME);
                samples.fill_pending(
                    SampleStatus::CollectionFailed,
                    ReasonCode::EngineNotAvailable,
                    Some(format!("创建页面失败: {failure}")),
                );
                let window = clock.window(clock.started_at(), &clock.now_string());
                return outcome(
                    samples,
                    window,
                    Vec::new(),
                    Some(error("engine_not_available", failure.to_string())),
                );
            }
        };
        let result = collector::run(host, &page, target, policy, &clock, cancel).await;
        let _ = page.close().await;
        let _ = context.dispose().await;
        result
    }
}

fn preflight(clock: &CaptureClock, target: &str, policy: &ModePolicy) -> Option<CaptureOutcome> {
    let mut samples = SampleSet::new(&policy.metric_ids, SOURCE_NAME);
    let event_source = source(SourceKind::Browser, SOURCE_NAME);
    let window = clock.window(clock.started_at(), &clock.now_string());
    if policy.window.max_wall_ms == Some(0) {
        samples.fill_pending(
            SampleStatus::NotCollected,
            ReasonCode::WindowClosed,
            Some("策略窗口为零，未发起网页采集".into()),
        );
        return Some(outcome(samples, window, Vec::new(), None));
    }
    let parsed = Url::parse(target);
    let valid = parsed
        .as_ref()
        .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some());
    if valid {
        return None;
    }
    let message = match parsed {
        Ok(_) => "网页目标仅支持带主机名的 HTTP 或 HTTPS URL".to_string(),
        Err(failure) => format!("网页目标无法解析: {failure}"),
    };
    samples.fill_pending(
        SampleStatus::Blocked,
        ReasonCode::PolicyBlocked,
        Some(message.clone()),
    );
    let events = vec![event(
        TimelineEventKind::AccessBlock,
        &event_source,
        clock,
        Some(message.clone()),
        &policy.metric_ids,
    )];
    Some(outcome(
        samples,
        window,
        events,
        Some(error("unknown", message)),
    ))
}
