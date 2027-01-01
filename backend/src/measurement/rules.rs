use std::collections::HashSet;

use chrono::{DateTime, Utc};
use url::Url;

use super::catalog::{catalog, definition, mode_policy};
use super::error::{MeasurementError, MeasurementResult};
use super::model::{
    Aggregation, ArtifactKind, Attempt, AttemptStatus, Coverage, CreateTaskRequest,
    ExecutionSummary, InvalidReason, Item, MetricDefinition, Mode, PlaybackState, ReasonCode,
    ResultSummary, Sample, SampleStatus, Task, TaskResults, TaskType, TimelineEventKind, Validity,
    Window,
};

pub struct ResolvedTaskOptions {
    pub task_type: TaskType,
    pub mode: Mode,
    pub targets: Vec<String>,
    pub repeat_count: u32,
    pub max_attempts: u32,
    pub metric_ids: Vec<String>,
}

pub fn parse_timestamp(value: &str, field: &str) -> MeasurementResult<DateTime<Utc>> {
    if !value.ends_with('Z') {
        return Err(MeasurementError::Validation(format!(
            "{field} must use UTC Z suffix"
        )));
    }
    DateTime::parse_from_rfc3339(value)
        .map(|parsed| parsed.with_timezone(&Utc))
        .map_err(|_| MeasurementError::Validation(format!("{field} must be RFC3339 UTC")))
}

fn validate_target(task_type: TaskType, target: &str) -> MeasurementResult<()> {
    if target.is_empty() || target.len() > 2048 || target.chars().any(char::is_whitespace) {
        return Err(MeasurementError::Validation(
            "target is empty, too long, or contains whitespace".into(),
        ));
    }
    if task_type == TaskType::Ping {
        let host = target.trim_matches(|c| c == '[' || c == ']');
        if host.is_empty() || target.contains('/') || target.contains('@') {
            return Err(MeasurementError::Validation(
                "ping target must be a host name or IP address".into(),
            ));
        }
        return Ok(());
    }
    let parsed = Url::parse(target)
        .map_err(|_| MeasurementError::Validation("target must be an absolute URL".into()))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(MeasurementError::Validation(
            "network target requires an HTTP(S) URL with a host".into(),
        ));
    }
    Ok(())
}

pub fn resolve_task_request(request: &CreateTaskRequest) -> MeasurementResult<ResolvedTaskOptions> {
    let task_type = request
        .task_type
        .ok_or_else(|| MeasurementError::Validation("task_type is required".into()))?;
    let mode = request
        .mode
        .ok_or_else(|| MeasurementError::Validation("mode is required".into()))?;
    let targets = request
        .targets
        .clone()
        .ok_or_else(|| MeasurementError::Validation("targets are required".into()))?;
    if targets.is_empty() {
        return Err(MeasurementError::Validation(
            "targets must not be empty".into(),
        ));
    }
    if targets.len() > 1000 {
        return Err(MeasurementError::Validation(
            "targets must not exceed 1000".into(),
        ));
    }
    for target in &targets {
        validate_target(task_type, target)?;
    }
    if targets.iter().collect::<HashSet<_>>().len() != targets.len() {
        return Err(MeasurementError::Validation(
            "targets must be unique; use repeat_count for repetition".into(),
        ));
    }
    let repeat_count = request.repeat_count.unwrap_or(1);
    let max_attempts = request.max_attempts.unwrap_or(1);
    if !(1..=100).contains(&repeat_count) || !(1..=100).contains(&max_attempts) {
        return Err(MeasurementError::Validation(
            "repeat_count and max_attempts must be between 1 and 100".into(),
        ));
    }
    u32::try_from(targets.len())
        .ok()
        .and_then(|count| count.checked_mul(repeat_count))
        .filter(|count| *count <= 5000)
        .ok_or_else(|| {
            MeasurementError::Validation(
                "target_count * repeat_count must not exceed 5000".into(),
            )
        })?;
    let policy = mode_policy(task_type, mode);
    let metric_ids = request
        .metric_ids
        .clone()
        .unwrap_or_else(|| policy.metric_ids.clone());
    if metric_ids.is_empty() || metric_ids.iter().collect::<HashSet<_>>().len() != metric_ids.len()
    {
        return Err(MeasurementError::Validation(
            "metric_ids must be non-empty and unique".into(),
        ));
    }
    for metric_id in &metric_ids {
        if !policy.metric_ids.contains(metric_id) {
            return Err(MeasurementError::Validation(format!(
                "metric {metric_id} is not available in this mode"
            )));
        }
    }
    Ok(ResolvedTaskOptions {
        task_type,
        mode,
        targets,
        repeat_count,
        max_attempts,
        metric_ids,
    })
}

fn round_to_digits(value: f64, digits: u8) -> f64 {
    let factor = 10f64.powi(i32::from(digits));
    (value * factor).round() / factor
}

fn validate_window(window: &Window, field: &str) -> MeasurementResult<()> {
    let start = parse_timestamp(&window.started_at, field)?;
    let end = parse_timestamp(&window.ended_at, field)?;
    if end < start {
        return Err(MeasurementError::Validation(format!(
            "{field} ends before it starts"
        )));
    }
    Ok(())
}

fn reason_matches_status(status: SampleStatus, code: ReasonCode) -> bool {
    use ReasonCode::*;
    match status {
        SampleStatus::Nullable => matches!(
            code,
            NotApplicable
                | ConnectReused
                | NoCandidates
                | NoPaint
                | NoObservation
                | BytesFromCache
                | BytesUnattributedMse
                | BytesUnattributedBlob
                | ResourceTimingUnavailable
        ),
        SampleStatus::NotCollected => matches!(
            code,
            WindowClosed | CanceledPartial | Canceled | CollectorNotScheduled | NotReached
        ),
        SampleStatus::Unsupported => matches!(code, NotExposed | CodecUnsupported | DrmProtected),
        SampleStatus::CollectionFailed => matches!(
            code,
            Timeout
                | ProcessExit
                | ProtocolError
                | DecodeError
                | StorageError
                | EngineNotAvailable
                | NetworkFailure
        ),
        SampleStatus::Blocked => matches!(
            code,
            PermissionDenied
                | AuthRequired
                | AntiBotBlocked
                | PolicyBlocked
                | AutoplayBlocked
                | RegionBlocked
        ),
        SampleStatus::Observed => false,
    }
}

fn validate_sample(
    sample: &Sample,
    metric: &MetricDefinition,
    attempt: &Attempt,
) -> MeasurementResult<()> {
    if sample.metric_id != metric.metric_id
        || sample.definition_version != metric.version
        || sample.unit != metric.unit
        || sample.precision_digits != metric.precision_digits
        || sample.source.kind != metric.source_kind
    {
        return Err(MeasurementError::Validation(format!(
            "sample {} disagrees with metric definition {}",
            sample.sample_id, metric.metric_id
        )));
    }
    validate_window(&sample.observed_window, "sample observed_window")?;
    let sample_start = parse_timestamp(&sample.observed_window.started_at, "sample start")?;
    let sample_end = parse_timestamp(&sample.observed_window.ended_at, "sample end")?;
    let attempt_start = parse_timestamp(&attempt.started_at, "attempt start")?;
    if sample_start < attempt_start {
        return Err(MeasurementError::Validation(format!(
            "sample {} starts before its attempt",
            sample.sample_id
        )));
    }
    if let Some(finished_at) = &attempt.finished_at {
        let attempt_end = parse_timestamp(finished_at, "attempt finish")?;
        if sample_end > attempt_end {
            return Err(MeasurementError::Validation(format!(
                "sample {} ends after its attempt",
                sample.sample_id
            )));
        }
    }
    match (sample.status, sample.value, &sample.reason) {
        (SampleStatus::Observed, Some(value), None) => {
            if !value.is_finite()
                || value < metric.minimum
                || metric.maximum.is_some_and(|maximum| value > maximum)
                || (matches!(metric.unit, super::model::Unit::Byte | super::model::Unit::Count)
                    && value > 9_007_199_254_740_991.0)
            {
                return Err(MeasurementError::Validation(format!(
                    "sample {} is outside the metric range",
                    sample.sample_id
                )));
            }
            if metric.value_type == super::model::MetricValueType::Integer
                && value.fract() != 0.0
            {
                return Err(MeasurementError::Validation(format!(
                    "sample {} must be an integer",
                    sample.sample_id
                )));
            }
            if (round_to_digits(value, metric.precision_digits) - value).abs() > 1e-9 {
                return Err(MeasurementError::Validation(format!(
                    "sample {} exceeds metric precision",
                    sample.sample_id
                )));
            }
        }
        (status, None, Some(reason)) if status != SampleStatus::Observed => {
            if !reason_matches_status(status, reason.code) {
                return Err(MeasurementError::Validation(format!(
                    "sample {} reason code does not match status",
                    sample.sample_id
                )));
            }
            if status == SampleStatus::Nullable && !metric.nullable {
                return Err(MeasurementError::Validation(format!(
                    "sample {} is nullable but its definition is not",
                    sample.sample_id
                )));
            }
        }
        _ => {
            return Err(MeasurementError::Validation(format!(
                "sample {} value and reason disagree with status",
                sample.sample_id
            )));
        }
    }
    Ok(())
}

fn validate_playback(attempt: &Attempt, task_type: TaskType) -> MeasurementResult<()> {
    if task_type != TaskType::Video {
        if attempt.playback.is_some() {
            return Err(MeasurementError::Validation(
                "playback is only valid for video attempts".into(),
            ));
        }
        return Ok(());
    }
    let Some(playback) = attempt.playback.as_ref() else {
        if attempt.status == AttemptStatus::Running {
            return Ok(());
        }
        return Err(MeasurementError::Validation(
            "terminal video attempt requires playback status".into(),
        ));
    };
    let success_expected = playback.state == PlaybackState::Played;
    if playback.play_success != success_expected {
        return Err(MeasurementError::Validation(
            "play_success conflicts with playback state".into(),
        ));
    }
    if playback.ended && playback.canceled {
        return Err(MeasurementError::Validation(
            "ended and canceled playback are mutually exclusive".into(),
        ));
    }
    if matches!(
        playback.state,
        PlaybackState::Blocked | PlaybackState::NotStarted
    ) && playback.startup_evidence.is_some()
    {
        return Err(MeasurementError::Validation(
            "blocked or not_started playback has no startup evidence".into(),
        ));
    }
    if playback.state == PlaybackState::Played && playback.startup_evidence.is_none() {
        return Err(MeasurementError::Validation(
            "played playback requires startup evidence".into(),
        ));
    }
    Ok(())
}

fn validate_attempt_identity(attempt: &Attempt) -> MeasurementResult<()> {
    if attempt.sequence == 0 {
        return Err(MeasurementError::Validation(
            "attempt sequence starts at 1".into(),
        ));
    }
    let initial = attempt.sequence == 1;
    if initial != (attempt.kind == "initial") {
        return Err(MeasurementError::Validation(
            "initial attempt must have sequence 1; later attempts must be retry".into(),
        ));
    }
    if initial != attempt.retry_of_attempt_id.is_none() {
        return Err(MeasurementError::Validation(
            "retry_of_attempt_id must be set exactly for retries".into(),
        ));
    }
    let started = parse_timestamp(&attempt.started_at, "attempt started_at")?;
    match (&attempt.finished_at, attempt.status) {
        (None, AttemptStatus::Running) => {}
        (Some(finished_at), AttemptStatus::Running) => {
            parse_timestamp(finished_at, "attempt finished_at")?;
            return Err(MeasurementError::Validation(
                "running attempt cannot have finished_at".into(),
            ));
        }
        (None, _) => {
            return Err(MeasurementError::Validation(
                "terminal attempt requires finished_at".into(),
            ));
        }
        (Some(finished_at), _) => {
            if parse_timestamp(finished_at, "attempt finished_at")? < started {
                return Err(MeasurementError::Validation(
                    "attempt finishes before it starts".into(),
                ));
            }
        }
    }
    match attempt.status {
        AttemptStatus::Failed => {
            if attempt.error.is_none() {
                return Err(MeasurementError::Validation(
                    "failed attempt requires an error".into(),
                ));
            }
        }
        AttemptStatus::Completed => {
            if attempt.error.is_some() {
                return Err(MeasurementError::Validation(
                    "completed attempt cannot have an execution error".into(),
                ));
            }
        }
        AttemptStatus::Cancelled => {
            let error = attempt.error.as_ref().ok_or_else(|| {
                MeasurementError::Validation("cancelled attempt requires an error".into())
            })?;
            if error.code != "canceled_by_user" {
                return Err(MeasurementError::Validation(
                    "cancelled attempt requires canceled_by_user".into(),
                ));
            }
        }
        AttemptStatus::Running => {
            if attempt.error.is_some() {
                return Err(MeasurementError::Validation(
                    "running attempt cannot have an error".into(),
                ));
            }
        }
    }
    if attempt.status == AttemptStatus::Cancelled
        && (attempt.validity != Validity::Invalid
            || !attempt.invalid_reasons.contains(&InvalidReason::CanceledPartial))
    {
        return Err(MeasurementError::Validation(
            "cancelled attempts must retain invalid canceled_partial evidence".into(),
        ));
    }
    if attempt.validity == Validity::Valid && !attempt.invalid_reasons.is_empty()
        || attempt.validity == Validity::Invalid && attempt.invalid_reasons.is_empty()
    {
        return Err(MeasurementError::Validation(
            "validity and invalid_reasons disagree".into(),
        ));
    }
    for (index, event) in attempt.events.iter().enumerate() {
        if !event.at_ms.is_finite() || event.at_ms < 0.0 {
            return Err(MeasurementError::Validation(
                "timeline event at_ms must be finite and non-negative".into(),
            ));
        }
        if index > 0 && event.at_ms < attempt.events[index - 1].at_ms {
            return Err(MeasurementError::Validation(
                "timeline events must be ordered by at_ms".into(),
            ));
        }
        if event.kind == TimelineEventKind::Canceled && attempt.status != AttemptStatus::Cancelled {
            return Err(MeasurementError::Validation(
                "canceled event requires a cancelled attempt".into(),
            ));
        }
    }
    Ok(())
}

fn validate_artifacts(attempt: &Attempt) -> MeasurementResult<()> {
    let mut ids = HashSet::new();
    for artifact in &attempt.artifacts {
        if !ids.insert(&artifact.artifact_id) {
            return Err(MeasurementError::Validation(
                "artifact_id must be unique within an attempt".into(),
            ));
        }
        parse_timestamp(&artifact.created_at, "artifact created_at")?;
        validate_window(&artifact.captured_window, "artifact captured_window")?;
        match artifact.kind {
            ArtifactKind::Screenshot => {
                if artifact.media_type.is_none()
                    || artifact.storage_key.is_none()
                    || artifact.size_bytes.is_none()
                    || artifact.sha256.as_ref().is_none_or(|hash| {
                        hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
                    })
                    || artifact.requests.is_some()
                {
                    return Err(MeasurementError::Validation(
                        "screenshot artifact fields are inconsistent".into(),
                    ));
                }
            }
            ArtifactKind::RequestSummary => {
                if artifact.requests.is_none()
                    || artifact.media_type.is_some()
                    || artifact.storage_key.is_some()
                    || artifact.size_bytes.is_some()
                    || artifact.sha256.is_some()
                {
                    return Err(MeasurementError::Validation(
                        "request_summary artifact fields are inconsistent".into(),
                    ));
                }
                if artifact
                    .requests
                    .as_ref()
                    .is_some_and(|requests| requests.iter().any(|row| row.duration_ms.is_some_and(|value| !value.is_finite() || value < 0.0)))
                {
                    return Err(MeasurementError::Validation(
                        "request summary contains invalid duration".into(),
                    ));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn validate_samples_for_attempt(
    attempt: &Attempt,
    task: &Task,
    policy_required: &[String],
    deferred: &[String],
) -> MeasurementResult<()> {
    let mut ids = HashSet::new();
    let mut metrics = HashSet::new();
    for sample in &attempt.samples {
        if !ids.insert(&sample.sample_id) || !metrics.insert(sample.metric_id.as_str()) {
            return Err(MeasurementError::Validation(
                "sample_id and metric_id must be unique within an attempt".into(),
            ));
        }
        let metric = definition(&sample.metric_id).ok_or_else(|| {
            MeasurementError::Validation(format!("unknown metric {}", sample.metric_id))
        })?;
        validate_sample(sample, metric, attempt)?;
        if !task.metric_ids.contains(&sample.metric_id) {
            let deferred_unavailable = deferred.contains(&sample.metric_id)
                && sample.status == SampleStatus::NotCollected
                && sample
                    .reason
                    .as_ref()
                    .is_some_and(|reason| reason.code == ReasonCode::WindowClosed);
            if !deferred_unavailable {
                return Err(MeasurementError::Validation(format!(
                    "unexpected sample metric {} for this task",
                    sample.metric_id
                )));
            }
        }
    }
    if attempt.status != AttemptStatus::Running {
        if task.metric_ids.iter().any(|required| !metrics.contains(required.as_str())) {
            return Err(MeasurementError::Validation(
                "terminal attempt requires one sample for every task metric".into(),
            ));
        }
    }
    let _ = policy_required;
    Ok(())
}

pub fn validate_attempt_record(
    attempt: &Attempt,
    task: &Task,
) -> MeasurementResult<()> {
    validate_attempt_identity(attempt)?;
    validate_playback(attempt, task.task_type)?;
    validate_artifacts(attempt)?;
    let policy = mode_policy(task.task_type, task.mode);
    validate_samples_for_attempt(attempt, task, &policy.metric_ids, &policy.deferred_metric_ids)
}

pub fn validate_item(task: &Task, item: &Item) -> MeasurementResult<()> {
    match (task.task_type, item.platform.as_deref()) {
        (TaskType::Video, Some(platform)) if !platform.trim().is_empty() => {}
        (TaskType::Video, _) => {
            return Err(MeasurementError::Validation(
                "video item requires a non-empty platform key".into(),
            ));
        }
        (_, None) => {}
        _ => {
            return Err(MeasurementError::Validation(
                "platform is only valid for video items".into(),
            ));
        }
    }
    if item.repeat_index == 0 || item.repeat_index > task.repeat_count {
        return Err(MeasurementError::Validation(
            "item repeat_index is outside task repeat_count".into(),
        ));
    }
    let mut ids = HashSet::new();
    for (index, attempt) in item.attempts.iter().enumerate() {
        if !ids.insert(&attempt.attempt_id) {
            return Err(MeasurementError::Validation(
                "attempt_id must be unique within an item".into(),
            ));
        }
        if attempt.sequence != index as u32 + 1 {
            return Err(MeasurementError::Validation(
                "attempt sequence must be contiguous from 1".into(),
            ));
        }
        if index > 0 && attempt.retry_of_attempt_id.as_deref() != Some(item.attempts[index - 1].attempt_id.as_str()) {
            return Err(MeasurementError::Validation(
                "retry must reference the immediately preceding attempt".into(),
            ));
        }
        if attempt.sequence as usize > task.max_attempts as usize {
            return Err(MeasurementError::Validation(
                "attempt exceeds task max_attempts".into(),
            ));
        }
        validate_attempt_record(attempt, task)?;
    }
    let expected_latest = item.attempts.last().map(|attempt| attempt.attempt_id.as_str());
    if item.latest_attempt_id.as_deref() != expected_latest {
        return Err(MeasurementError::Validation(
            "latest_attempt_id must reference the highest sequence attempt".into(),
        ));
    }
    Ok(())
}

pub fn summarize_task(task: &mut Task, items: &[Item]) -> MeasurementResult<()> {
    let expected_items = usize::try_from(task.target_count * task.repeat_count)
        .map_err(|_| MeasurementError::Validation("task item count overflow".into()))?;
    if items.len() != expected_items {
        return Err(MeasurementError::Validation(
            "task item count must equal target_count * repeat_count".into(),
        ));
    }
    let mut targets = HashSet::new();
    let mut groups: std::collections::HashMap<&str, Vec<u32>> = std::collections::HashMap::new();
    for item in items {
        validate_item(task, item)?;
        groups.entry(item.target.as_str()).or_default().push(item.repeat_index);
    }
    for (target, mut repeats) in groups {
        targets.insert(target);
        repeats.sort_unstable();
        if repeats != (1..=task.repeat_count).collect::<Vec<_>>() {
            return Err(MeasurementError::Validation(
                "each target requires contiguous repeat_index values".into(),
            ));
        }
    }
    if targets.len() != task.target_count as usize {
        return Err(MeasurementError::Validation(
            "distinct item targets must equal target_count".into(),
        ));
    }
    let mut execution = ExecutionSummary {
        planned: items.len() as u32,
        not_started: 0,
        running: 0,
        completed: 0,
        failed: 0,
        cancelled: 0,
    };
    let mut complete_items = 0u32;
    let mut playback = PlaybackCounts::default();
    for item in items {
        let Some(attempt) = item.attempts.last() else {
            execution.not_started += 1;
            continue;
        };
        match attempt.status {
            AttemptStatus::Running => execution.running += 1,
            AttemptStatus::Completed => execution.completed += 1,
            AttemptStatus::Failed => execution.failed += 1,
            AttemptStatus::Cancelled => execution.cancelled += 1,
        }
        if task.task_type == TaskType::Video && attempt.validity == Validity::Valid {
            if let Some(state) = attempt.playback.as_ref().map(|playback| playback.state) {
                playback.record(state);
            }
        }
        let required_complete = task.metric_ids.iter().all(|metric_id| {
            attempt.samples.iter().any(|sample| {
                &sample.metric_id == metric_id
                    && matches!(
                        sample.status,
                        SampleStatus::Observed | SampleStatus::Nullable | SampleStatus::Unsupported
                    )
            })
        });
        if attempt.status == AttemptStatus::Completed
            && attempt.validity == Validity::Valid
            && required_complete
        {
            complete_items += 1;
        }
    }
    task.execution = execution;
    task.completeness = coverage(complete_items, items.len() as u32);
    task.playback = if task.task_type == TaskType::Video {
        Some(playback.finish())
    } else {
        None
    };
    Ok(())
}

pub struct FinalItemState {
    pub latest_status: Option<AttemptStatus>,
    pub validity: Option<Validity>,
    pub playback: Option<PlaybackState>,
    pub sample_statuses: Vec<(String, SampleStatus)>,
}

pub fn summarize_task_states(
    task: &mut Task,
    states: &[FinalItemState],
) -> MeasurementResult<()> {
    let expected_items = usize::try_from(task.target_count * task.repeat_count)
        .map_err(|_| MeasurementError::Validation("task item count overflow".into()))?;
    if states.len() != expected_items {
        return Err(MeasurementError::Validation(
            "task item count must equal target_count * repeat_count".into(),
        ));
    }
    let mut execution = ExecutionSummary {
        planned: states.len() as u32,
        not_started: 0,
        running: 0,
        completed: 0,
        failed: 0,
        cancelled: 0,
    };
    let mut complete_items = 0u32;
    let mut playback = PlaybackCounts::default();
    for state in states {
        let Some(status) = state.latest_status else {
            execution.not_started += 1;
            continue;
        };
        match status {
            AttemptStatus::Running => execution.running += 1,
            AttemptStatus::Completed => execution.completed += 1,
            AttemptStatus::Failed => execution.failed += 1,
            AttemptStatus::Cancelled => execution.cancelled += 1,
        }
        let validity = state.validity.ok_or_else(|| {
            MeasurementError::Validation("latest attempt validity is missing".into())
        })?;
        if task.task_type == TaskType::Video && validity == Validity::Valid {
            if let Some(playback_state) = state.playback {
                playback.record(playback_state);
            }
        }
        let accounted = task.metric_ids.iter().all(|metric_id| {
            state.sample_statuses.iter().any(|(candidate, sample_status)| {
                candidate == metric_id
                    && matches!(
                        sample_status,
                        SampleStatus::Observed | SampleStatus::Nullable | SampleStatus::Unsupported
                    )
            })
        });
        if status == AttemptStatus::Completed && validity == Validity::Valid && accounted {
            complete_items += 1;
        }
    }
    task.execution = execution;
    task.completeness = coverage(complete_items, states.len() as u32);
    task.playback = if task.task_type == TaskType::Video {
        Some(playback.finish())
    } else {
        None
    };
    Ok(())
}

#[derive(Default)]
struct PlaybackCounts {
    played: u32,
    failed: u32,
    blocked: u32,
    not_started: u32,
}

impl PlaybackCounts {
    fn record(&mut self, state: PlaybackState) {
        match state {
            PlaybackState::Played => self.played += 1,
            PlaybackState::Failed => self.failed += 1,
            PlaybackState::Blocked => self.blocked += 1,
            PlaybackState::NotStarted => self.not_started += 1,
        }
    }

    fn finish(self) -> super::model::PlaybackSummary {
        let denominator = self.played + self.failed;
        super::model::PlaybackSummary {
            played: self.played,
            failed: self.failed,
            blocked: self.blocked,
            not_started: self.not_started,
            denominator,
            rate: (denominator > 0).then(|| f64::from(self.played) / f64::from(denominator)),
        }
    }
}

pub fn coverage(numerator: u32, denominator: u32) -> Coverage {
    Coverage {
        numerator,
        denominator,
        rate: (denominator > 0).then(|| f64::from(numerator) / f64::from(denominator)),
    }
}

pub fn summarize_results(tasks: &[TaskResults]) -> ResultSummary {
    let mut execution = ExecutionSummary {
        planned: 0,
        not_started: 0,
        running: 0,
        completed: 0,
        failed: 0,
        cancelled: 0,
    };
    let mut numerator = 0u32;
    let mut denominator = 0u32;
    let mut playback_seen = false;
    let mut playback = PlaybackCounts::default();
    for result in tasks {
        execution.planned += result.task.execution.planned;
        execution.not_started += result.task.execution.not_started;
        execution.running += result.task.execution.running;
        execution.completed += result.task.execution.completed;
        execution.failed += result.task.execution.failed;
        execution.cancelled += result.task.execution.cancelled;
        numerator += result.task.completeness.numerator;
        denominator += result.task.completeness.denominator;
        if let Some(summary) = &result.task.playback {
            playback_seen = true;
            playback.played += summary.played;
            playback.failed += summary.failed;
            playback.blocked += summary.blocked;
            playback.not_started += summary.not_started;
        }
    }
    ResultSummary {
        execution,
        completeness: coverage(numerator, denominator),
        playback: playback_seen.then(|| playback.finish()),
    }
}

pub fn aggregate_status(samples: &[&Sample]) -> (&'static str, u32) {
    let counts = |status: SampleStatus| {
        samples
            .iter()
            .filter(|sample| sample.status == status)
            .count() as u32
    };
    let observed = counts(SampleStatus::Observed);
    if observed > 0 {
        return ("observed", observed);
    }
    let status = [
        (SampleStatus::CollectionFailed, "collection_failed"),
        (SampleStatus::Blocked, "blocked"),
        (SampleStatus::NotCollected, "not_collected"),
        (SampleStatus::Unsupported, "unsupported"),
        (SampleStatus::Nullable, "nullable"),
    ]
    .into_iter()
    .find(|(status, _)| counts(*status) > 0)
    .map(|(_, name)| name)
    .unwrap_or("no_data");
    (status, 0)
}

pub fn aggregate_numeric(
    samples: &[&Sample],
    metric: &MetricDefinition,
    aggregation: Aggregation,
) -> (Option<f64>, f64, u32) {
    let observed: Vec<f64> = samples
        .iter()
        .filter(|sample| sample.status == SampleStatus::Observed)
        .filter_map(|sample| sample.value)
        .collect();
    let denominator = observed.len() as u32;
    if aggregation == Aggregation::SuccessRatio {
        let criterion = metric
            .success_when
            .as_ref()
            .expect("success_ratio requires success_when");
        let successes = observed
            .iter()
            .filter(|value| **value >= criterion.lower && **value <= criterion.upper)
            .count() as f64;
        let value = (denominator > 0).then(|| round_to_digits(successes / f64::from(denominator), 4));
        return (value, successes, denominator);
    }
    if denominator == 0 {
        return (None, 0.0, 0);
    }
    let numerator: f64 = observed.iter().sum();
    let value = match aggregation {
        Aggregation::Mean => numerator / f64::from(denominator),
        Aggregation::Sum => numerator,
        Aggregation::Min => observed.iter().copied().fold(f64::INFINITY, f64::min),
        Aggregation::Max => observed.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        Aggregation::SuccessRatio => unreachable!(),
    };
    (
        Some(round_to_digits(value, metric.precision_digits)),
        numerator,
        denominator,
    )
}

pub fn validate_catalog() -> MeasurementResult<()> {
    let catalog = catalog();
    parse_timestamp("2026-01-01T00:00:00.000Z", "catalog validation")?;
    let mut mode_keys = HashSet::new();
    for policy in &catalog.modes {
        if !mode_keys.insert(policy.mode) {
            return Err(MeasurementError::Validation(
                "catalog mode policies must be unique".into(),
            ));
        }
        let mut ids = HashSet::new();
        for id in &policy.metric_ids {
            let metric = definition(id).ok_or_else(|| MeasurementError::Validation(format!("mode references unknown metric {id}")))?;
            if !ids.insert(id) || !metric.modes.contains(&policy.mode) {
                return Err(MeasurementError::Validation(format!("mode metric {id} disagrees with definition")));
            }
        }
        for id in &policy.deferred_metric_ids {
            if !definition(id).is_some() || ids.contains(id) || !metric_deferred(policy.mode, id) {
                return Err(MeasurementError::Validation(format!("deferred metric {id} is invalid")));
            }
        }
    }
    if mode_keys.len() != 8 {
        return Err(MeasurementError::Validation(
            "catalog must define all eight task/mode policies".into(),
        ));
    }
    for metric in &catalog.metrics {
        for aggregation in &metric.aggregations {
            if *aggregation == Aggregation::SuccessRatio && metric.success_when.is_none() {
                return Err(MeasurementError::Validation(format!(
                    "metric {} allows success_ratio without success_when",
                    metric.metric_id
                )));
            }
        }
    }
    Ok(())
}

fn metric_deferred(mode: super::model::ModeKey, id: &str) -> bool {
    !definition(id)
        .map(|metric| metric.modes.contains(&mode))
        .unwrap_or(false)
}
