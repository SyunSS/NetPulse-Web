use std::collections::HashMap;
use std::time::Instant;

use chrono::{SecondsFormat, Utc};
use uuid::Uuid;

use crate::capture::outcome::CaptureOutcome;
use crate::measurement::catalog::definition;
use crate::measurement::model::{
    AttemptError, InvalidReason, MetricDefinition, Reason, ReasonCode, Sample, SampleStatus, Source,
    TimelineEvent, TimelineEventKind, Window,
};

pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");

pub(crate) struct CaptureClock {
    started: Instant,
    started_at: String,
}

impl CaptureClock {
    pub(crate) fn start() -> Self {
        Self {
            started: Instant::now(),
            started_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        }
    }

    pub(crate) fn elapsed_ms(&self) -> f64 {
        self.started.elapsed().as_secs_f64() * 1000.0
    }

    pub(crate) fn now_string(&self) -> String {
        Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
    }

    pub(crate) fn started_at(&self) -> &str {
        &self.started_at
    }

    pub(crate) fn window(&self, started_at: &str, ended_at: &str) -> Window {
        Window {
            started_at: started_at.to_string(),
            ended_at: ended_at.to_string(),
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

pub(crate) struct SampleSet {
    metric_ids: Vec<String>,
    readings: HashMap<String, Reading>,
    source_name: &'static str,
}

impl SampleSet {
    pub(crate) fn new(metric_ids: &[String], source_name: &'static str) -> Self {
        Self {
            metric_ids: metric_ids.to_vec(),
            readings: metric_ids
                .iter()
                .map(|metric_id| (metric_id.clone(), Reading::Pending))
                .collect(),
            source_name,
        }
    }

    pub(crate) fn observe(&mut self, metric_id: &str, value: f64) {
        if self.readings.contains_key(metric_id) {
            self.readings
                .insert(metric_id.to_string(), Reading::Observed(value));
        }
    }

    pub(crate) fn unavailable(
        &mut self,
        metric_id: &str,
        status: SampleStatus,
        code: ReasonCode,
        message: Option<String>,
    ) {
        if self.readings.contains_key(metric_id) {
            self.readings.insert(
                metric_id.to_string(),
                Reading::Unavailable {
                    status,
                    code,
                    message,
                },
            );
        }
    }

    pub(crate) fn fill_pending(
        &mut self,
        status: SampleStatus,
        code: ReasonCode,
        message: Option<String>,
    ) {
        for reading in self.readings.values_mut() {
            if matches!(reading, Reading::Pending) {
                *reading = Reading::Unavailable {
                    status,
                    code,
                    message: message.clone(),
                };
            }
        }
    }

    pub(crate) fn into_samples(self, window: Window) -> Vec<Sample> {
        self.metric_ids
            .into_iter()
            .map(|metric_id| {
                let reading = self
                    .readings
                    .get(&metric_id)
                    .cloned()
                    .unwrap_or(Reading::Pending);
                let metric = definition(&metric_id)
                    .unwrap_or_else(|| panic!("capture metric is absent from catalog: {metric_id}"));
                make_sample(metric, reading, self.source_name, &window)
            })
            .collect()
    }
}

fn make_sample(
    metric: &MetricDefinition,
    reading: Reading,
    source_name: &'static str,
    window: &Window,
) -> Sample {
    let (status, value, reason) = match reading {
        Reading::Pending => (
            SampleStatus::NotCollected,
            None,
            Some(Reason {
                code: ReasonCode::CollectorNotScheduled,
                message: Some("该指标未由当前采集阶段观测".into()),
            }),
        ),
        Reading::Observed(value) => {
            let rounded = round_to_precision(value, metric.precision_digits);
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
            name: source_name.to_string(),
            version: Some(VERSION.to_string()),
        },
        precision_digits: metric.precision_digits,
        observed_window: window.clone(),
        reason,
    }
}

fn round_to_precision(value: f64, digits: u8) -> f64 {
    let factor = 10f64.powi(i32::from(digits));
    (value * factor).round() / factor
}

pub(crate) fn event(
    kind: TimelineEventKind,
    source: &Source,
    clock: &CaptureClock,
    detail: Option<String>,
    metric_ids: &[String],
) -> TimelineEvent {
    TimelineEvent {
        at_ms: clock.elapsed_ms(),
        kind,
        source: source.clone(),
        detail,
        metric_ids: metric_ids.to_vec(),
    }
}

pub(crate) fn error(code: &str, message: impl Into<String>) -> AttemptError {
    AttemptError {
        code: code.to_string(),
        message: message.into(),
    }
}

pub(crate) fn source(kind: crate::measurement::model::SourceKind, name: &'static str) -> Source {
    Source {
        kind,
        name: name.to_string(),
        version: Some(VERSION.to_string()),
    }
}

pub(crate) fn outcome(
    samples: SampleSet,
    window: Window,
    events: Vec<TimelineEvent>,
    error: Option<AttemptError>,
) -> CaptureOutcome {
    let mut outcome = CaptureOutcome::valid();
    outcome.samples = samples.into_samples(window);
    outcome.events = events;
    outcome.error = error;
    outcome
}

pub(crate) fn cancelled_outcome(
    mut samples: SampleSet,
    window: Window,
    events: Vec<TimelineEvent>,
    message: String,
) -> CaptureOutcome {
    samples.fill_pending(
        SampleStatus::NotCollected,
        ReasonCode::CanceledPartial,
        Some(message.clone()),
    );
    let mut result = CaptureOutcome::invalid(InvalidReason::CanceledPartial);
    result.samples = samples.into_samples(window);
    result.events = events;
    result.error = Some(error("canceled_by_user", message));
    result
}
