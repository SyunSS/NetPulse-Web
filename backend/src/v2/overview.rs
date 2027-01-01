use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{
    DateTime, Datelike, Duration as ChronoDuration, LocalResult, NaiveDate, NaiveDateTime,
    SecondsFormat, TimeZone, Timelike, Utc,
};
use chrono_tz::Tz;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};
use sqlx::{Row, SqlitePool};

use crate::measurement::catalog::definition;
use crate::measurement::model::{
    Aggregation, Attempt, AttemptStatus, Coverage, ExecutionSummary, Item, MetricDefinition, Mode,
    ModeKey, Playback, PlaybackState, PlaybackSummary, Sample, SampleStatus, Task, TaskResults,
    TaskStatus, TaskType, Unit, Validity,
};
use crate::measurement::rules::{aggregate_numeric, aggregate_status, coverage, parse_timestamp};

use super::error::ApiError;

#[derive(Debug, Clone)]
pub enum Nullable<T> {
    Present(T),
    Null,
}

impl<T> Nullable<T> {
    fn as_ref(&self) -> Option<&T> {
        match self {
            Self::Present(value) => Some(value),
            Self::Null => None,
        }
    }
}

impl<T: Serialize> Serialize for Nullable<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Present(value) => value.serialize(serializer),
            Self::Null => serializer.serialize_none(),
        }
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Nullable<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Option::<T>::deserialize(deserializer)?;
        Ok(match value {
            Some(value) => Self::Present(value),
            None => Self::Null,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DimKey {
    Target,
    TaskType,
    Mode,
    PlanId,
    Platform,
}

impl DimKey {
    fn as_str(self) -> &'static str {
        match self {
            Self::Target => "target",
            Self::TaskType => "task_type",
            Self::Mode => "mode",
            Self::PlanId => "plan_id",
            Self::Platform => "platform",
        }
    }
}

const CANONICAL_DIMENSIONS: [DimKey; 5] = [
    DimKey::TaskType,
    DimKey::Mode,
    DimKey::Target,
    DimKey::PlanId,
    DimKey::Platform,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Granularity {
    Total,
    Hour,
    Day,
    Week,
    Month,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComparisonMode {
    None,
    PreviousPeriod,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OverviewFilters {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_types: Option<Vec<TaskType>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modes: Option<Vec<Mode>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_ids: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub targets: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platforms: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetricSelection {
    pub metric_id: String,
    pub aggregation: Aggregation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnomalyRule {
    pub minimum_denominator: u32,
    pub relative_change_threshold: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OverviewQuery {
    pub from: String,
    pub to: String,
    pub timezone: String,
    pub granularity: Granularity,
    pub dimensions: Vec<DimKey>,
    pub metrics: Vec<MetricSelection>,
    pub filters: OverviewFilters,
    pub comparison: ComparisonMode,
    pub anomaly_rule: Nullable<AnomalyRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Counts {
    pub observed: u32,
    pub nullable: u32,
    pub not_collected: u32,
    pub unsupported: u32,
    pub collection_failed: u32,
    pub blocked: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct Aggregate {
    pub metric_id: String,
    pub definition_version: String,
    pub unit: Unit,
    pub aggregation: Aggregation,
    pub value: Option<f64>,
    pub numerator: f64,
    pub denominator: u32,
    pub status: String,
    pub counts: Counts,
}

#[derive(Debug, Clone, Serialize)]
pub struct Series {
    pub bucket_start: Option<String>,
    pub dimensions: Map<String, Value>,
    pub aggregates: Vec<Aggregate>,
    pub completeness: Coverage,
    pub playback: Option<PlaybackSummary>,
    pub execution: ExecutionSummary,
}

#[derive(Debug, Clone, Serialize)]
pub struct Evidence {
    pub task_id: String,
    pub item_id: String,
    pub attempt_id: String,
    pub sample_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Anomaly {
    pub kind: String,
    pub metric_id: Option<String>,
    pub bucket_start: Option<String>,
    pub dimensions: Map<String, Value>,
    pub baseline: Option<f64>,
    pub current: Option<f64>,
    pub evidence: Vec<Evidence>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Comparison {
    pub from: String,
    pub to: String,
    pub series: Vec<Series>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Overview {
    pub generated_at: String,
    pub query: OverviewQuery,
    pub series: Vec<Series>,
    pub comparison: Option<Comparison>,
    pub anomalies: Vec<Anomaly>,
}

type DimKeyValues = Vec<(DimKey, Option<String>)>;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct SeriesKey {
    bucket: Option<DateTime<Utc>>,
    dimensions: DimKeyValues,
}

#[derive(Debug, Clone)]
struct ItemContribution {
    task: Task,
    item: Item,
}

#[derive(Debug, Clone)]
struct SampleRef {
    task_id: String,
    item_id: String,
    attempt_id: String,
    sample: Sample,
}

#[derive(Default)]
struct SeriesAccumulator {
    items: Vec<ItemContribution>,
    samples: BTreeMap<String, Vec<SampleRef>>,
    modes: HashSet<ModeKey>,
}

struct SeriesData {
    key: SeriesKey,
    series: Series,
    items: Vec<ItemContribution>,
    samples: BTreeMap<String, Vec<SampleRef>>,
}

struct ValidatedQuery {
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    timezone: Tz,
    duration: ChronoDuration,
    metrics: Vec<MetricSelection>,
}

fn task_type_text(task_type: TaskType) -> &'static str {
    match task_type {
        TaskType::Website => "website",
        TaskType::Video => "video",
        TaskType::Download => "download",
        TaskType::Ping => "ping",
    }
}

fn mode_text(mode: Mode) -> &'static str {
    match mode {
        Mode::Quick => "quick",
        Mode::Full => "full",
    }
}

fn valid_prefixed_id(value: &str, prefix: &str) -> bool {
    let Some(rest) = value.strip_prefix(prefix) else {
        return false;
    };
    let mut chars = rest.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphanumeric()
        && chars.all(|character| {
            character.is_ascii_alphanumeric() || character == '_' || character == '-'
        })
}

fn validate_unique_strings(values: &[String], field: &str) -> Result<(), ApiError> {
    let mut seen = HashSet::new();
    for value in values {
        if value.is_empty() {
            return Err(ApiError::invalid_request(format!(
                "{field} must not contain empty values"
            )));
        }
        if !seen.insert(value.as_str()) {
            return Err(ApiError::invalid_request(format!("{field} must be unique")));
        }
    }
    Ok(())
}

fn validate_unique_values<T: PartialEq>(values: &[T], field: &str) -> Result<(), ApiError> {
    for (index, value) in values.iter().enumerate() {
        if values[..index].iter().any(|previous| previous == value) {
            return Err(ApiError::invalid_request(format!("{field} must be unique")));
        }
    }
    Ok(())
}

fn validate_query(query: &OverviewQuery) -> Result<ValidatedQuery, ApiError> {
    let from = parse_timestamp(&query.from, "from").map_err(ApiError::from)?;
    let to = parse_timestamp(&query.to, "to").map_err(ApiError::from)?;
    if from >= to {
        return Err(ApiError::invalid_request("from must be earlier than to"));
    }
    let timezone: Tz = query
        .timezone
        .parse()
        .map_err(|_| ApiError::invalid_request("timezone must be a valid IANA time zone"))?;
    validate_unique_values(&query.dimensions, "dimensions")?;
    if query.metrics.is_empty() {
        return Err(ApiError::invalid_request("metrics must not be empty"));
    }
    for selection in &query.metrics {
        let metric = definition(&selection.metric_id).ok_or_else(|| {
            ApiError::invalid_request(format!("unknown metric {}", selection.metric_id))
        })?;
        if !metric.aggregations.contains(&selection.aggregation) {
            return Err(ApiError::invalid_request(format!(
                "aggregation is not allowed for metric {}",
                selection.metric_id
            )));
        }
        if selection.aggregation == Aggregation::SuccessRatio && metric.success_when.is_none() {
            return Err(ApiError::invalid_request(format!(
                "success_ratio requires success_when for metric {}",
                selection.metric_id
            )));
        }
    }
    if let Some(values) = &query.filters.task_types {
        if values.is_empty() {
            return Err(ApiError::invalid_request(
                "filters.task_types must not be empty",
            ));
        }
        validate_unique_values(values, "filters.task_types")?;
    }
    if let Some(values) = &query.filters.modes {
        if values.is_empty() {
            return Err(ApiError::invalid_request("filters.modes must not be empty"));
        }
        validate_unique_values(values, "filters.modes")?;
    }
    if let Some(values) = &query.filters.plan_ids {
        if values.is_empty() {
            return Err(ApiError::invalid_request(
                "filters.plan_ids must not be empty",
            ));
        }
        validate_unique_strings(values, "filters.plan_ids")?;
        if values.iter().any(|value| !valid_prefixed_id(value, "pln_")) {
            return Err(ApiError::invalid_request(
                "filters.plan_ids contains an invalid id",
            ));
        }
    }
    if let Some(values) = &query.filters.targets {
        if values.is_empty() {
            return Err(ApiError::invalid_request(
                "filters.targets must not be empty",
            ));
        }
        validate_unique_strings(values, "filters.targets")?;
    }
    if let Some(values) = &query.filters.platforms {
        if values.is_empty() {
            return Err(ApiError::invalid_request(
                "filters.platforms must not be empty",
            ));
        }
        validate_unique_strings(values, "filters.platforms")?;
    }
    if let Some(rule) = query.anomaly_rule.as_ref() {
        if rule.minimum_denominator == 0 {
            return Err(ApiError::invalid_request(
                "anomaly_rule.minimum_denominator must be at least 1",
            ));
        }
        if !rule.relative_change_threshold.is_finite() || rule.relative_change_threshold < 0.0 {
            return Err(ApiError::invalid_request(
                "anomaly_rule.relative_change_threshold must be non-negative",
            ));
        }
    }
    let duration = to - from;
    Ok(ValidatedQuery {
        from,
        to,
        timezone,
        duration,
        metrics: query.metrics.clone(),
    })
}

fn resolve_local_start(
    timezone: Tz,
    naive: NaiveDateTime,
    reference: DateTime<Utc>,
) -> DateTime<Utc> {
    match timezone.from_local_datetime(&naive) {
        LocalResult::Single(value) => value.with_timezone(&Utc),
        LocalResult::Ambiguous(first, second) => {
            let first = first.with_timezone(&Utc);
            let second = second.with_timezone(&Utc);
            let earliest = first.min(second);
            let latest = first.max(second);
            if latest <= reference {
                latest
            } else if earliest <= reference {
                earliest
            } else {
                earliest
            }
        }
        LocalResult::None => {
            let base = Utc.from_utc_datetime(&naive);
            let mut low = (base - ChronoDuration::hours(24)).timestamp();
            let mut high = (base + ChronoDuration::hours(24)).timestamp();
            while low < high {
                let middle = low + (high - low) / 2;
                let local = DateTime::from_timestamp(middle, 0)
                    .expect("timestamp in range")
                    .with_timezone(&timezone)
                    .naive_local();
                if local >= naive {
                    high = middle;
                } else {
                    low = middle + 1;
                }
            }
            DateTime::from_timestamp(low, 0).expect("timestamp in range")
        }
    }
}

fn local_bucket_start(
    instant: DateTime<Utc>,
    timezone: Tz,
    granularity: Granularity,
) -> Option<DateTime<Utc>> {
    let naive = instant.with_timezone(&timezone).naive_local();
    let date = naive.date();
    let start = match granularity {
        Granularity::Total => return None,
        Granularity::Hour => date
            .and_hms_opt(naive.hour(), 0, 0)
            .expect("valid local hour"),
        Granularity::Day => date.and_hms_opt(0, 0, 0).expect("valid local day"),
        Granularity::Week => {
            let offset = ChronoDuration::days(i64::from(date.weekday().num_days_from_monday()));
            (date - offset)
                .and_hms_opt(0, 0, 0)
                .expect("valid local week")
        }
        Granularity::Month => NaiveDate::from_ymd_opt(date.year(), date.month(), 1)
            .expect("valid local month")
            .and_hms_opt(0, 0, 0)
            .expect("valid local month"),
    };
    Some(resolve_local_start(timezone, start, instant))
}

fn timestamp_text(instant: DateTime<Utc>) -> String {
    instant.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn dimension_value(task: &Task, item: &Item, key: DimKey) -> Option<String> {
    match key {
        DimKey::Target => Some(item.target.clone()),
        DimKey::TaskType => Some(task_type_text(task.task_type).to_string()),
        DimKey::Mode => Some(mode_text(task.mode).to_string()),
        DimKey::PlanId => task.plan_id.clone(),
        DimKey::Platform => item.platform.clone(),
    }
}

fn dimensions_key(query: &OverviewQuery, task: &Task, item: &Item) -> DimKeyValues {
    let selected: HashSet<DimKey> = query.dimensions.iter().copied().collect();
    CANONICAL_DIMENSIONS
        .into_iter()
        .filter(|key| selected.contains(key))
        .map(|key| (key, dimension_value(task, item, key)))
        .collect()
}

fn dimensions_object(dimensions: &DimKeyValues) -> Map<String, Value> {
    let mut object = Map::new();
    for (key, value) in dimensions {
        object.insert(
            key.as_str().to_string(),
            value.clone().map(Value::String).unwrap_or(Value::Null),
        );
    }
    object
}

fn item_matches(query: &OverviewQuery, item: &Item) -> bool {
    if let Some(targets) = &query.filters.targets {
        if !targets.iter().any(|target| target == &item.target) {
            return false;
        }
    }
    if let Some(platforms) = &query.filters.platforms {
        let Some(platform) = item.platform.as_deref() else {
            return false;
        };
        if !platforms.iter().any(|candidate| candidate == platform) {
            return false;
        }
    }
    true
}

fn latest_attempt_complete(task: &Task, item: &Item) -> bool {
    let Some(attempt) = item.attempts.last() else {
        return false;
    };
    if attempt.status != AttemptStatus::Completed || attempt.validity != Validity::Valid {
        return false;
    }
    task.metric_ids.iter().all(|metric_id| {
        attempt.samples.iter().any(|sample| {
            &sample.metric_id == metric_id
                && matches!(
                    sample.status,
                    SampleStatus::Observed | SampleStatus::Nullable | SampleStatus::Unsupported
                )
        })
    })
}

fn accumulate_samples(
    series: &mut BTreeMap<SeriesKey, SeriesAccumulator>,
    key: SeriesKey,
    sample_ref: SampleRef,
    mode_key: ModeKey,
) {
    let accumulator = series.entry(key).or_default();
    accumulator
        .samples
        .entry(sample_ref.sample.metric_id.clone())
        .or_default()
        .push(sample_ref);
    accumulator.modes.insert(mode_key);
}

fn compute_series(
    query: &OverviewQuery,
    validated: &ValidatedQuery,
    tasks: &[(DateTime<Utc>, TaskResults)],
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<Vec<SeriesData>, ApiError> {
    let selected_metrics: HashSet<&str> = validated
        .metrics
        .iter()
        .map(|selection| selection.metric_id.as_str())
        .collect();
    let mut series: BTreeMap<SeriesKey, SeriesAccumulator> = BTreeMap::new();
    for (finished, result) in tasks {
        if *finished < from || *finished >= to {
            continue;
        }
        let task = &result.task;
        for item in &result.items {
            if !item_matches(query, item) {
                continue;
            }
            let dimensions = dimensions_key(query, task, item);
            let mode_key = ModeKey::from_task(task.task_type, task.mode);
            let task_bucket = local_bucket_start(*finished, validated.timezone, query.granularity);
            let task_key = SeriesKey {
                bucket: task_bucket,
                dimensions: dimensions.clone(),
            };
            let accumulator = series.entry(task_key).or_default();
            accumulator.items.push(ItemContribution {
                task: task.clone(),
                item: item.clone(),
            });
            accumulator.modes.insert(mode_key);
            let Some(attempt) = item.attempts.last() else {
                continue;
            };
            if attempt.validity != Validity::Valid {
                continue;
            }
            for sample in &attempt.samples {
                if !selected_metrics.contains(sample.metric_id.as_str()) {
                    continue;
                }
                let Some(metric) = definition(&sample.metric_id) else {
                    continue;
                };
                if !metric.modes.contains(&mode_key) {
                    continue;
                }
                let ended_at = parse_timestamp(
                    &sample.observed_window.ended_at,
                    "sample observed_window ended_at",
                )
                .map_err(ApiError::from)?;
                if ended_at < from || ended_at >= to {
                    continue;
                }
                let sample_bucket =
                    local_bucket_start(ended_at, validated.timezone, query.granularity);
                let sample_key = SeriesKey {
                    bucket: sample_bucket,
                    dimensions: dimensions.clone(),
                };
                accumulate_samples(
                    &mut series,
                    sample_key,
                    SampleRef {
                        task_id: task.task_id.clone(),
                        item_id: item.item_id.clone(),
                        attempt_id: attempt.attempt_id.clone(),
                        sample: sample.clone(),
                    },
                    mode_key,
                );
            }
        }
    }

    let mut result = Vec::with_capacity(series.len());
    for (key, accumulator) in series {
        let execution = execution_summary(&accumulator.items);
        let completeness = completeness_summary(&accumulator.items);
        let playback = playback_summary(&accumulator.items);
        let mut aggregates = Vec::new();
        for selection in &validated.metrics {
            let metric =
                definition(&selection.metric_id).expect("validated metric definition exists");
            let applicable = accumulator
                .modes
                .iter()
                .any(|mode_key| metric.modes.contains(mode_key));
            if !applicable {
                continue;
            }
            let refs: Vec<&Sample> = accumulator
                .samples
                .get(&selection.metric_id)
                .map(|samples| samples.iter().map(|entry| &entry.sample).collect())
                .unwrap_or_default();
            aggregates.push(build_aggregate(metric, selection.aggregation, &refs));
        }
        let series = Series {
            bucket_start: key.bucket.map(timestamp_text),
            dimensions: dimensions_object(&key.dimensions),
            aggregates,
            completeness,
            playback,
            execution,
        };
        result.push(SeriesData {
            key,
            series,
            items: accumulator.items,
            samples: accumulator.samples,
        });
    }
    Ok(result)
}

fn execution_summary(items: &[ItemContribution]) -> ExecutionSummary {
    let mut summary = ExecutionSummary {
        planned: items.len() as u32,
        not_started: 0,
        running: 0,
        completed: 0,
        failed: 0,
        cancelled: 0,
    };
    for contribution in items {
        match contribution
            .item
            .attempts
            .last()
            .map(|attempt| attempt.status)
        {
            None => summary.not_started += 1,
            Some(AttemptStatus::Running) => summary.running += 1,
            Some(AttemptStatus::Completed) => summary.completed += 1,
            Some(AttemptStatus::Failed) => summary.failed += 1,
            Some(AttemptStatus::Cancelled) => summary.cancelled += 1,
        }
    }
    summary
}

fn completeness_summary(items: &[ItemContribution]) -> Coverage {
    let numerator = items
        .iter()
        .filter(|contribution| latest_attempt_complete(&contribution.task, &contribution.item))
        .count() as u32;
    coverage(numerator, items.len() as u32)
}

fn playback_summary(items: &[ItemContribution]) -> Option<PlaybackSummary> {
    let mut played = 0u32;
    let mut failed = 0u32;
    let mut blocked = 0u32;
    let mut not_started = 0u32;
    let mut has_video = false;
    for contribution in items {
        if contribution.task.task_type != TaskType::Video {
            continue;
        }
        has_video = true;
        let Some(attempt) = contribution.item.attempts.last() else {
            continue;
        };
        if attempt.validity != Validity::Valid {
            continue;
        }
        let Some(playback) = attempt.playback.as_ref() else {
            continue;
        };
        match playback.state {
            PlaybackState::Played => played += 1,
            PlaybackState::Failed => failed += 1,
            PlaybackState::Blocked => blocked += 1,
            PlaybackState::NotStarted => not_started += 1,
        }
    }
    if !has_video {
        return None;
    }
    let denominator = played + failed;
    Some(PlaybackSummary {
        played,
        failed,
        blocked,
        not_started,
        denominator,
        rate: (denominator > 0).then(|| f64::from(played) / f64::from(denominator)),
    })
}

fn status_counts(samples: &[&Sample]) -> Counts {
    let count = |status: SampleStatus| {
        samples
            .iter()
            .filter(|sample| sample.status == status)
            .count() as u32
    };
    Counts {
        observed: count(SampleStatus::Observed),
        nullable: count(SampleStatus::Nullable),
        not_collected: count(SampleStatus::NotCollected),
        unsupported: count(SampleStatus::Unsupported),
        collection_failed: count(SampleStatus::CollectionFailed),
        blocked: count(SampleStatus::Blocked),
    }
}

fn build_aggregate(
    metric: &MetricDefinition,
    aggregation: Aggregation,
    samples: &[&Sample],
) -> Aggregate {
    let (status, _) = aggregate_status(samples);
    let (value, numerator, denominator) = aggregate_numeric(samples, metric, aggregation);
    Aggregate {
        metric_id: metric.metric_id.clone(),
        definition_version: metric.version.clone(),
        unit: if aggregation == Aggregation::SuccessRatio {
            Unit::Ratio
        } else {
            metric.unit
        },
        aggregation,
        value,
        numerator,
        denominator,
        status: status.to_string(),
        counts: status_counts(samples),
    }
}

fn decode_stored<T: DeserializeOwned>(raw: &str, field: &str) -> Result<T, ApiError> {
    serde_json::from_value(Value::String(raw.to_string()))
        .map_err(|_| ApiError::internal(format!("stored {field} is invalid")))
}

fn u32_from_i64(value: i64, field: &str) -> Result<u32, ApiError> {
    u32::try_from(value).map_err(|_| ApiError::internal(format!("stored {field} is out of range")))
}

async fn load_candidate_tasks(
    pool: &SqlitePool,
    user_id: &str,
    query: &OverviewQuery,
    low: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<Vec<(DateTime<Utc>, TaskResults)>, ApiError> {
    let task_types: Option<Vec<&'static str>> = query
        .filters
        .task_types
        .as_ref()
        .map(|values| values.iter().map(|value| task_type_text(*value)).collect());
    let modes: Option<Vec<&'static str>> = query
        .filters
        .modes
        .as_ref()
        .map(|values| values.iter().map(|value| mode_text(*value)).collect());
    let low_text = timestamp_text(low);
    let to_text = timestamp_text(to);
    let task_rows = sqlx::query(
        "SELECT id, task_type, mode, target_count, repeat_count, max_attempts, metric_ids_json, status, created_at, started_at, finished_at, plan_id, plan_run_id FROM v2_task WHERE user_id = ? AND status IN ('completed', 'failed', 'cancelled') AND finished_at IS NOT NULL AND julianday(finished_at) >= julianday(?) AND julianday(finished_at) < julianday(?)",
    )
    .bind(user_id)
    .bind(&low_text)
    .bind(&to_text)
    .fetch_all(pool)
    .await
    .map_err(ApiError::from)?;
    let mut selected: HashMap<String, (DateTime<Utc>, Task)> = HashMap::new();
    for row in task_rows {
        let task_id: String = row.try_get("id").map_err(ApiError::from)?;
        let task_type: String = row.try_get("task_type").map_err(ApiError::from)?;
        let mode: String = row.try_get("mode").map_err(ApiError::from)?;
        let plan_id: Option<String> = row.try_get("plan_id").map_err(ApiError::from)?;
        let finished_at: String = row.try_get("finished_at").map_err(ApiError::from)?;
        if let Some(types) = &task_types {
            if !types.contains(&task_type.as_str()) {
                continue;
            }
        }
        if let Some(modes) = &modes {
            if !modes.contains(&mode.as_str()) {
                continue;
            }
        }
        if let Some(plan_ids) = &query.filters.plan_ids {
            let matches = plan_id
                .as_deref()
                .is_some_and(|plan_id| plan_ids.iter().any(|candidate| candidate == plan_id));
            if !matches {
                continue;
            }
        }
        let finished = parse_timestamp(&finished_at, "task finished_at").map_err(ApiError::from)?;
        let metric_ids_json: String = row.try_get("metric_ids_json").map_err(ApiError::from)?;
        let metric_ids: Vec<String> = serde_json::from_str(&metric_ids_json)
            .map_err(|_| ApiError::internal("stored metric_ids is invalid"))?;
        let task = Task {
            task_id: task_id.clone(),
            task_type: decode_stored(&task_type, "task_type")?,
            mode: decode_stored(&mode, "mode")?,
            target_count: u32_from_i64(
                row.try_get("target_count").map_err(ApiError::from)?,
                "target_count",
            )?,
            repeat_count: u32_from_i64(
                row.try_get("repeat_count").map_err(ApiError::from)?,
                "repeat_count",
            )?,
            max_attempts: u32_from_i64(
                row.try_get("max_attempts").map_err(ApiError::from)?,
                "max_attempts",
            )?,
            metric_ids,
            status: decode_stored::<TaskStatus>(
                &row.try_get::<String, _>("status").map_err(ApiError::from)?,
                "task status",
            )?,
            created_at: row.try_get("created_at").map_err(ApiError::from)?,
            started_at: row.try_get("started_at").map_err(ApiError::from)?,
            finished_at: Some(finished_at),
            plan_id,
            plan_run_id: row.try_get("plan_run_id").map_err(ApiError::from)?,
            execution: ExecutionSummary {
                planned: 0,
                not_started: 0,
                running: 0,
                completed: 0,
                failed: 0,
                cancelled: 0,
            },
            completeness: coverage(0, 0),
            playback: None,
        };
        selected.insert(task_id, (finished, task));
    }

    let item_rows = sqlx::query(
        "SELECT i.task_id, i.id AS item_id, i.target, i.platform_key, i.repeat_index, a.id AS attempt_id, a.sequence, a.kind, a.retry_of_attempt_id, a.status AS attempt_status, a.validity, a.playback_json, a.started_at AS attempt_started_at, a.finished_at AS attempt_finished_at FROM v2_item i LEFT JOIN v2_attempt a ON a.id = (SELECT id FROM v2_attempt WHERE item_id = i.id ORDER BY sequence DESC LIMIT 1) WHERE i.task_id IN (SELECT id FROM v2_task WHERE user_id = ? AND status IN ('completed', 'failed', 'cancelled') AND finished_at IS NOT NULL AND julianday(finished_at) >= julianday(?) AND julianday(finished_at) < julianday(?)) ORDER BY i.task_id, i.target_index, i.repeat_index, i.id",
    )
    .bind(user_id)
    .bind(&low_text)
    .bind(&to_text)
    .fetch_all(pool)
    .await
    .map_err(ApiError::from)?;
    let mut items_by_task: HashMap<String, Vec<Item>> = HashMap::new();
    for row in item_rows {
        let task_id: String = row.try_get("task_id").map_err(ApiError::from)?;
        if !selected.contains_key(&task_id) {
            continue;
        }
        let item_id: String = row.try_get("item_id").map_err(ApiError::from)?;
        let attempt_id: Option<String> = row.try_get("attempt_id").map_err(ApiError::from)?;
        let attempt = match &attempt_id {
            Some(attempt_id) => {
                let sequence = row
                    .try_get::<Option<i64>, _>("sequence")
                    .map_err(ApiError::from)?
                    .unwrap_or(1);
                let kind: Option<String> = row.try_get("kind").map_err(ApiError::from)?;
                let status: Option<String> =
                    row.try_get("attempt_status").map_err(ApiError::from)?;
                let validity: Option<String> = row.try_get("validity").map_err(ApiError::from)?;
                let playback_json: Option<String> =
                    row.try_get("playback_json").map_err(ApiError::from)?;
                let playback: Option<Playback> = playback_json
                    .as_deref()
                    .map(|raw| serde_json::from_str(raw))
                    .transpose()
                    .map_err(|_| ApiError::internal("stored playback is invalid"))?;
                Some(Attempt {
                    attempt_id: attempt_id.clone(),
                    sequence: u32_from_i64(sequence, "attempt sequence")?,
                    kind: kind.unwrap_or_else(|| "initial".to_string()),
                    retry_of_attempt_id: row
                        .try_get("retry_of_attempt_id")
                        .map_err(ApiError::from)?,
                    status: decode_stored(
                        status.as_deref().unwrap_or("completed"),
                        "attempt status",
                    )?,
                    validity: decode_stored(
                        validity.as_deref().unwrap_or("valid"),
                        "attempt validity",
                    )?,
                    invalid_reasons: Vec::new(),
                    playback,
                    started_at: row
                        .try_get::<Option<String>, _>("attempt_started_at")
                        .map_err(ApiError::from)?
                        .unwrap_or_else(|| "1970-01-01T00:00:00.000Z".to_string()),
                    finished_at: row.try_get("attempt_finished_at").map_err(ApiError::from)?,
                    error: None,
                    samples: Vec::new(),
                    artifacts: Vec::new(),
                    events: Vec::new(),
                })
            }
            None => None,
        };
        let item = Item {
            item_id,
            target: row.try_get("target").map_err(ApiError::from)?,
            platform: row.try_get("platform_key").map_err(ApiError::from)?,
            repeat_index: u32_from_i64(
                row.try_get("repeat_index").map_err(ApiError::from)?,
                "repeat_index",
            )?,
            latest_attempt_id: attempt_id,
            attempts: attempt.into_iter().collect(),
        };
        items_by_task.entry(task_id).or_default().push(item);
    }

    let sample_rows = sqlx::query(
        "SELECT i.task_id, i.id AS item_id, s.id, s.metric_id, s.definition_version, s.status, s.value, s.unit, s.source_kind, s.source_name, s.source_version, s.precision_digits, s.window_started_at, s.window_ended_at, s.reason_code, s.reason_message FROM v2_item i JOIN v2_attempt a ON a.id = (SELECT id FROM v2_attempt WHERE item_id = i.id ORDER BY sequence DESC LIMIT 1) JOIN v2_sample s ON s.attempt_id = a.id WHERE i.task_id IN (SELECT id FROM v2_task WHERE user_id = ? AND status IN ('completed', 'failed', 'cancelled') AND finished_at IS NOT NULL AND julianday(finished_at) >= julianday(?) AND julianday(finished_at) < julianday(?)) ORDER BY i.task_id, i.target_index, i.repeat_index, i.id, s.metric_id, s.id",
    )
    .bind(user_id)
    .bind(&low_text)
    .bind(&to_text)
    .fetch_all(pool)
    .await
    .map_err(ApiError::from)?;
    let mut samples_by_item: HashMap<(String, String), Vec<Sample>> = HashMap::new();
    for row in sample_rows {
        let task_id: String = row.try_get("task_id").map_err(ApiError::from)?;
        if !selected.contains_key(&task_id) {
            continue;
        }
        let item_id: String = row.try_get("item_id").map_err(ApiError::from)?;
        let reason_code: Option<String> = row.try_get("reason_code").map_err(ApiError::from)?;
        let reason = reason_code
            .map(|code| {
                Ok::<_, ApiError>(crate::measurement::model::Reason {
                    code: decode_stored(&code, "reason code")?,
                    message: row.try_get("reason_message").map_err(ApiError::from)?,
                })
            })
            .transpose()?;
        let sample = Sample {
            sample_id: row.try_get("id").map_err(ApiError::from)?,
            metric_id: row.try_get("metric_id").map_err(ApiError::from)?,
            definition_version: row.try_get("definition_version").map_err(ApiError::from)?,
            status: decode_stored(
                &row.try_get::<String, _>("status").map_err(ApiError::from)?,
                "sample status",
            )?,
            value: row.try_get("value").map_err(ApiError::from)?,
            unit: decode_stored(
                &row.try_get::<String, _>("unit").map_err(ApiError::from)?,
                "sample unit",
            )?,
            source: crate::measurement::model::Source {
                kind: decode_stored(
                    &row.try_get::<String, _>("source_kind")
                        .map_err(ApiError::from)?,
                    "source kind",
                )?,
                name: row.try_get("source_name").map_err(ApiError::from)?,
                version: row.try_get("source_version").map_err(ApiError::from)?,
            },
            precision_digits: u8::try_from(
                row.try_get::<i64, _>("precision_digits")
                    .map_err(ApiError::from)?,
            )
            .map_err(|_| ApiError::internal("stored precision is out of range"))?,
            observed_window: crate::measurement::model::Window {
                started_at: row.try_get("window_started_at").map_err(ApiError::from)?,
                ended_at: row.try_get("window_ended_at").map_err(ApiError::from)?,
            },
            reason,
        };
        samples_by_item
            .entry((task_id, item_id))
            .or_default()
            .push(sample);
    }

    let mut tasks = Vec::with_capacity(selected.len());
    for (task_id, (finished, task)) in selected {
        let mut items = items_by_task.remove(&task_id).unwrap_or_default();
        for item in &mut items {
            for attempt in &mut item.attempts {
                attempt.samples = samples_by_item
                    .remove(&(task_id.clone(), item.item_id.clone()))
                    .unwrap_or_default();
            }
        }
        tasks.push((finished, TaskResults { task, items }));
    }
    tasks.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| left.1.task.task_id.cmp(&right.1.task.task_id))
    });
    Ok(tasks)
}

fn sample_evidence(
    entries: &[SampleRef],
    only_status: Option<SampleStatus>,
    limit: usize,
) -> Vec<Evidence> {
    let mut matched: Vec<&SampleRef> = entries
        .iter()
        .filter(|entry| only_status.is_none_or(|status| entry.sample.status == status))
        .collect();
    matched.sort_by(|left, right| {
        left.task_id
            .cmp(&right.task_id)
            .then_with(|| left.item_id.cmp(&right.item_id))
            .then_with(|| left.attempt_id.cmp(&right.attempt_id))
            .then_with(|| left.sample.sample_id.cmp(&right.sample.sample_id))
    });
    matched
        .into_iter()
        .take(limit)
        .map(|entry| Evidence {
            task_id: entry.task_id.clone(),
            item_id: entry.item_id.clone(),
            attempt_id: entry.attempt_id.clone(),
            sample_id: Some(entry.sample.sample_id.clone()),
        })
        .collect()
}

fn metric_samples<'a>(data: &'a SeriesData, metric_id: &str) -> &'a [SampleRef] {
    data.samples
        .get(metric_id)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn baseline_match<'a>(
    baseline: &'a [SeriesData],
    current: &SeriesData,
    duration: ChronoDuration,
    granularity: Granularity,
) -> Option<&'a SeriesData> {
    let candidates = baseline
        .iter()
        .filter(|candidate| candidate.key.dimensions == current.key.dimensions);
    match current.key.bucket {
        None => candidates
            .into_iter()
            .find(|candidate| candidate.key.bucket.is_none()),
        Some(bucket) => {
            let target = bucket - duration;
            let tolerance = match granularity {
                Granularity::Hour => ChronoDuration::seconds(0),
                _ => ChronoDuration::hours(2),
            };
            candidates
                .filter_map(|candidate| {
                    let candidate_bucket = candidate.key.bucket?;
                    let difference = (candidate_bucket - target).num_milliseconds().abs();
                    (difference <= tolerance.num_milliseconds()).then_some((difference, candidate))
                })
                .min_by_key(|(difference, _)| *difference)
                .map(|(_, candidate)| candidate)
        }
    }
}

fn build_anomalies(
    query: &OverviewQuery,
    validated: &ValidatedQuery,
    current: &[SeriesData],
    baseline: Option<&[SeriesData]>,
    anomaly_rule: Option<&AnomalyRule>,
) -> Vec<Anomaly> {
    let mut anomalies = Vec::new();
    for data in current {
        let dimensions = dimensions_object(&data.key.dimensions);
        let bucket_start = data.key.bucket.map(timestamp_text);
        for aggregate in &data.series.aggregates {
            let entries = metric_samples(data, &aggregate.metric_id);
            let status = aggregate.status.as_str();
            if matches!(status, "collection_failed" | "blocked" | "not_collected")
                && !entries.is_empty()
            {
                let sample_status = match status {
                    "collection_failed" => SampleStatus::CollectionFailed,
                    "blocked" => SampleStatus::Blocked,
                    _ => SampleStatus::NotCollected,
                };
                let evidence = sample_evidence(entries, Some(sample_status), 1);
                if !evidence.is_empty() {
                    anomalies.push(Anomaly {
                        kind: status.to_string(),
                        metric_id: Some(aggregate.metric_id.clone()),
                        bucket_start: bucket_start.clone(),
                        dimensions: dimensions.clone(),
                        baseline: None,
                        current: None,
                        evidence,
                    });
                }
            } else if status != "observed" && !entries.is_empty() {
                let evidence = sample_evidence(entries, None, 1);
                if !evidence.is_empty() {
                    anomalies.push(Anomaly {
                        kind: "no_data".to_string(),
                        metric_id: Some(aggregate.metric_id.clone()),
                        bucket_start: bucket_start.clone(),
                        dimensions: dimensions.clone(),
                        baseline: None,
                        current: None,
                        evidence,
                    });
                }
            }
        }
        if data.series.completeness.numerator < data.series.completeness.denominator {
            let mut evidence: Vec<Evidence> = data
                .items
                .iter()
                .filter(|contribution| {
                    !latest_attempt_complete(&contribution.task, &contribution.item)
                })
                .filter_map(|contribution| {
                    let attempt = contribution.item.attempts.last()?;
                    Some(Evidence {
                        task_id: contribution.task.task_id.clone(),
                        item_id: contribution.item.item_id.clone(),
                        attempt_id: attempt.attempt_id.clone(),
                        sample_id: None,
                    })
                })
                .collect();
            evidence.sort_by(|left, right| {
                left.task_id
                    .cmp(&right.task_id)
                    .then_with(|| left.item_id.cmp(&right.item_id))
                    .then_with(|| left.attempt_id.cmp(&right.attempt_id))
            });
            evidence.truncate(20);
            if !evidence.is_empty() {
                anomalies.push(Anomaly {
                    kind: "no_data".to_string(),
                    metric_id: None,
                    bucket_start: bucket_start.clone(),
                    dimensions: dimensions.clone(),
                    baseline: None,
                    current: None,
                    evidence,
                });
            }
        }
        if let (Some(baseline_series), Some(anomaly_rule)) = (baseline, anomaly_rule) {
            for aggregate in &data.series.aggregates {
                let (Some(current_value), Some(baseline_value)) = (
                    aggregate.value,
                    baseline_match(baseline_series, data, validated.duration, query.granularity)
                        .and_then(|baseline_data| {
                            baseline_data
                                .series
                                .aggregates
                                .iter()
                                .find(|candidate| {
                                    candidate.metric_id == aggregate.metric_id
                                        && candidate.aggregation == aggregate.aggregation
                                })
                                .and_then(|candidate| candidate.value)
                        }),
                ) else {
                    continue;
                };
                let baseline_denominator =
                    baseline_match(baseline_series, data, validated.duration, query.granularity)
                        .and_then(|baseline_data| {
                            baseline_data
                                .series
                                .aggregates
                                .iter()
                                .find(|candidate| {
                                    candidate.metric_id == aggregate.metric_id
                                        && candidate.aggregation == aggregate.aggregation
                                })
                                .map(|candidate| candidate.denominator)
                        })
                        .unwrap_or(0);
                if aggregate.denominator < anomaly_rule.minimum_denominator
                    || baseline_denominator < anomaly_rule.minimum_denominator
                {
                    continue;
                }
                let triggered = if baseline_value == 0.0 {
                    current_value != 0.0
                } else {
                    let relative_change =
                        (current_value - baseline_value).abs() / baseline_value.abs();
                    relative_change >= anomaly_rule.relative_change_threshold
                        && relative_change > 0.0
                };
                if !triggered {
                    continue;
                }
                let entries = metric_samples(data, &aggregate.metric_id);
                let evidence = sample_evidence(entries, Some(SampleStatus::Observed), 20);
                if evidence.is_empty() {
                    continue;
                }
                anomalies.push(Anomaly {
                    kind: "value_shift".to_string(),
                    metric_id: Some(aggregate.metric_id.clone()),
                    bucket_start: bucket_start.clone(),
                    dimensions: dimensions.clone(),
                    baseline: Some(baseline_value),
                    current: Some(current_value),
                    evidence,
                });
            }
        }
    }
    anomalies
}

pub async fn overview(
    pool: &SqlitePool,
    user_id: &str,
    query: OverviewQuery,
    now: &str,
) -> Result<Overview, ApiError> {
    let validated = validate_query(&query)?;
    let low = match query.comparison {
        ComparisonMode::None => validated.from,
        ComparisonMode::PreviousPeriod => validated.from - validated.duration,
    };
    let tasks = load_candidate_tasks(pool, user_id, &query, low, validated.to).await?;
    let current = compute_series(&query, &validated, &tasks, validated.from, validated.to)?;
    let (comparison, baseline) = match query.comparison {
        ComparisonMode::None => (None, None),
        ComparisonMode::PreviousPeriod => {
            let baseline_from = validated.from - validated.duration;
            let baseline_series =
                compute_series(&query, &validated, &tasks, baseline_from, validated.from)?;
            let series = baseline_series
                .iter()
                .map(|data| data.series.clone())
                .collect();
            (
                Some(Comparison {
                    from: timestamp_text(baseline_from),
                    to: timestamp_text(validated.from),
                    series,
                }),
                Some(baseline_series),
            )
        }
    };
    let anomaly_rule = query.anomaly_rule.as_ref();
    let anomalies = build_anomalies(
        &query,
        &validated,
        &current,
        baseline.as_deref(),
        anomaly_rule,
    );
    let series = current.into_iter().map(|data| data.series).collect();
    Ok(Overview {
        generated_at: now.to_string(),
        query,
        series,
        comparison,
        anomalies,
    })
}
