use std::collections::HashSet;

use chrono::{DateTime, SecondsFormat, Utc};
use uuid::Uuid;

use crate::capture::outcome::CaptureOutcome;
use crate::measurement::catalog::definition;
use crate::measurement::model::{
    Attempt, AttemptError, AttemptStatus, InvalidReason, MetricDefinition, Playback, PlaybackState,
    Reason, ReasonCode, Sample, SampleStatus, Source, TaskType, TimelineEvent, Validity, Window,
};

use super::store::{AttemptRecord, TaskRecord};

pub const EXECUTOR_SOURCE: &str = "netpulse-executor";

pub fn now_utc() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub fn now_or_after(started_at: &str) -> String {
    let now = Utc::now();
    let started = DateTime::parse_from_rfc3339(started_at)
        .map(|parsed| parsed.with_timezone(&Utc))
        .ok();
    if started.is_some_and(|started| now < started) {
        started_at.to_string()
    } else {
        now.to_rfc3339_opts(SecondsFormat::Millis, true)
    }
}

pub fn initial_attempt(task: &TaskRecord, now: &str) -> Attempt {
    Attempt {
        attempt_id: format!("att_{}", Uuid::new_v4().simple()),
        sequence: 1,
        kind: "initial".to_string(),
        retry_of_attempt_id: None,
        status: AttemptStatus::Running,
        validity: Validity::Valid,
        invalid_reasons: Vec::new(),
        playback: running_playback(task.task_type),
        started_at: now.to_string(),
        finished_at: None,
        error: None,
        samples: Vec::new(),
        artifacts: Vec::new(),
        events: Vec::new(),
    }
}

pub fn running_playback(task_type: TaskType) -> Option<Playback> {
    (task_type == TaskType::Video).then(not_started_playback)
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

fn failed_playback() -> Playback {
    Playback {
        state: PlaybackState::Failed,
        play_success: false,
        ended: false,
        canceled: false,
        startup_evidence: None,
    }
}

fn canceled_playback() -> Playback {
    Playback {
        state: PlaybackState::NotStarted,
        play_success: false,
        ended: false,
        canceled: true,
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

pub fn sample_for_metric(
    metric: &MetricDefinition,
    status: SampleStatus,
    reason: ReasonCode,
    message: impl Into<String>,
    window: &Window,
) -> Sample {
    Sample {
        sample_id: format!("smp_{}", Uuid::new_v4().simple()),
        metric_id: metric.metric_id.clone(),
        definition_version: metric.version.clone(),
        status,
        value: None,
        unit: metric.unit,
        source: Source {
            kind: metric.source_kind,
            name: EXECUTOR_SOURCE.to_string(),
            version: Some(env!("CARGO_PKG_VERSION").to_string()),
        },
        precision_digits: metric.precision_digits,
        observed_window: window.clone(),
        reason: Some(Reason {
            code: reason,
            message: Some(message.into()),
        }),
    }
}

fn synthetic_samples(
    task: &TaskRecord,
    status: SampleStatus,
    reason: ReasonCode,
    message: &str,
    window: &Window,
) -> Vec<Sample> {
    task.metric_ids
        .iter()
        .filter_map(|metric_id| definition(metric_id))
        .map(|metric| sample_for_metric(metric, status, reason, message, window))
        .collect()
}

fn window(started_at: &str, ended_at: &str) -> Window {
    Window {
        started_at: started_at.to_string(),
        ended_at: ended_at.to_string(),
    }
}

fn synthetic_outcome(
    task: &TaskRecord,
    started_at: &str,
    finished_at: &str,
    status: SampleStatus,
    reason: ReasonCode,
    message: &str,
    error: Option<AttemptError>,
    validity: Validity,
    invalid_reasons: Vec<InvalidReason>,
    playback: Option<Playback>,
) -> CaptureOutcome {
    CaptureOutcome {
        validity,
        invalid_reasons,
        playback,
        error,
        samples: synthetic_samples(
            task,
            status,
            reason,
            message,
            &window(started_at, finished_at),
        ),
        artifacts: Vec::new(),
        events: Vec::<TimelineEvent>::new(),
    }
}

pub fn blocked_outcome(
    task: &TaskRecord,
    started_at: &str,
    finished_at: &str,
    message: &str,
) -> CaptureOutcome {
    synthetic_outcome(
        task,
        started_at,
        finished_at,
        SampleStatus::Blocked,
        ReasonCode::PolicyBlocked,
        message,
        None,
        Validity::Valid,
        Vec::new(),
        (task.task_type == TaskType::Video).then(blocked_playback),
    )
}

pub fn cancelled_outcome(
    task: &TaskRecord,
    started_at: &str,
    finished_at: &str,
    message: &str,
) -> CaptureOutcome {
    synthetic_outcome(
        task,
        started_at,
        finished_at,
        SampleStatus::NotCollected,
        ReasonCode::CanceledPartial,
        message,
        Some(AttemptError {
            code: "canceled_by_user".to_string(),
            message: message.to_string(),
        }),
        Validity::Invalid,
        vec![InvalidReason::CanceledPartial],
        (task.task_type == TaskType::Video).then(canceled_playback),
    )
}

pub fn timed_out_outcome(
    task: &TaskRecord,
    started_at: &str,
    finished_at: &str,
    message: &str,
) -> CaptureOutcome {
    synthetic_outcome(
        task,
        started_at,
        finished_at,
        SampleStatus::CollectionFailed,
        ReasonCode::Timeout,
        message,
        Some(AttemptError {
            code: "executor_timeout".to_string(),
            message: message.to_string(),
        }),
        Validity::Valid,
        Vec::new(),
        (task.task_type == TaskType::Video).then(failed_playback),
    )
}

pub fn process_exit_outcome(
    task: &TaskRecord,
    started_at: &str,
    finished_at: &str,
    message: &str,
) -> CaptureOutcome {
    synthetic_outcome(
        task,
        started_at,
        finished_at,
        SampleStatus::CollectionFailed,
        ReasonCode::ProcessExit,
        message,
        Some(AttemptError {
            code: "process_exit".to_string(),
            message: message.to_string(),
        }),
        Validity::Valid,
        Vec::new(),
        (task.task_type == TaskType::Video).then(failed_playback),
    )
}

pub fn executor_failure_outcome(
    task: &TaskRecord,
    started_at: &str,
    finished_at: &str,
    code: &str,
    message: &str,
) -> CaptureOutcome {
    synthetic_outcome(
        task,
        started_at,
        finished_at,
        SampleStatus::CollectionFailed,
        ReasonCode::ProtocolError,
        message,
        Some(AttemptError {
            code: code.to_string(),
            message: message.to_string(),
        }),
        Validity::Valid,
        Vec::new(),
        (task.task_type == TaskType::Video).then(failed_playback),
    )
}

pub fn engine_unavailable_outcome(
    task: &TaskRecord,
    started_at: &str,
    finished_at: &str,
    message: &str,
) -> CaptureOutcome {
    synthetic_outcome(
        task,
        started_at,
        finished_at,
        SampleStatus::CollectionFailed,
        ReasonCode::EngineNotAvailable,
        message,
        Some(AttemptError {
            code: "engine_not_available".to_string(),
            message: message.to_string(),
        }),
        Validity::Valid,
        Vec::new(),
        (task.task_type == TaskType::Video).then(not_started_playback),
    )
}

fn max_timestamp(current: &str, candidate: &str) -> String {
    let current_time = DateTime::parse_from_rfc3339(current).map(|value| value.with_timezone(&Utc));
    let candidate_time =
        DateTime::parse_from_rfc3339(candidate).map(|value| value.with_timezone(&Utc));
    match (current_time, candidate_time) {
        (Ok(current), Ok(candidate)) if candidate > current => {
            candidate.to_rfc3339_opts(SecondsFormat::Millis, true)
        }
        (Err(_), Ok(candidate)) => candidate.to_rfc3339_opts(SecondsFormat::Millis, true),
        _ => current.to_string(),
    }
}

pub fn terminal_attempt(
    task: &TaskRecord,
    running: &AttemptRecord,
    outcome: CaptureOutcome,
    finished_at: &str,
) -> Result<Attempt, crate::v2::executor::ExecutorError> {
    let allowed_metrics: HashSet<&str> = task.metric_ids.iter().map(String::as_str).collect();
    let mut samples = Vec::with_capacity(task.metric_ids.len());
    let mut present = HashSet::new();
    for sample in outcome.samples {
        if allowed_metrics.contains(sample.metric_id.as_str())
            && present.insert(sample.metric_id.clone())
        {
            samples.push(sample);
        }
    }
    let mut finished = max_timestamp(&running.started_at, finished_at);
    for sample in &samples {
        finished = max_timestamp(&finished, &sample.observed_window.ended_at);
    }
    let cancelled = outcome
        .error
        .as_ref()
        .is_some_and(|error| error.code == "canceled_by_user");
    let mut missing = false;
    let window = window(&running.started_at, &finished);
    for metric_id in &task.metric_ids {
        if present.contains(metric_id) {
            continue;
        }
        missing = true;
        let metric = definition(metric_id).ok_or_else(|| {
            crate::v2::executor::ExecutorError::new(format!("unknown task metric {metric_id}"))
        })?;
        let (status, reason, message) = if cancelled {
            (
                SampleStatus::NotCollected,
                ReasonCode::CanceledPartial,
                "采集被取消，未返回该指标",
            )
        } else {
            (
                SampleStatus::CollectionFailed,
                ReasonCode::ProtocolError,
                "采集器未返回该指标",
            )
        };
        samples.push(sample_for_metric(metric, status, reason, message, &window));
    }
    if samples.len() != task.metric_ids.len() {
        return Err(crate::v2::executor::ExecutorError::new(
            "attempt samples do not match task metrics",
        ));
    }
    let mut error = outcome.error;
    let mut status = if cancelled {
        AttemptStatus::Cancelled
    } else if error.is_some() {
        AttemptStatus::Failed
    } else if missing {
        AttemptStatus::Failed
    } else {
        AttemptStatus::Completed
    };
    if missing && error.is_none() && status == AttemptStatus::Failed {
        error = Some(AttemptError {
            code: "collector_incomplete".to_string(),
            message: "采集器未覆盖全部必采指标".to_string(),
        });
    }
    let mut invalid_reasons = outcome.invalid_reasons;
    if status == AttemptStatus::Cancelled {
        if !invalid_reasons.contains(&InvalidReason::CanceledPartial) {
            invalid_reasons.push(InvalidReason::CanceledPartial);
        }
        if error.is_none() {
            error = Some(AttemptError {
                code: "canceled_by_user".to_string(),
                message: "采集被取消".to_string(),
            });
        }
    }
    let playback = if task.task_type == TaskType::Video {
        match outcome.playback {
            Some(playback) => Some(playback),
            None => {
                if status == AttemptStatus::Completed {
                    status = AttemptStatus::Failed;
                    error = Some(AttemptError {
                        code: "playback_missing".to_string(),
                        message: "视频采集结果缺少播放状态".to_string(),
                    });
                }
                Some(match status {
                    AttemptStatus::Cancelled => canceled_playback(),
                    AttemptStatus::Failed => failed_playback(),
                    _ => not_started_playback(),
                })
            }
        }
    } else {
        None
    };
    if status == AttemptStatus::Failed && error.is_none() {
        error = Some(AttemptError {
            code: "collector_failed".to_string(),
            message: "采集流程失败".to_string(),
        });
    }
    if status == AttemptStatus::Completed && error.is_some() {
        status = AttemptStatus::Failed;
    }
    let validity = if invalid_reasons.is_empty() {
        Validity::Valid
    } else {
        Validity::Invalid
    };
    if validity == Validity::Invalid && invalid_reasons.is_empty() {
        return Err(crate::v2::executor::ExecutorError::new(
            "invalid attempt lacks invalid reasons",
        ));
    }
    let finished_at = Some(finished.clone());
    Ok(Attempt {
        attempt_id: running.attempt_id.clone(),
        sequence: running.sequence,
        kind: running.kind.clone(),
        retry_of_attempt_id: running.retry_of_attempt_id.clone(),
        status,
        validity,
        invalid_reasons,
        playback,
        started_at: running.started_at.clone(),
        finished_at,
        error,
        samples,
        artifacts: outcome.artifacts,
        events: outcome.events,
    })
}
