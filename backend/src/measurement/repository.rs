use std::collections::{HashMap, HashSet};

use serde::de::DeserializeOwned;
use serde_json::json;
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqliteConnection, SqlitePool};
use super::catalog::{catalog, definition, mode_definitions};
use super::error::{MeasurementError, MeasurementResult};
use super::ids;
use super::model::{
    Artifact, Attempt, AttemptError, AttemptStatus, CreateTaskRequest, DefinitionRef,
    ExecutionSummary, Item, LegacyLog, LegacyResult, LegacySemantics, LegacyTask, MetricDefinition,
    Playback, PlaybackState, Reason, ResultSet, Sample, Source, Task, TaskDetail, TaskItemState,
    TaskPage, TaskResults, TaskStatus, TaskType, TimelineEvent, Window,
};
use super::rules::{
    coverage, parse_timestamp, resolve_task_request, summarize_results, summarize_task,
    summarize_task_states, validate_attempt_record, FinalItemState,
};

const SCHEMA_SQL: &str = include_str!("../../../contracts/sqlite/schema.sql");
const LEGACY_SQL: &str = include_str!("../../../contracts/sqlite/legacy-migration.sql");

fn decode<T: DeserializeOwned>(value: &str, field: &str) -> MeasurementResult<T> {
    serde_json::from_value(json!(value))
        .map_err(|_| MeasurementError::Validation(format!("stored {field} is invalid")))
}

fn u32_value(value: i64, field: &str) -> MeasurementResult<u32> {
    u32::try_from(value)
        .map_err(|_| MeasurementError::Validation(format!("stored {field} is out of range")))
}

fn payload_json(status: Option<&str>, error_code: Option<&str>) -> MeasurementResult<String> {
    Ok(serde_json::to_string(&json!({
        "status": status,
        "error_code": error_code,
    }))?)
}

pub async fn ensure_schema(pool: &SqlitePool) -> MeasurementResult<()> {
    let mut transaction = pool.begin().await?;
    sqlx::raw_sql(SCHEMA_SQL).execute(&mut *transaction).await?;
    transaction.commit().await?;
    sync_catalog(pool).await
}

async fn sync_catalog(pool: &SqlitePool) -> MeasurementResult<()> {
    let mut transaction = pool.begin().await?;
    for metric in &catalog().metrics {
        let definition_json = serde_json::to_string(metric)?;
        sqlx::query(
            "INSERT INTO v2_definition (metric_id, version, definition_json) VALUES (?, ?, ?) ON CONFLICT(metric_id, version) DO NOTHING",
        )
        .bind(&metric.metric_id)
        .bind(&metric.version)
        .bind(definition_json)
        .execute(&mut *transaction)
        .await?;
    }
    transaction.commit().await?;
    Ok(())
}

pub async fn import_legacy(pool: &SqlitePool) -> MeasurementResult<()> {
    let exists: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'test_task'",
    )
    .fetch_one(pool)
    .await?;
    if exists == 0 {
        return Ok(());
    }
    let mut transaction = pool.begin().await?;
    if exists == 1 {
        sqlx::raw_sql(LEGACY_SQL)
            .execute(&mut *transaction)
            .await?;
    }
    transaction.commit().await?;
    Ok(())
}

async fn insert_event(
    transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    occurred_at: &str,
    event_type: &str,
    task_id: Option<&str>,
    item_id: Option<&str>,
    attempt_id: Option<&str>,
    sample_id: Option<&str>,
    status: Option<&str>,
    error_code: Option<&str>,
) -> MeasurementResult<()> {
    sqlx::query(
        "INSERT INTO v2_event (occurred_at, event_type, task_id, plan_id, plan_run_id, item_id, attempt_id, sample_id, payload_json) SELECT ?, ?, ?, plan_id, plan_run_id, ?, ?, ?, ? FROM v2_task WHERE id = ?",
    )
    .bind(occurred_at)
    .bind(event_type)
    .bind(task_id)
    .bind(item_id)
    .bind(attempt_id)
    .bind(sample_id)
    .bind(payload_json(status, error_code)?)
    .bind(task_id)
    .execute(&mut **transaction)
    .await?;
    Ok(())
}

pub async fn create_task(
    pool: &SqlitePool,
    user_id: &str,
    request: &CreateTaskRequest,
    now: &str,
) -> MeasurementResult<TaskDetail> {
    parse_timestamp(now, "task created_at")?;
    if user_id.is_empty() {
        return Err(MeasurementError::Validation("user_id is required".into()));
    }
    let options = resolve_task_request(request)?;
    let task_id = ids::task_id();
    let mut task = Task {
        task_id: task_id.clone(),
        task_type: options.task_type,
        mode: options.mode,
        target_count: options.targets.len() as u32,
        repeat_count: options.repeat_count,
        max_attempts: options.max_attempts,
        metric_ids: options.metric_ids.clone(),
        status: TaskStatus::Queued,
        created_at: now.to_string(),
        started_at: None,
        finished_at: None,
        plan_id: None,
        plan_run_id: None,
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
    let mut items = Vec::new();
    let mut item_states = Vec::new();
    let initial_platform = (options.task_type == TaskType::Video).then(|| "unknown".to_string());
    for (target_index, target) in options.targets.iter().enumerate() {
        for repeat_index in 1..=options.repeat_count {
            let item_id = ids::item_id();
            items.push(Item {
                item_id: item_id.clone(),
                target: target.clone(),
                platform: initial_platform.clone(),
                repeat_index,
                latest_attempt_id: None,
                attempts: Vec::new(),
            });
            item_states.push((
                item_id.clone(),
                target.clone(),
                repeat_index,
                initial_platform.clone(),
                target_index as i64,
            ));
        }
    }
    summarize_task(&mut task, &items)?;
    let metric_ids_json = serde_json::to_string(&options.metric_ids)?;
    let mut transaction = pool.begin().await?;
    sqlx::query(
        "INSERT INTO v2_task (id, user_id, plan_id, plan_run_id, task_type, mode, target_count, repeat_count, max_attempts, metric_catalog_version, metric_ids_json, status, created_at, started_at, finished_at) VALUES (?, ?, NULL, NULL, ?, ?, ?, ?, ?, ?, ?, 'queued', ?, NULL, NULL)",
    )
    .bind(&task_id)
    .bind(user_id)
    .bind(enum_text(&options.task_type)?)
    .bind(enum_text(&options.mode)?)
    .bind(options.targets.len() as i64)
    .bind(i64::from(options.repeat_count))
    .bind(i64::from(options.max_attempts))
    .bind(&catalog().catalog_version)
    .bind(&metric_ids_json)
    .bind(now)
    .execute(&mut *transaction)
    .await?;
    for (item_id, target, repeat_index, platform, target_index) in &item_states {
        sqlx::query(
            "INSERT INTO v2_item (id, task_id, target, platform_key, target_index, repeat_index, created_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(item_id)
        .bind(&task_id)
        .bind(target)
        .bind(platform)
        .bind(target_index)
        .bind(i64::from(*repeat_index))
        .bind(now)
        .execute(&mut *transaction)
        .await?;
    }
    insert_event(
        &mut transaction,
        now,
        "task.created",
        Some(&task_id),
        None,
        None,
        None,
        Some("queued"),
        None,
    )
    .await?;
    transaction.commit().await?;
    Ok(TaskDetail {
        task,
        metric_definitions: mode_definitions(options.task_type, options.mode)
            .into_iter()
            .filter(|metric| options.metric_ids.contains(&metric.metric_id))
            .cloned()
            .collect(),
        items: item_states
            .into_iter()
            .map(|(item_id, target, repeat_index, platform, _)| TaskItemState {
                item_id,
                target,
                platform,
                repeat_index,
                latest_attempt_id: None,
                attempt_ids: Vec::new(),
            })
            .collect(),
    })
}

fn enum_text<T: serde::Serialize>(value: &T) -> MeasurementResult<String> {
    let serialized = serde_json::to_string(value)?;
    Ok(serialized.trim_matches('"').to_string())
}

const TASK_SELECT_PREFIX: &str = "SELECT id, task_type, mode, target_count, repeat_count, max_attempts, metric_ids_json, status, created_at, started_at, finished_at, plan_id, plan_run_id FROM v2_task";
const TASK_SELECT: &str = "SELECT id, task_type, mode, target_count, repeat_count, max_attempts, metric_ids_json, status, created_at, started_at, finished_at, plan_id, plan_run_id FROM v2_task WHERE id = ?";

fn task_from_row(row: &SqliteRow) -> MeasurementResult<Task> {
    let metric_ids_json: String = row.try_get("metric_ids_json")?;
    let metric_ids: Vec<String> = serde_json::from_str(&metric_ids_json)?;
    Ok(Task {
        task_id: row.try_get("id")?,
        task_type: decode(&row.try_get::<String, _>("task_type")?, "task_type")?,
        mode: decode(&row.try_get::<String, _>("mode")?, "mode")?,
        target_count: u32_value(row.try_get("target_count")?, "target_count")?,
        repeat_count: u32_value(row.try_get("repeat_count")?, "repeat_count")?,
        max_attempts: u32_value(row.try_get("max_attempts")?, "max_attempts")?,
        metric_ids,
        status: decode(&row.try_get::<String, _>("status")?, "task status")?,
        created_at: row.try_get("created_at")?,
        started_at: row.try_get("started_at")?,
        finished_at: row.try_get("finished_at")?,
        plan_id: row.try_get("plan_id")?,
        plan_run_id: row.try_get("plan_run_id")?,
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
    })
}

async fn load_task_row(
    connection: &mut SqliteConnection,
    task_id: &str,
) -> MeasurementResult<Option<Task>> {
    let row = sqlx::query(
        "SELECT id, task_type, mode, target_count, repeat_count, max_attempts, metric_ids_json, status, created_at, started_at, finished_at, plan_id, plan_run_id FROM v2_task WHERE id = ?",
    )
    .bind(task_id)
    .fetch_optional(&mut *connection)
    .await?;
    row.as_ref().map(task_from_row).transpose()
}

async fn load_samples(
    connection: &mut SqliteConnection,
    attempt_id: &str,
) -> MeasurementResult<Vec<Sample>> {
    let rows = sqlx::query(
        "SELECT id, metric_id, definition_version, status, value, unit, source_kind, source_name, source_version, precision_digits, window_started_at, window_ended_at, reason_code, reason_message FROM v2_sample WHERE attempt_id = ? ORDER BY metric_id, id",
    )
    .bind(attempt_id)
    .fetch_all(&mut *connection)
    .await?;
    rows.into_iter()
        .map(|row| {
            let precision: i64 = row.try_get("precision_digits")?;
            let reason_code: Option<String> = row.try_get("reason_code")?;
            Ok(Sample {
                sample_id: row.try_get("id")?,
                metric_id: row.try_get("metric_id")?,
                definition_version: row.try_get("definition_version")?,
                status: decode(&row.try_get::<String, _>("status")?, "sample status")?,
                value: row.try_get("value")?,
                unit: decode(&row.try_get::<String, _>("unit")?, "sample unit")?,
                source: Source {
                    kind: decode(&row.try_get::<String, _>("source_kind")?, "source kind")?,
                    name: row.try_get("source_name")?,
                    version: row.try_get("source_version")?,
                },
                precision_digits: u8::try_from(precision)
                    .map_err(|_| MeasurementError::Validation("precision is out of range".into()))?,
                observed_window: Window {
                    started_at: row.try_get("window_started_at")?,
                    ended_at: row.try_get("window_ended_at")?,
                },
                reason: reason_code
                    .map(|code| {
                        Ok::<_, MeasurementError>(Reason {
                            code: decode(&code, "reason code")?,
                            message: row.try_get("reason_message")?,
                        })
                    })
                    .transpose()?,
            })
        })
        .collect()
}

async fn load_artifacts(
    connection: &mut SqliteConnection,
    attempt_id: &str,
) -> MeasurementResult<Vec<Artifact>> {
    let rows = sqlx::query(
        "SELECT id, kind, created_at, window_started_at, window_ended_at, visibility, media_type, storage_key, size_bytes, sha256, requests_json FROM v2_artifact WHERE attempt_id = ? ORDER BY id",
    )
    .bind(attempt_id)
    .fetch_all(&mut *connection)
    .await?;
    rows.into_iter()
        .map(|row| {
            let requests_json: Option<String> = row.try_get("requests_json")?;
            Ok(Artifact {
                artifact_id: row.try_get("id")?,
                kind: decode(&row.try_get::<String, _>("kind")?, "artifact kind")?,
                created_at: row.try_get("created_at")?,
                captured_window: Window {
                    started_at: row.try_get("window_started_at")?,
                    ended_at: row.try_get("window_ended_at")?,
                },
                visibility: decode(
                    &row.try_get::<String, _>("visibility")?,
                    "artifact visibility",
                )?,
                media_type: row.try_get("media_type")?,
                storage_key: row.try_get("storage_key")?,
                size_bytes: row
                    .try_get::<Option<i64>, _>("size_bytes")?
                    .map(|value| {
                        u64::try_from(value).map_err(|_| {
                            MeasurementError::Validation("artifact size is out of range".into())
                        })
                    })
                    .transpose()?,
                sha256: row.try_get("sha256")?,
                requests: requests_json
                    .map(|raw| serde_json::from_str(&raw).map_err(MeasurementError::from))
                    .transpose()?,
            })
        })
        .collect()
}

async fn load_events(
    connection: &mut SqliteConnection,
    attempt_id: &str,
) -> MeasurementResult<Vec<TimelineEvent>> {
    let rows = sqlx::query(
        "SELECT at_ms, kind, source_kind, source_name, source_version, detail, metric_ids_json FROM v2_attempt_event WHERE attempt_id = ? ORDER BY ordinal",
    )
    .bind(attempt_id)
    .fetch_all(&mut *connection)
    .await?;
    rows.into_iter()
        .map(|row| {
            let metric_ids_json: String = row.try_get("metric_ids_json")?;
            Ok(TimelineEvent {
                at_ms: row.try_get("at_ms")?,
                kind: decode(&row.try_get::<String, _>("kind")?, "timeline event kind")?,
                source: Source {
                    kind: decode(&row.try_get::<String, _>("source_kind")?, "event source")?,
                    name: row.try_get("source_name")?,
                    version: row.try_get("source_version")?,
                },
                detail: row.try_get("detail")?,
                metric_ids: serde_json::from_str(&metric_ids_json)?,
            })
        })
        .collect()
}

async fn load_attempts(
    connection: &mut SqliteConnection,
    item_id: &str,
) -> MeasurementResult<Vec<Attempt>> {
    let rows = sqlx::query(
        "SELECT id, sequence, kind, retry_of_attempt_id, status, validity, invalid_reasons_json, playback_json, started_at, finished_at, error_code, error_message FROM v2_attempt WHERE item_id = ? ORDER BY sequence",
    )
    .bind(item_id)
    .fetch_all(&mut *connection)
    .await?;
    let mut attempts = Vec::with_capacity(rows.len());
    for row in rows {
        let attempt_id: String = row.try_get("id")?;
        let invalid_reasons_json: String = row.try_get("invalid_reasons_json")?;
        let playback_json: Option<String> = row.try_get("playback_json")?;
        let error_code: Option<String> = row.try_get("error_code")?;
        let error_message: Option<String> = row.try_get("error_message")?;
        attempts.push(Attempt {
            samples: load_samples(&mut *connection, &attempt_id).await?,
            artifacts: load_artifacts(&mut *connection, &attempt_id).await?,
            events: load_events(&mut *connection, &attempt_id).await?,
            attempt_id,
            sequence: u32_value(row.try_get("sequence")?, "attempt sequence")?,
            kind: row.try_get("kind")?,
            retry_of_attempt_id: row.try_get("retry_of_attempt_id")?,
            status: decode(&row.try_get::<String, _>("status")?, "attempt status")?,
            validity: decode(&row.try_get::<String, _>("validity")?, "attempt validity")?,
            invalid_reasons: serde_json::from_str(&invalid_reasons_json)?,
            playback: playback_json
                .map(|raw| serde_json::from_str(&raw).map_err(MeasurementError::from))
                .transpose()?,
            started_at: row.try_get("started_at")?,
            finished_at: row.try_get("finished_at")?,
            error: error_code.map(|code| AttemptError {
                code,
                message: error_message.unwrap_or_default(),
            }),
        });
    }
    Ok(attempts)
}

async fn load_items(
    connection: &mut SqliteConnection,
    task_id: &str,
) -> MeasurementResult<Vec<Item>> {
    let rows = sqlx::query(
        "SELECT id, target, platform_key, repeat_index FROM v2_item WHERE task_id = ? ORDER BY target_index, repeat_index, id",
    )
    .bind(task_id)
    .fetch_all(&mut *connection)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let item_id: String = row.try_get("id")?;
        let attempts = load_attempts(&mut *connection, &item_id).await?;
        items.push(Item {
            item_id,
            target: row.try_get("target")?,
            platform: row.try_get("platform_key")?,
            repeat_index: u32_value(row.try_get("repeat_index")?, "repeat_index")?,
            latest_attempt_id: attempts.last().map(|attempt| attempt.attempt_id.clone()),
            attempts,
        });
    }
    Ok(items)
}

async fn load_task_results(
    connection: &mut SqliteConnection,
    task_id: &str,
) -> MeasurementResult<Option<TaskResults>> {
    let Some(mut task) = load_task_row(&mut *connection, task_id).await? else {
        return Ok(None);
    };
    let items = load_items(&mut *connection, task_id).await?;
    summarize_task(&mut task, &items)?;
    Ok(Some(TaskResults { task, items }))
}

fn placeholders(count: usize) -> String {
    std::iter::repeat("?").take(count).collect::<Vec<_>>().join(",")
}

pub async fn read_task_page(
    pool: &SqlitePool,
    user_id: &str,
    page: u32,
    page_size: u32,
) -> MeasurementResult<TaskPage> {
    if user_id.is_empty() || page == 0 || !(1..=100).contains(&page_size) {
        return Err(MeasurementError::Validation(
            "user_id, page and page_size are invalid".into(),
        ));
    }
    let mut transaction = pool.begin().await?;
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM v2_task WHERE user_id = ?")
        .bind(user_id)
        .fetch_one(&mut *transaction)
        .await?;
    let offset = i64::from(page - 1) * i64::from(page_size);
    let rows = sqlx::query(&format!(
        "{} WHERE user_id = ? ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?",
        TASK_SELECT_PREFIX
    ))
    .bind(user_id)
    .bind(i64::from(page_size))
    .bind(offset)
    .fetch_all(&mut *transaction)
    .await?;
    let mut tasks: Vec<Task> = rows.iter().map(task_from_row).collect::<Result<_, _>>()?;
    if tasks.is_empty() {
        transaction.commit().await?;
        return Ok(TaskPage {
            items: tasks,
            page,
            page_size,
            total: u32::try_from(total).map_err(|_| {
                MeasurementError::Validation("task total is out of range".into())
            })?,
        });
    }
    let task_ids: Vec<String> = tasks.iter().map(|task| task.task_id.clone()).collect();
    let marks = placeholders(task_ids.len());
    let item_sql = format!(
        "SELECT id, task_id FROM v2_item WHERE task_id IN ({marks}) ORDER BY task_id, target_index, repeat_index, id"
    );
    let mut item_query = sqlx::query(&item_sql);
    for task_id in &task_ids {
        item_query = item_query.bind(task_id);
    }
    let item_rows = item_query.fetch_all(&mut *transaction).await?;
    let mut items_by_task: HashMap<String, Vec<String>> = HashMap::new();
    for row in item_rows {
        items_by_task
            .entry(row.try_get("task_id")?)
            .or_default()
            .push(row.try_get("id")?);
    }
    let attempt_sql = format!(
        "SELECT i.task_id, a.item_id, a.status, a.validity, a.playback_json FROM v2_attempt a JOIN v2_item i ON i.id = a.item_id WHERE i.task_id IN ({marks}) AND a.sequence = (SELECT MAX(sequence) FROM v2_attempt WHERE item_id = a.item_id)"
    );
    let mut attempt_query = sqlx::query(&attempt_sql);
    for task_id in &task_ids {
        attempt_query = attempt_query.bind(task_id);
    }
    let attempt_rows = attempt_query.fetch_all(&mut *transaction).await?;
    let mut latest_by_item: HashMap<String, (AttemptStatus, super::model::Validity, Option<PlaybackState>)> =
        HashMap::new();
    for row in attempt_rows {
        let playback_json: Option<String> = row.try_get("playback_json")?;
        let playback = playback_json
            .map(|raw| serde_json::from_str::<Playback>(&raw))
            .transpose()?
            .map(|playback| playback.state);
        latest_by_item.insert(
            row.try_get("item_id")?,
            (
                decode(&row.try_get::<String, _>("status")?, "attempt status")?,
                decode(&row.try_get::<String, _>("validity")?, "attempt validity")?,
                playback,
            ),
        );
    }
    let sample_sql = format!(
        "SELECT a.item_id, s.metric_id, s.status FROM v2_sample s JOIN v2_attempt a ON a.id = s.attempt_id JOIN v2_item i ON i.id = a.item_id WHERE i.task_id IN ({marks}) AND a.sequence = (SELECT MAX(sequence) FROM v2_attempt WHERE item_id = a.item_id)"
    );
    let mut sample_query = sqlx::query(&sample_sql);
    for task_id in &task_ids {
        sample_query = sample_query.bind(task_id);
    }
    let sample_rows = sample_query.fetch_all(&mut *transaction).await?;
    let mut samples_by_item: HashMap<String, Vec<(String, super::model::SampleStatus)>> =
        HashMap::new();
    for row in sample_rows {
        samples_by_item
            .entry(row.try_get("item_id")?)
            .or_default()
            .push((
                row.try_get("metric_id")?,
                decode(&row.try_get::<String, _>("status")?, "sample status")?,
            ));
    }
    for task in &mut tasks {
        let states: Vec<FinalItemState> = items_by_task
            .get(&task.task_id)
            .into_iter()
            .flatten()
            .map(|item_id| {
                let latest = latest_by_item.get(item_id);
                FinalItemState {
                    latest_status: latest.map(|entry| entry.0),
                    validity: latest.map(|entry| entry.1),
                    playback: latest.and_then(|entry| entry.2),
                    sample_statuses: samples_by_item.get(item_id).cloned().unwrap_or_default(),
                }
            })
            .collect();
        summarize_task_states(task, &states)?;
    }
    transaction.commit().await?;
    Ok(TaskPage {
        items: tasks,
        page,
        page_size,
        total: u32::try_from(total)
            .map_err(|_| MeasurementError::Validation("task total is out of range".into()))?,
    })
}

pub async fn read_task_detail(pool: &SqlitePool, task_id: &str) -> MeasurementResult<TaskDetail> {
    let mut transaction = pool.begin().await?;
    let result = load_task_results(&mut transaction, task_id)
        .await?
        .ok_or_else(|| MeasurementError::NotFound(task_id.to_string()))?;
    transaction.commit().await?;
    let metric_definitions: Vec<MetricDefinition> = mode_definitions(result.task.task_type, result.task.mode)
        .into_iter()
        .filter(|metric| result.task.metric_ids.contains(&metric.metric_id))
        .cloned()
        .collect();
    let items = result
        .items
        .iter()
        .map(|item| TaskItemState {
            item_id: item.item_id.clone(),
            target: item.target.clone(),
            platform: item.platform.clone(),
            repeat_index: item.repeat_index,
            latest_attempt_id: item.latest_attempt_id.clone(),
            attempt_ids: item
                .attempts
                .iter()
                .map(|attempt| attempt.attempt_id.clone())
                .collect(),
        })
        .collect();
    Ok(TaskDetail {
        task: result.task,
        metric_definitions,
        items,
    })
}

fn result_definitions(result: &TaskResults) -> Vec<DefinitionRef> {
    result
        .task
        .metric_ids
        .iter()
        .filter_map(|metric_id| {
            definition(metric_id).map(|metric| DefinitionRef {
                metric_id: metric.metric_id.clone(),
                version: metric.version.clone(),
            })
        })
        .collect()
}

pub async fn read_task_results(
    pool: &SqlitePool,
    task_id: &str,
    generated_at: &str,
) -> MeasurementResult<ResultSet> {
    parse_timestamp(generated_at, "generated_at")?;
    let mut transaction = pool.begin().await?;
    let result = load_task_results(&mut transaction, task_id)
        .await?
        .ok_or_else(|| MeasurementError::NotFound(task_id.to_string()))?;
    transaction.commit().await?;
    let tasks = vec![result];
    let summary = summarize_results(&tasks);
    Ok(ResultSet {
        scope: "task".to_string(),
        scope_id: task_id.to_string(),
        generated_at: generated_at.to_string(),
        definitions: result_definitions(&tasks[0]),
        summary,
        tasks,
    })
}

pub async fn read_run_results(
    pool: &SqlitePool,
    run_id: &str,
    generated_at: &str,
) -> MeasurementResult<ResultSet> {
    parse_timestamp(generated_at, "generated_at")?;
    let mut transaction = pool.begin().await?;
    let task_ids: Vec<String> =
        sqlx::query_scalar("SELECT id FROM v2_task WHERE plan_run_id = ? ORDER BY created_at, id")
            .bind(run_id)
            .fetch_all(&mut *transaction)
            .await?;
    if task_ids.is_empty() {
        return Err(MeasurementError::NotFound(format!("run {run_id} results")));
    }
    let mut tasks = Vec::with_capacity(task_ids.len());
    let mut definitions = Vec::new();
    let mut seen_definitions = HashSet::new();
    for task_id in &task_ids {
        let result = load_task_results(&mut transaction, task_id)
            .await?
            .ok_or_else(|| MeasurementError::NotFound(task_id.clone()))?;
        for reference in result_definitions(&result) {
            if seen_definitions.insert((reference.metric_id.clone(), reference.version.clone())) {
                definitions.push(reference);
            }
        }
        tasks.push(result);
    }
    transaction.commit().await?;
    let summary = summarize_results(&tasks);
    Ok(ResultSet {
        scope: "run".to_string(),
        scope_id: run_id.to_string(),
        generated_at: generated_at.to_string(),
        definitions,
        summary,
        tasks,
    })
}

pub async fn save_attempt(
    pool: &SqlitePool,
    task_id: &str,
    item_id: &str,
    attempt: &Attempt,
) -> MeasurementResult<()> {
    parse_timestamp(&attempt.started_at, "attempt started_at")?;
    let mut transaction = pool.begin_with("BEGIN IMMEDIATE").await?;
    let task_row = sqlx::query(TASK_SELECT)
        .bind(task_id)
        .fetch_optional(&mut *transaction)
        .await?
        .ok_or_else(|| MeasurementError::NotFound(task_id.to_string()))?;
    let task = task_from_row(&task_row)?;
    if task.status != TaskStatus::Running {
        return Err(MeasurementError::Conflict(
            "attempt writes require a running task".into(),
        ));
    }
    let item_row = sqlx::query(
        "SELECT id, target, repeat_index FROM v2_item WHERE id = ? AND task_id = ?",
    )
    .bind(item_id)
    .bind(task_id)
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or_else(|| MeasurementError::NotFound(item_id.to_string()))?;
    let repeat_index: i64 = item_row.try_get("repeat_index")?;
    if repeat_index < 1 || repeat_index > i64::from(task.repeat_count) {
        return Err(MeasurementError::Validation(
            "stored item repeat_index is outside task repeat_count".into(),
        ));
    }
    let attempts: Vec<(String, i64, String, Option<String>, String, String)> = sqlx::query_as(
        "SELECT id, sequence, kind, retry_of_attempt_id, status, started_at FROM v2_attempt WHERE item_id = ? ORDER BY sequence",
    )
    .bind(item_id)
    .fetch_all(&mut *transaction)
    .await?;
    let existing = attempts
        .iter()
        .position(|stored| stored.0 == attempt.attempt_id);
    let inserting = existing.is_none();
    if let Some(index) = existing {
        let stored = &attempts[index];
        if stored.4 != "running" || attempt.status == AttemptStatus::Running {
            return Err(MeasurementError::Conflict(
                "attempt updates are limited to running to terminal transition".into(),
            ));
        }
        if stored.1 != i64::from(attempt.sequence)
            || stored.2 != attempt.kind
            || stored.3 != attempt.retry_of_attempt_id
            || stored.5 != attempt.started_at
        {
            return Err(MeasurementError::Conflict(
                "attempt identity fields are immutable".into(),
            ));
        }
    } else {
        if attempt.status == AttemptStatus::Running
            && (!attempt.samples.is_empty()
                || !attempt.artifacts.is_empty()
                || !attempt.events.is_empty())
        {
            return Err(MeasurementError::Validation(
                "running attempts must be persisted without child records".into(),
            ));
        }
        let next_sequence = attempts.len() as u32 + 1;
        if attempt.sequence != next_sequence || attempt.sequence > task.max_attempts {
            return Err(MeasurementError::Validation(
                "new attempt sequence does not append the item or exceeds max_attempts".into(),
            ));
        }
        if let Some(previous) = attempts.last() {
            if previous.4 == "running" {
                return Err(MeasurementError::Conflict(
                    "cannot append an attempt while the latest attempt is running".into(),
                ));
            }
            if attempt.retry_of_attempt_id.as_deref() != Some(previous.0.as_str()) {
                return Err(MeasurementError::Validation(
                    "retry must reference the latest terminal attempt".into(),
                ));
            }
        }
    }
    validate_attempt_record(attempt, &task)?;
    let attempt_status = enum_text(&attempt.status)?;
    let validity = enum_text(&attempt.validity)?;
    let invalid_reasons = serde_json::to_string(&attempt.invalid_reasons)?;
    let playback_json = attempt
        .playback
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    if inserting {
        sqlx::query(
            "INSERT INTO v2_attempt (id, item_id, sequence, kind, retry_of_attempt_id, status, validity, invalid_reasons_json, playback_json, started_at, finished_at, error_code, error_message) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&attempt.attempt_id)
        .bind(item_id)
        .bind(i64::from(attempt.sequence))
        .bind(&attempt.kind)
        .bind(&attempt.retry_of_attempt_id)
        .bind(&attempt_status)
        .bind(&validity)
        .bind(&invalid_reasons)
        .bind(&playback_json)
        .bind(&attempt.started_at)
        .bind(&attempt.finished_at)
        .bind(attempt.error.as_ref().map(|error| error.code.as_str()))
        .bind(attempt.error.as_ref().map(|error| error.message.as_str()))
        .execute(&mut *transaction)
        .await?;
        insert_event(
            &mut transaction,
            &attempt.started_at,
            "attempt.started",
            Some(task_id),
            Some(item_id),
            Some(&attempt.attempt_id),
            None,
            Some(&attempt_status),
            None,
        )
        .await?;
    } else {
        sqlx::query(
            "UPDATE v2_attempt SET status = ?, validity = ?, invalid_reasons_json = ?, playback_json = ?, finished_at = ?, error_code = ?, error_message = ? WHERE id = ?",
        )
        .bind(&attempt_status)
        .bind(&validity)
        .bind(&invalid_reasons)
        .bind(&playback_json)
        .bind(&attempt.finished_at)
        .bind(attempt.error.as_ref().map(|error| error.code.as_str()))
        .bind(attempt.error.as_ref().map(|error| error.message.as_str()))
        .bind(&attempt.attempt_id)
        .execute(&mut *transaction)
        .await?;
    }
    if attempt.status != AttemptStatus::Running {
        for sample in &attempt.samples {
            let source_kind = enum_text(&sample.source.kind)?;
            let reason = sample.reason.as_ref();
            sqlx::query(
                "INSERT INTO v2_sample (id, attempt_id, metric_id, definition_version, status, value, unit, source_kind, source_name, source_version, precision_digits, window_started_at, window_ended_at, reason_code, reason_message) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&sample.sample_id)
            .bind(&attempt.attempt_id)
            .bind(&sample.metric_id)
            .bind(&sample.definition_version)
            .bind(enum_text(&sample.status)?)
            .bind(sample.value)
            .bind(enum_text(&sample.unit)?)
            .bind(&source_kind)
            .bind(&sample.source.name)
            .bind(&sample.source.version)
            .bind(i64::from(sample.precision_digits))
            .bind(&sample.observed_window.started_at)
            .bind(&sample.observed_window.ended_at)
            .bind(
                reason
                    .map(|reason| enum_text(&reason.code))
                    .transpose()?,
            )
            .bind(reason.and_then(|reason| reason.message.as_deref()))
            .execute(&mut *transaction)
            .await?;
            insert_event(
                &mut transaction,
                &sample.observed_window.ended_at,
                "sample.recorded",
                Some(task_id),
                Some(item_id),
                Some(&attempt.attempt_id),
                Some(&sample.sample_id),
                Some(&enum_text(&sample.status)?),
                reason.map(|reason| enum_text(&reason.code)).transpose()?.as_deref(),
            )
            .await?;
        }
        for (ordinal, artifact) in attempt.artifacts.iter().enumerate() {
            let requests_json = artifact
                .requests
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?;
            sqlx::query(
                "INSERT INTO v2_artifact (id, attempt_id, kind, created_at, window_started_at, window_ended_at, visibility, media_type, storage_key, size_bytes, sha256, requests_json) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&artifact.artifact_id)
            .bind(&attempt.attempt_id)
            .bind(enum_text(&artifact.kind)?)
            .bind(&artifact.created_at)
            .bind(&artifact.captured_window.started_at)
            .bind(&artifact.captured_window.ended_at)
            .bind(enum_text(&artifact.visibility)?)
            .bind(&artifact.media_type)
            .bind(&artifact.storage_key)
            .bind(artifact.size_bytes.map(|value| value as i64))
            .bind(&artifact.sha256)
            .bind(requests_json)
            .execute(&mut *transaction)
            .await?;
            let _ = ordinal;
            insert_event(
                &mut transaction,
                &artifact.created_at,
                "artifact.recorded",
                Some(task_id),
                Some(item_id),
                Some(&attempt.attempt_id),
                None,
                Some(&enum_text(&artifact.kind)?),
                None,
            )
            .await?;
        }
        for event in &attempt.events {
            let source_kind = enum_text(&event.source.kind)?;
            let metric_ids = serde_json::to_string(&event.metric_ids)?;
            let at = chrono::DateTime::parse_from_rfc3339(&attempt.started_at)
                .map_err(|_| MeasurementError::Validation("attempt start is invalid".into()))?
                + chrono::Duration::milliseconds(event.at_ms.round() as i64);
            let occurred_at = at
                .with_timezone(&chrono::Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
            sqlx::query(
                "INSERT INTO v2_attempt_event (attempt_id, ordinal, at_ms, kind, source_kind, source_name, source_version, detail, metric_ids_json) SELECT ?, (SELECT COUNT(*) FROM v2_attempt_event WHERE attempt_id = ?), ?, ?, ?, ?, ?, ?, ?",
            )
            .bind(&attempt.attempt_id)
            .bind(&attempt.attempt_id)
            .bind(event.at_ms)
            .bind(enum_text(&event.kind)?)
            .bind(&source_kind)
            .bind(&event.source.name)
            .bind(&event.source.version)
            .bind(&event.detail)
            .bind(metric_ids)
            .execute(&mut *transaction)
            .await?;
            let _ = occurred_at;
        }
        insert_event(
            &mut transaction,
            attempt.finished_at.as_deref().unwrap_or(&attempt.started_at),
            "attempt.finished",
            Some(task_id),
            Some(item_id),
            Some(&attempt.attempt_id),
            None,
            Some(&attempt_status),
            attempt.error.as_ref().map(|error| error.code.as_str()),
        )
        .await?;
    }
    transaction.commit().await?;
    Ok(())
}

async fn cancel_running_attempts(
    transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    task: &Task,
    task_id: &str,
    now: &str,
) -> MeasurementResult<()> {
    let now_time = parse_timestamp(now, "cancel timestamp")?;
    let rows = sqlx::query(
        "SELECT a.id, a.item_id, a.started_at, a.playback_json FROM v2_attempt a JOIN v2_item i ON i.id = a.item_id WHERE i.task_id = ? AND a.status = 'running' ORDER BY a.id",
    )
    .bind(task_id)
    .fetch_all(&mut **transaction)
    .await?;
    for row in rows {
        let attempt_id: String = row.try_get("id")?;
        let item_id: String = row.try_get("item_id")?;
        let started_at: String = row.try_get("started_at")?;
        let started = parse_timestamp(&started_at, "attempt started_at")?;
        if now_time < started {
            return Err(MeasurementError::Validation(
                "task cancellation precedes a running attempt".into(),
            ));
        }
        let at_ms = (now_time - started).num_milliseconds() as f64;
        let playback_json = if task.task_type == TaskType::Video {
            let existing: Option<String> = row.try_get("playback_json")?;
            let mut playback = existing
                .map(|raw| serde_json::from_str::<Playback>(&raw))
                .transpose()?
                .unwrap_or(Playback {
                    state: PlaybackState::NotStarted,
                    play_success: false,
                    ended: false,
                    canceled: true,
                    startup_evidence: None,
                });
            playback.canceled = true;
            playback.ended = false;
            Some(serde_json::to_string(&playback)?)
        } else {
            None
        };
        let updated = sqlx::query(
            "UPDATE v2_attempt SET status = 'cancelled', validity = 'invalid', invalid_reasons_json = '[\"canceled_partial\"]', playback_json = ?, finished_at = ?, error_code = 'canceled_by_user', error_message = ? WHERE id = ? AND status = 'running'",
        )
        .bind(&playback_json)
        .bind(now)
        .bind("task cancelled")
        .bind(&attempt_id)
        .execute(&mut **transaction)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(MeasurementError::Conflict(
                "running attempt changed during cancellation".into(),
            ));
        }
        for metric_id in &task.metric_ids {
            let exists: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM v2_sample WHERE attempt_id = ? AND metric_id = ?",
            )
            .bind(&attempt_id)
            .bind(metric_id)
            .fetch_one(&mut **transaction)
            .await?;
            if exists > 0 {
                continue;
            }
            let metric = definition(metric_id).ok_or_else(|| {
                MeasurementError::Validation(format!("unknown task metric {metric_id}"))
            })?;
            let sample_id = ids::sample_id();
            sqlx::query(
                "INSERT INTO v2_sample (id, attempt_id, metric_id, definition_version, status, value, unit, source_kind, source_name, source_version, precision_digits, window_started_at, window_ended_at, reason_code, reason_message) VALUES (?, ?, ?, ?, 'not_collected', NULL, ?, ?, 'measurement.cancel', NULL, ?, ?, ?, 'canceled_partial', 'task cancelled')",
            )
            .bind(&sample_id)
            .bind(&attempt_id)
            .bind(&metric.metric_id)
            .bind(&metric.version)
            .bind(enum_text(&metric.unit)?)
            .bind(enum_text(&metric.source_kind)?)
            .bind(i64::from(metric.precision_digits))
            .bind(&started_at)
            .bind(now)
            .execute(&mut **transaction)
            .await?;
            insert_event(
                transaction,
                now,
                "sample.recorded",
                Some(task_id),
                Some(&item_id),
                Some(&attempt_id),
                Some(&sample_id),
                Some("not_collected"),
                Some("canceled_partial"),
            )
            .await?;
        }
        sqlx::query(
            "INSERT INTO v2_attempt_event (attempt_id, ordinal, at_ms, kind, source_kind, source_name, source_version, detail, metric_ids_json) SELECT ?, (SELECT COUNT(*) FROM v2_attempt_event WHERE attempt_id = ?), ?, 'canceled', 'derived', 'measurement.cancel', NULL, 'task cancelled', '[]'",
        )
        .bind(&attempt_id)
        .bind(&attempt_id)
        .bind(at_ms)
        .execute(&mut **transaction)
        .await?;
        insert_event(
            transaction,
            now,
            "attempt.finished",
            Some(task_id),
            Some(&item_id),
            Some(&attempt_id),
            None,
            Some("cancelled"),
            Some("canceled_by_user"),
        )
        .await?;
    }
    Ok(())
}

pub async fn set_task_status(
    pool: &SqlitePool,
    task_id: &str,
    status: TaskStatus,
    now: &str,
) -> MeasurementResult<TaskDetail> {
    parse_timestamp(now, "task status timestamp")?;
    let mut transaction = pool.begin_with("BEGIN IMMEDIATE").await?;
    let task_row = sqlx::query(TASK_SELECT)
        .bind(task_id)
        .fetch_optional(&mut *transaction)
        .await?
        .ok_or_else(|| MeasurementError::NotFound(task_id.to_string()))?;
    let task = task_from_row(&task_row)?;
    let old = task.status;
    if old == status {
        transaction.commit().await?;
        return read_task_detail(pool, task_id).await;
    }
    let terminal = matches!(
        status,
        TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Cancelled
    );
    let allowed = match old {
        TaskStatus::Queued => matches!(
            status,
            TaskStatus::Running | TaskStatus::Failed | TaskStatus::Cancelled
        ),
        TaskStatus::Running => terminal,
        _ => false,
    };
    if !allowed {
        return Err(MeasurementError::Conflict(format!(
            "task status cannot change from {:?} to {:?}",
            old, status
        )));
    }
    let incomplete_items: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM v2_item i WHERE i.task_id = ? AND NOT EXISTS (SELECT 1 FROM v2_attempt a WHERE a.item_id = i.id AND a.sequence = (SELECT MAX(sequence) FROM v2_attempt WHERE item_id = i.id) AND a.status <> 'running')",
    )
    .bind(task_id)
    .fetch_one(&mut *transaction)
    .await?;
    let running_items: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM v2_item i WHERE i.task_id = ? AND EXISTS (SELECT 1 FROM v2_attempt a WHERE a.item_id = i.id AND a.sequence = (SELECT MAX(sequence) FROM v2_attempt WHERE item_id = i.id) AND a.status = 'running')",
    )
    .bind(task_id)
    .fetch_one(&mut *transaction)
    .await?;
    if status == TaskStatus::Completed && incomplete_items > 0 {
        return Err(MeasurementError::Conflict(
            "completed task requires a terminal attempt for every item".into(),
        ));
    }
    if status != TaskStatus::Cancelled && running_items > 0 {
        return Err(MeasurementError::Conflict(
            "terminal task cannot retain a running attempt".into(),
        ));
    }
    if status == TaskStatus::Cancelled {
        cancel_running_attempts(&mut transaction, &task, task_id, now).await?;
    }
    let status_text = enum_text(&status)?;
    let updated = sqlx::query(
        "UPDATE v2_task SET status = ?, started_at = CASE WHEN ? = 'running' THEN COALESCE(started_at, ?) ELSE started_at END, finished_at = CASE WHEN ? THEN ? ELSE finished_at END WHERE id = ? AND status = ?",
    )
    .bind(&status_text)
    .bind(&status_text)
    .bind(now)
    .bind(terminal)
    .bind(now)
    .bind(task_id)
    .bind(enum_text(&old)?)
    .execute(&mut *transaction)
    .await?;
    if updated.rows_affected() != 1 {
        return Err(MeasurementError::Conflict(
            "task status changed during transition".into(),
        ));
    }
    if status == TaskStatus::Running {
        insert_event(
            &mut transaction,
            now,
            "task.started",
            Some(task_id),
            None,
            None,
            None,
            Some(&status_text),
            None,
        )
        .await?;
    }
    if terminal {
        insert_event(
            &mut transaction,
            now,
            "task.finished",
            Some(task_id),
            None,
            None,
            None,
            Some(&status_text),
            None,
        )
        .await?;
    }
    transaction.commit().await?;
    read_task_detail(pool, task_id).await
}

pub async fn set_item_platform(
    pool: &SqlitePool,
    task_id: &str,
    item_id: &str,
    platform: Option<&str>,
) -> MeasurementResult<TaskDetail> {
    let mut transaction = pool.begin_with("BEGIN IMMEDIATE").await?;
    let task = load_task_row(&mut transaction, task_id)
        .await?
        .ok_or_else(|| MeasurementError::NotFound(task_id.to_string()))?;
    if matches!(
        task.status,
        TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Cancelled
    ) {
        return Err(MeasurementError::Conflict(
            "terminal task platform metadata is immutable".into(),
        ));
    }
    if platform.is_some_and(|value| value.trim().is_empty()) {
        return Err(MeasurementError::Validation(
            "platform must not be empty".into(),
        ));
    }
    if task.task_type == TaskType::Video && platform.is_none() {
        return Err(MeasurementError::Validation(
            "video item requires a platform key; use unknown when unresolved".into(),
        ));
    }
    if task.task_type != TaskType::Video && platform.is_some() {
        return Err(MeasurementError::Validation(
            "platform is only valid for video items".into(),
        ));
    }
    let changed = sqlx::query("UPDATE v2_item SET platform_key = ? WHERE id = ? AND task_id = ?")
        .bind(platform)
        .bind(item_id)
        .bind(task_id)
        .execute(&mut *transaction)
        .await?;
    if changed.rows_affected() == 0 {
        return Err(MeasurementError::NotFound(item_id.to_string()));
    }
    transaction.commit().await?;
    read_task_detail(pool, task_id).await
}

pub async fn read_legacy_task(
    pool: &SqlitePool,
    user_id: &str,
    legacy_task_id: &str,
) -> MeasurementResult<Option<LegacyTask>> {
    let legacy_table: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'test_task'",
    )
    .fetch_one(pool)
    .await?;
    if legacy_table == 0 {
        return Ok(None);
    }
    let row = sqlx::query(
        "SELECT s.legacy_task_id, s.task_type, s.status, s.config_raw, s.created_at, s.started_at, s.finished_at, s.result_kind, s.result_rows_json, s.logs_json FROM v2_legacy_task_snapshot s JOIN test_task t ON t.id = s.legacy_task_id WHERE s.legacy_task_id = ? AND t.user_id = ?",
    )
    .bind(legacy_task_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let config_raw: String = row.try_get("config_raw")?;
    let config = serde_json::from_str(&config_raw).unwrap_or_else(|_| json!({"raw": config_raw}));
    let result_kind: Option<String> = row.try_get("result_kind")?;
    let result_rows_json: String = row.try_get("result_rows_json")?;
    let logs_json: String = row.try_get("logs_json")?;
    let result = result_kind
        .map(|kind| {
            let rows: Vec<serde_json::Value> = serde_json::from_str(&result_rows_json)?;
            Ok::<_, MeasurementError>(LegacyResult { kind, rows })
        })
        .transpose()?;
    let logs: Vec<LegacyLog> = serde_json::from_str(&logs_json)?;
    let repeat_count = config
        .get("repeat_count")
        .and_then(serde_json::Value::as_u64)
        .and_then(|value| u32::try_from(value).ok());
    Ok(Some(LegacyTask {
        legacy_task_id: row.try_get("legacy_task_id")?,
        task_type: decode(&row.try_get::<String, _>("task_type")?, "legacy task_type")?,
        status: row.try_get("status")?,
        created_at: row.try_get("created_at")?,
        started_at: row.try_get("started_at")?,
        finished_at: row.try_get("finished_at")?,
        config,
        result,
        logs,
        read_only: true,
        semantics: LegacySemantics {
            aggregation: "legacy_preaggregated".to_string(),
            repeat_count,
            retry_visible: false,
        },
    }))
}
