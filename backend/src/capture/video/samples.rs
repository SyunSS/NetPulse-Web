use std::collections::HashMap;

use uuid::Uuid;

use crate::capture::outcome::CaptureOutcome;
use crate::measurement::catalog::definition;
use crate::measurement::model::{
    AttemptError, MetricDefinition, ModePolicy, Reason, ReasonCode, Sample, SampleStatus, Source,
    TimelineEvent, TimelineEventKind, Window,
};

pub(super) const VERSION: &str = env!("CARGO_PKG_VERSION");
pub(super) const SOURCE_NAME: &str = "netpulse-video-capture";

pub(super) struct CaptureClock {
    started: std::time::Instant,
    started_at: String,
}

impl CaptureClock {
    pub(super) fn start() -> Self {
        Self {
            started: std::time::Instant::now(),
            started_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        }
    }

    pub(super) fn elapsed_ms(&self) -> f64 {
        self.started.elapsed().as_secs_f64() * 1000.0
    }

    pub(super) fn window(&self) -> Window {
        Window {
            started_at: self.started_at.clone(),
            ended_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        }
    }
}

#[derive(Clone)]
enum Reading {
    Pending,
    Observed(f64),
    Unavailable {
        status: SampleStatus,
        code: ReasonCode,
        message: Option<String>,
    },
}

pub(super) struct VideoSampleSet {
    metric_ids: Vec<String>,
    readings: HashMap<String, Reading>,
}

impl VideoSampleSet {
    pub(super) fn new(policy: &ModePolicy) -> Self {
        let mut metric_ids = policy.metric_ids.clone();
        let mut readings = HashMap::new();
        for metric_id in &metric_ids {
            readings.insert(metric_id.clone(), Reading::Pending);
        }
        for metric_id in &policy.deferred_metric_ids {
            if readings.contains_key(metric_id) {
                continue;
            }
            metric_ids.push(metric_id.clone());
            readings.insert(
                metric_id.clone(),
                Reading::Unavailable {
                    status: SampleStatus::NotCollected,
                    code: ReasonCode::WindowClosed,
                    message: Some("该指标在首帧窗口内不采集".to_string()),
                },
            );
        }
        Self {
            metric_ids,
            readings,
        }
    }

    pub(super) fn observe(&mut self, metric_id: &str, value: f64) {
        if self.readings.contains_key(metric_id) {
            self.readings
                .insert(metric_id.to_string(), Reading::Observed(value));
        }
    }

    pub(super) fn unavailable(
        &mut self,
        metric_id: &str,
        status: SampleStatus,
        code: ReasonCode,
        message: impl Into<String>,
    ) {
        if self.readings.contains_key(metric_id) {
            self.readings.insert(
                metric_id.to_string(),
                Reading::Unavailable {
                    status,
                    code,
                    message: Some(message.into()),
                },
            );
        }
    }

    pub(super) fn fill_pending(
        &mut self,
        status: SampleStatus,
        code: ReasonCode,
        message: impl Into<String>,
    ) {
        let message = message.into();
        for reading in self.readings.values_mut() {
            if matches!(reading, Reading::Pending) {
                *reading = Reading::Unavailable {
                    status,
                    code,
                    message: Some(message.clone()),
                };
            }
        }
    }

    pub(super) fn into_samples(self, window: Window) -> Vec<Sample> {
        self.metric_ids
            .into_iter()
            .map(|metric_id| {
                let reading = self
                    .readings
                    .get(&metric_id)
                    .cloned()
                    .unwrap_or(Reading::Pending);
                let metric = definition(&metric_id)
                    .unwrap_or_else(|| panic!("video capture metric absent from catalog: {metric_id}"));
                make_sample(metric, reading, &window)
            })
            .collect()
    }
}

fn make_sample(metric: &MetricDefinition, reading: Reading, window: &Window) -> Sample {
    let (status, value, reason) = match reading {
        Reading::Pending => (
            SampleStatus::NotCollected,
            None,
            Some(Reason {
                code: ReasonCode::CollectorNotScheduled,
                message: Some("该指标未由当前采集阶段观测".to_string()),
            }),
        ),
        Reading::Observed(value) => {
            let factor = 10f64.powi(i32::from(metric.precision_digits));
            let rounded = (value * factor).round() / factor;
            (SampleStatus::Observed, Some(rounded), None)
        }
        Reading::Unavailable {
            status,
            code,
            message,
        } => (status, None, Some(Reason { code, message })),
    };
    Sample {
        sample_id: format!("smp_{}", Uuid::new_v4().simple()),
        metric_id: metric.metric_id.clone(),
        definition_version: metric.version.clone(),
        status,
        value,
        unit: metric.unit,
        source: Source {
            kind: metric.source_kind,
            name: SOURCE_NAME.to_string(),
            version: Some(VERSION.to_string()),
        },
        precision_digits: metric.precision_digits,
        observed_window: window.clone(),
        reason,
    }
}

pub(super) fn source(kind: crate::measurement::model::SourceKind) -> Source {
    Source {
        kind,
        name: SOURCE_NAME.to_string(),
        version: Some(VERSION.to_string()),
    }
}

pub(super) fn timeline_event(
    at_ms: f64,
    kind: TimelineEventKind,
    source: &Source,
    detail: Option<String>,
    metric_ids: Vec<String>,
) -> TimelineEvent {
    TimelineEvent {
        at_ms: at_ms.max(0.0),
        kind,
        source: source.clone(),
        detail,
        metric_ids,
    }
}

pub(super) fn attempt_error(code: &str, message: impl Into<String>) -> AttemptError {
    AttemptError {
        code: code.to_string(),
        message: message.into(),
    }
}

pub(super) fn outcome(
    samples: VideoSampleSet,
    clock: &CaptureClock,
    events: Vec<TimelineEvent>,
    artifacts: Vec<crate::measurement::model::Artifact>,
    playback: Option<crate::measurement::model::Playback>,
    invalid_reasons: Vec<crate::measurement::model::InvalidReason>,
    error: Option<AttemptError>,
) -> CaptureOutcome {
    let mut result = CaptureOutcome::valid();
    if !invalid_reasons.is_empty() {
        result.validity = crate::measurement::model::Validity::Invalid;
        result.invalid_reasons = invalid_reasons;
    }
    result.samples = samples.into_samples(clock.window());
    result.events = events;
    result.artifacts = artifacts;
    result.playback = playback;
    result.error = error;
    result
}
