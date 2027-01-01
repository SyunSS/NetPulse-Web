use std::collections::HashMap;
use std::time::Instant;

use chrono::{SecondsFormat, Utc};
use uuid::Uuid;

use crate::capture::outcome::CaptureOutcome;
use crate::measurement::catalog::definition;
use crate::measurement::model::{
    AttemptError, MetricDefinition, Reason, ReasonCode, Sample, SampleStatus, Source, TimelineEvent,
    TimelineEventKind, Window,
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

    pub(crate) fn window(&self) -> Window {
        Window {
            started_at: self.started_at.clone(),
            ended_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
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

pub(crate) fn outcome(
    samples: SampleSet,
    clock: &CaptureClock,
    events: Vec<TimelineEvent>,
    error: Option<AttemptError>,
) -> CaptureOutcome {
    let mut outcome = CaptureOutcome::valid();
    outcome.samples = samples.into_samples(clock.window());
    outcome.events = events;
    outcome.error = error;
    outcome
}

#[cfg(test)]
pub(crate) fn validate_outcome(
    outcome: &CaptureOutcome,
    policy: &crate::measurement::model::ModePolicy,
    task_type: crate::measurement::model::TaskType,
    mode: crate::measurement::model::Mode,
) {
    use crate::measurement::model::{
        Attempt, AttemptStatus, Coverage, ExecutionSummary, Item, Task, TaskStatus, Validity,
    };
    use crate::measurement::rules::validate_item;

    let started_at = outcome.samples[0].observed_window.started_at.clone();
    let finished_at = outcome.samples[0].observed_window.ended_at.clone();
    let status = if outcome.validity == Validity::Invalid {
        AttemptStatus::Cancelled
    } else if outcome.error.is_some() {
        AttemptStatus::Failed
    } else {
        AttemptStatus::Completed
    };
    let attempt = Attempt {
        attempt_id: "att_contract".into(),
        sequence: 1,
        kind: "initial".into(),
        retry_of_attempt_id: None,
        status,
        validity: outcome.validity,
        invalid_reasons: outcome.invalid_reasons.clone(),
        playback: outcome.playback.clone(),
        started_at: started_at.clone(),
        finished_at: Some(finished_at),
        error: outcome.error.clone(),
        samples: outcome.samples.clone(),
        artifacts: outcome.artifacts.clone(),
        events: outcome.events.clone(),
    };
    let item = Item {
        item_id: "itm_contract".into(),
        target: "contract-target".into(),
        platform: None,
        repeat_index: 1,
        latest_attempt_id: Some(attempt.attempt_id.clone()),
        attempts: vec![attempt],
    };
    let task = Task {
        task_id: "tsk_contract".into(),
        task_type,
        mode,
        target_count: 1,
        repeat_count: 1,
        max_attempts: 1,
        metric_ids: policy.metric_ids.clone(),
        status: TaskStatus::Completed,
        created_at: started_at,
        started_at: Some(outcome.samples[0].observed_window.started_at.clone()),
        finished_at: Some(outcome.samples[0].observed_window.ended_at.clone()),
        plan_id: None,
        plan_run_id: None,
        execution: ExecutionSummary {
            planned: 1,
            not_started: 0,
            running: 0,
            completed: 1,
            failed: 0,
            cancelled: 0,
        },
        completeness: Coverage {
            numerator: 0,
            denominator: 0,
            rate: None,
        },
        playback: None,
    };
    validate_item(&task, &item).unwrap();
}
