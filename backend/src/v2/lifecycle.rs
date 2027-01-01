use std::collections::HashSet;
use std::sync::Arc;

use serde::Serialize;
use serde_json::json;
use sqlx::{Row, Sqlite, SqlitePool, Transaction};

use crate::measurement::catalog::definition;
use crate::measurement::ids;
use crate::measurement::model::{CreateTaskRequest, RetryTaskRequest, TaskDetail, TaskStatus};
use crate::measurement::repository::{
    create_task as create_measurement_task, read_task_detail, set_task_status,
};

use super::error::{ApiError, ErrorCode};
use super::executor::TaskExecutor;
use super::queries::ensure_task_owned;

pub async fn create_task(
    pool: &SqlitePool,
    executor: Option<&Arc<dyn TaskExecutor>>,
    user_id: &str,
    request: &CreateTaskRequest,
    now: &str,
) -> Result<TaskDetail, ApiError> {
    let detail = create_measurement_task(pool, user_id, request, now)
        .await
        .map_err(ApiError::from)?;
    if let Some(executor) = executor {
        if let Err(error) = executor.submit_task(&detail.task.task_id).await {
            let _ = set_task_status(pool, &detail.task.task_id, TaskStatus::Failed, now).await;
            return Err(ApiError::unavailable(format!(
                "task dispatch failed: {error}"
            )));
        }
    }
    Ok(detail)
}

struct ItemLatest {
    item_id: String,
    attempt_id: Option<String>,
    sequence: Option<i64>,
    status: Option<String>,
    validity: Option<String>,
    playback_json: Option<String>,
    collection_failed: bool,
}

struct TaskLifecycleRow {
    status: String,
    max_attempts: i64,
    metric_ids_json: String,
    task_type: String,
}

async fn load_task_lifecycle(
    transaction: &mut Transaction<'_, Sqlite>,
    task_id: &str,
    user_id: &str,
) -> Result<TaskLifecycleRow, ApiError> {
    let row = sqlx::query(
        "SELECT status, max_attempts, metric_ids_json, task_type FROM v2_task WHERE id = ? AND user_id = ?",
    )
    .bind(task_id)
    .bind(user_id)
    .fetch_optional(&mut **transaction)
    .await
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::not_found(format!("task {task_id} not found")))?;
    Ok(TaskLifecycleRow {
        status: row.try_get("status").map_err(ApiError::from)?,
        max_attempts: row.try_get("max_attempts").map_err(ApiError::from)?,
        metric_ids_json: row.try_get("metric_ids_json").map_err(ApiError::from)?,
        task_type: row.try_get("task_type").map_err(ApiError::from)?,
    })
}

async fn load_item_latest(
    transaction: &mut Transaction<'_, Sqlite>,
    task_id: &str,
) -> Result<Vec<ItemLatest>, ApiError> {
    let rows = sqlx::query(
        "SELECT i.id AS item_id, a.id AS attempt_id, a.sequence AS sequence, a.status AS status, a.validity AS validity, a.playback_json AS playback_json, EXISTS(SELECT 1 FROM v2_sample s WHERE s.attempt_id = a.id AND s.status = 'collection_failed') AS collection_failed FROM v2_item i LEFT JOIN v2_attempt a ON a.id = (SELECT id FROM v2_attempt WHERE item_id = i.id ORDER BY sequence DESC LIMIT 1) WHERE i.task_id = ? ORDER BY i.target_index, i.repeat_index, i.id",
    )
    .bind(task_id)
    .fetch_all(&mut **transaction)
    .await
    .map_err(ApiError::from)?;
    rows.into_iter()
        .map(|row| {
            Ok(ItemLatest {
                item_id: row.try_get("item_id").map_err(ApiError::from)?,
                attempt_id: row.try_get("attempt_id").map_err(ApiError::from)?,
                sequence: row.try_get("sequence").map_err(ApiError::from)?,
                status: row.try_get("status").map_err(ApiError::from)?,
                validity: row.try_get("validity").map_err(ApiError::from)?,
                playback_json: row.try_get("playback_json").map_err(ApiError::from)?,
                collection_failed: row
                    .try_get::<i64, _>("collection_failed")
                    .map_err(ApiError::from)?
                    != 0,
            })
        })
        .collect()
}

fn terminal_attempt_status(status: Option<&str>) -> bool {
    matches!(
        status,
        Some("completed") | Some("failed") | Some("cancelled")
    )
}

fn business_failure(item: &ItemLatest) -> bool {
    if matches!(item.status.as_deref(), Some("failed") | Some("cancelled")) {
        return true;
    }
    if item.status.as_deref() != Some("completed") {
        return false;
    }
    if item.validity.as_deref() == Some("invalid") || item.collection_failed {
        return true;
    }
    item.playback_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
        .and_then(|value| {
            value
                .get("state")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        })
        .is_some_and(|state| state == "failed")
}

fn select_retry_items(
    items: &[ItemLatest],
    request: &RetryTaskRequest,
) -> Result<Vec<String>, ApiError> {
    if request.item_ids.is_empty() {
        let selected: Vec<String> = items
            .iter()
            .filter(|item| business_failure(item))
            .map(|item| item.item_id.clone())
            .collect();
        if selected.is_empty() {
            return Err(ApiError::conflict("no item has a retryable latest attempt"));
        }
        return Ok(selected);
    }
    let mut seen = HashSet::new();
    let mut selected = Vec::with_capacity(request.item_ids.len());
    for item_id in &request.item_ids {
        if !seen.insert(item_id.as_str()) {
            return Err(ApiError::invalid_request(format!(
                "item_id {item_id} is duplicated"
            )));
        }
        let item = items
            .iter()
            .find(|item| &item.item_id == item_id)
            .ok_or_else(|| {
                ApiError::invalid_request(format!("item {item_id} does not belong to the task"))
            })?;
        if item.attempt_id.is_none() {
            return Err(ApiError::conflict(format!(
                "item {item_id} has no attempt to retry"
            )));
        }
        if !terminal_attempt_status(item.status.as_deref()) {
            return Err(ApiError::conflict(format!(
                "item {item_id} latest attempt is not terminal"
            )));
        }
        selected.push(item.item_id.clone());
    }
    Ok(selected)
}

async fn insert_attempt_event(
    transaction: &mut Transaction<'_, Sqlite>,
    task_id: &str,
    item_id: &str,
    attempt_id: &str,
    occurred_at: &str,
    payload: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO v2_event (occurred_at, event_type, task_id, plan_id, plan_run_id, item_id, attempt_id, sample_id, payload_json) SELECT ?, 'attempt.started', id, plan_id, plan_run_id, ?, ?, NULL, ? FROM v2_task WHERE id = ?",
    )
    .bind(occurred_at)
    .bind(item_id)
    .bind(attempt_id)
    .bind(payload)
    .bind(task_id)
    .execute(&mut **transaction)
    .await
    .map_err(ApiError::from)?;
    Ok(())
}

async fn insert_task_started_event(
    transaction: &mut Transaction<'_, Sqlite>,
    task_id: &str,
    occurred_at: &str,
    payload: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO v2_event (occurred_at, event_type, task_id, plan_id, plan_run_id, item_id, attempt_id, sample_id, payload_json) SELECT ?, 'task.started', id, plan_id, plan_run_id, NULL, NULL, NULL, ? FROM v2_task WHERE id = ?",
    )
    .bind(occurred_at)
    .bind(payload)
    .bind(task_id)
    .execute(&mut **transaction)
    .await
    .map_err(ApiError::from)?;
    Ok(())
}

fn enum_text<T: serde::Serialize>(value: &T) -> Result<String, ApiError> {
    let serialized =
        serde_json::to_string(value).map_err(|error| ApiError::internal(error.to_string()))?;
    Ok(serialized.trim_matches('"').to_string())
}

async fn retry_dispatch_failed(
    pool: &SqlitePool,
    task_id: &str,
    new_attempt_ids: &[String],
    previous: &TaskLifecycleRow,
    now: &str,
    message: &str,
) -> Result<(), ApiError> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::from)?;
    let metric_ids: Vec<String> = serde_json::from_str(&previous.metric_ids_json)
        .map_err(|error| ApiError::internal(error.to_string()))?;
    for attempt_id in new_attempt_ids {
        let row = sqlx::query(
            "SELECT a.status, a.started_at, a.item_id FROM v2_attempt a JOIN v2_item i ON i.id = a.item_id WHERE a.id = ? AND i.task_id = ?",
        )
        .bind(attempt_id)
        .bind(task_id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(ApiError::from)?;
        let Some(row) = row else {
            continue;
        };
        let status: String = row.try_get("status").map_err(ApiError::from)?;
        if status != "running" {
            continue;
        }
        let started_at: String = row.try_get("started_at").map_err(ApiError::from)?;
        let item_id: String = row.try_get("item_id").map_err(ApiError::from)?;
        sqlx::query(
            "UPDATE v2_attempt SET status = 'failed', finished_at = ?, error_code = 'executor_unavailable', error_message = ? WHERE id = ? AND status = 'running'",
        )
        .bind(now)
        .bind(message)
        .bind(attempt_id)
        .execute(&mut *transaction)
        .await
        .map_err(ApiError::from)?;
        for metric_id in &metric_ids {
            let Some(metric) = definition(metric_id) else {
                continue;
            };
            let sample_id = ids::sample_id();
            let status_text = enum_text(&crate::measurement::model::SampleStatus::NotCollected)?;
            let unit = enum_text(&metric.unit)?;
            let source_kind = enum_text(&metric.source_kind)?;
            let reason_text =
                enum_text(&crate::measurement::model::ReasonCode::CollectorNotScheduled)?;
            sqlx::query(
                "INSERT OR IGNORE INTO v2_sample (id, attempt_id, metric_id, definition_version, status, value, unit, source_kind, source_name, source_version, precision_digits, window_started_at, window_ended_at, reason_code, reason_message) VALUES (?, ?, ?, ?, ?, NULL, ?, ?, 'v2.executor', NULL, ?, ?, ?, ?, ?)",
            )
            .bind(&sample_id)
            .bind(attempt_id)
            .bind(&metric.metric_id)
            .bind(&metric.version)
            .bind(&status_text)
            .bind(&unit)
            .bind(&source_kind)
            .bind(i64::from(metric.precision_digits))
            .bind(&started_at)
            .bind(now)
            .bind(&reason_text)
            .bind(message)
            .execute(&mut *transaction)
            .await
            .map_err(ApiError::from)?;
            let payload = json!({"status": status_text, "error_code": reason_text}).to_string();
            sqlx::query(
                "INSERT INTO v2_event (occurred_at, event_type, task_id, plan_id, plan_run_id, item_id, attempt_id, sample_id, payload_json) SELECT ?, 'sample.recorded', id, plan_id, plan_run_id, ?, ?, ?, ? FROM v2_task WHERE id = ?",
            )
            .bind(now)
            .bind(&item_id)
            .bind(attempt_id)
            .bind(&sample_id)
            .bind(payload)
            .bind(task_id)
            .execute(&mut *transaction)
            .await
            .map_err(ApiError::from)?;
        }
        let payload = json!({"status": "failed", "error_code": "executor_unavailable"}).to_string();
        sqlx::query(
            "INSERT INTO v2_event (occurred_at, event_type, task_id, plan_id, plan_run_id, item_id, attempt_id, sample_id, payload_json) SELECT ?, 'attempt.finished', id, plan_id, plan_run_id, ?, ?, NULL, ? FROM v2_task WHERE id = ?",
        )
        .bind(now)
        .bind(&item_id)
        .bind(attempt_id)
        .bind(payload)
        .bind(task_id)
        .execute(&mut *transaction)
        .await
        .map_err(ApiError::from)?;
    }
    transaction.commit().await.map_err(ApiError::from)?;
    Ok(())
}

pub async fn retry_task(
    pool: &SqlitePool,
    executor: Option<&Arc<dyn TaskExecutor>>,
    user_id: &str,
    task_id: &str,
    request: &RetryTaskRequest,
    now: &str,
) -> Result<TaskDetail, ApiError> {
    ensure_task_owned(pool, user_id, task_id).await?;
    let Some(executor) = executor else {
        return Err(ApiError::unavailable(
            "retry executor is not configured; no task state was changed",
        ));
    };

    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::from)?;
    let previous = load_task_lifecycle(&mut transaction, task_id, user_id).await?;
    let items = load_item_latest(&mut transaction, task_id).await?;
    let selected_item_ids = select_retry_items(&items, request)?;
    let max_attempts = previous.max_attempts;
    let mut new_attempt_ids = Vec::with_capacity(selected_item_ids.len());
    let payload = json!({"status": "running", "error_code": null}).to_string();
    let retry_playback = (previous.task_type == "video").then(|| {
        json!({
            "state": "not_started",
            "play_success": false,
            "ended": false,
            "canceled": false,
            "startup_evidence": null,
        })
        .to_string()
    });
    for item_id in &selected_item_ids {
        let item = items
            .iter()
            .find(|item| &item.item_id == item_id)
            .expect("selected retry item exists");
        let sequence = item.sequence.unwrap_or(0) + 1;
        if sequence > max_attempts {
            return Err(ApiError::conflict(format!(
                "item {item_id} has exhausted max_attempts"
            )));
        }
        let attempt_id = ids::attempt_id();
        sqlx::query(
            "INSERT INTO v2_attempt (id, item_id, sequence, kind, retry_of_attempt_id, status, validity, invalid_reasons_json, playback_json, started_at, finished_at, error_code, error_message) VALUES (?, ?, ?, 'retry', ?, 'running', 'valid', '[]', ?, ?, NULL, NULL, NULL)",
        )
        .bind(&attempt_id)
        .bind(item_id)
        .bind(sequence)
        .bind(item.attempt_id.as_deref())
        .bind(retry_playback.as_deref())
        .bind(now)
        .execute(&mut *transaction)
        .await
        .map_err(ApiError::from)?;
        insert_attempt_event(
            &mut transaction,
            task_id,
            item_id,
            &attempt_id,
            now,
            &payload,
        )
        .await?;
        new_attempt_ids.push(attempt_id);
    }
    sqlx::query(
        "UPDATE v2_task SET status = 'running', started_at = COALESCE(started_at, ?), finished_at = NULL WHERE id = ?",
    )
    .bind(now)
    .bind(task_id)
    .execute(&mut *transaction)
    .await
    .map_err(ApiError::from)?;
    if previous.status != "running" {
        insert_task_started_event(&mut transaction, task_id, now, &payload).await?;
    }
    transaction.commit().await.map_err(ApiError::from)?;

    if let Err(error) = executor.retry_items(task_id, &selected_item_ids).await {
        retry_dispatch_failed(
            pool,
            task_id,
            &new_attempt_ids,
            &previous,
            now,
            &error.message,
        )
        .await?;
        return Err(ApiError::unavailable(format!(
            "retry dispatch failed: {error}"
        )));
    }
    read_task_detail(pool, task_id)
        .await
        .map_err(ApiError::from)
}

pub async fn delete_task(pool: &SqlitePool, user_id: &str, task_id: &str) -> Result<(), ApiError> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::from)?;
    let status: Option<String> =
        sqlx::query_scalar("SELECT status FROM v2_task WHERE id = ? AND user_id = ?")
            .bind(task_id)
            .bind(user_id)
            .fetch_optional(&mut *transaction)
            .await
            .map_err(ApiError::from)?;
    let Some(status) = status else {
        return Err(ApiError::not_found(format!("task {task_id} not found")));
    };
    if !matches!(status.as_str(), "completed" | "failed" | "cancelled") {
        return Err(ApiError::conflict(
            "任务仍在排队或执行，请先取消并等待结束后再删除。",
        ));
    }
    delete_task_records(&mut transaction, user_id, task_id).await?;
    transaction.commit().await.map_err(ApiError::from)?;
    Ok(())
}

const MAX_BULK_DELETE_TASKS: usize = 100;

#[derive(Debug, Serialize)]
pub struct BulkDeleteFailure {
    pub task_id: String,
    pub code: ErrorCode,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct BulkDeleteResult {
    pub deleted_task_ids: Vec<String>,
    pub failed: Vec<BulkDeleteFailure>,
}

pub async fn delete_tasks(
    pool: &SqlitePool,
    user_id: &str,
    task_ids: &[String],
) -> Result<BulkDeleteResult, ApiError> {
    if task_ids.is_empty() {
        return Err(ApiError::invalid_request(
            "task_ids must contain at least one task",
        ));
    }
    if task_ids.len() > MAX_BULK_DELETE_TASKS {
        return Err(ApiError::invalid_request(format!(
            "task_ids must contain at most {MAX_BULK_DELETE_TASKS} tasks"
        )));
    }
    let mut seen = HashSet::new();
    let mut unique = Vec::with_capacity(task_ids.len());
    for task_id in task_ids {
        if task_id.trim().is_empty() {
            return Err(ApiError::invalid_request(
                "task_ids must not contain empty values",
            ));
        }
        if seen.insert(task_id.as_str()) {
            unique.push(task_id.as_str());
        }
    }

    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::from)?;
    let mut deleted_task_ids = Vec::new();
    let mut failed = Vec::new();
    for task_id in unique {
        let status: Option<String> =
            sqlx::query_scalar("SELECT status FROM v2_task WHERE id = ? AND user_id = ?")
                .bind(task_id)
                .bind(user_id)
                .fetch_optional(&mut *transaction)
                .await
                .map_err(ApiError::from)?;
        match status {
            None => failed.push(BulkDeleteFailure {
                task_id: task_id.to_string(),
                code: ErrorCode::NotFound,
                message: format!("task {task_id} not found"),
            }),
            Some(status) if !matches!(status.as_str(), "completed" | "failed" | "cancelled") => {
                failed.push(BulkDeleteFailure {
                    task_id: task_id.to_string(),
                    code: ErrorCode::Conflict,
                    message: "任务仍在排队或执行，请先取消并等待结束后再删除。".to_string(),
                });
            }
            Some(_) => {
                delete_task_records(&mut transaction, user_id, task_id).await?;
                deleted_task_ids.push(task_id.to_string());
            }
        }
    }
    transaction.commit().await.map_err(ApiError::from)?;
    Ok(BulkDeleteResult {
        deleted_task_ids,
        failed,
    })
}

pub(crate) async fn delete_task_records(
    transaction: &mut Transaction<'_, Sqlite>,
    user_id: &str,
    task_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "DELETE FROM v2_event WHERE task_id = ? OR item_id IN (SELECT id FROM v2_item WHERE task_id = ?) OR attempt_id IN (SELECT a.id FROM v2_attempt a JOIN v2_item i ON i.id = a.item_id WHERE i.task_id = ?)",
    )
    .bind(task_id)
    .bind(task_id)
    .bind(task_id)
    .execute(&mut **transaction)
    .await
    .map_err(ApiError::from)?;
    for table in ["v2_sample", "v2_artifact", "v2_attempt_event"] {
        let sql = format!(
            "DELETE FROM {table} WHERE attempt_id IN (SELECT a.id FROM v2_attempt a JOIN v2_item i ON i.id = a.item_id WHERE i.task_id = ?)"
        );
        sqlx::query(&sql)
            .bind(task_id)
            .execute(&mut **transaction)
            .await
            .map_err(ApiError::from)?;
    }
    let attempt_ids: Vec<String> = sqlx::query_scalar(
        "SELECT a.id FROM v2_attempt a JOIN v2_item i ON i.id = a.item_id WHERE i.task_id = ? ORDER BY a.sequence DESC",
    )
    .bind(task_id)
    .fetch_all(&mut **transaction)
    .await
    .map_err(ApiError::from)?;
    for attempt_id in attempt_ids {
        sqlx::query("DELETE FROM v2_attempt WHERE id = ?")
            .bind(attempt_id)
            .execute(&mut **transaction)
            .await
            .map_err(ApiError::from)?;
    }
    sqlx::query("DELETE FROM v2_item WHERE task_id = ?")
        .bind(task_id)
        .execute(&mut **transaction)
        .await
        .map_err(ApiError::from)?;
    sqlx::query("DELETE FROM v2_task WHERE id = ? AND user_id = ?")
        .bind(task_id)
        .bind(user_id)
        .execute(&mut **transaction)
        .await
        .map_err(ApiError::from)?;
    Ok(())
}

pub async fn cancel_task(
    pool: &SqlitePool,
    executor: Option<&Arc<dyn TaskExecutor>>,
    user_id: &str,
    task_id: &str,
    now: &str,
) -> Result<TaskDetail, ApiError> {
    ensure_task_owned(pool, user_id, task_id).await?;
    let status: String =
        sqlx::query_scalar("SELECT status FROM v2_task WHERE id = ? AND user_id = ?")
            .bind(task_id)
            .bind(user_id)
            .fetch_one(pool)
            .await
            .map_err(ApiError::from)?;
    match status.as_str() {
        "cancelled" => read_task_detail(pool, task_id)
            .await
            .map_err(ApiError::from),
        "completed" | "failed" => Err(ApiError::conflict(format!(
            "task {task_id} has already finished"
        ))),
        "queued" => {
            if let Some(executor) = executor {
                executor.cancel_task(task_id).await.map_err(|error| {
                    ApiError::unavailable(format!("cancel dispatch failed: {error}"))
                })?;
            }
            set_task_status(pool, task_id, TaskStatus::Cancelled, now)
                .await
                .map_err(ApiError::from)
        }
        "running" => {
            let Some(executor) = executor else {
                return Err(ApiError::unavailable(
                    "cancel executor is not configured for a running task; no task state was changed",
                ));
            };
            executor.cancel_task(task_id).await.map_err(|error| {
                ApiError::unavailable(format!("cancel dispatch failed: {error}"))
            })?;
            let current: String =
                sqlx::query_scalar("SELECT status FROM v2_task WHERE id = ? AND user_id = ?")
                    .bind(task_id)
                    .bind(user_id)
                    .fetch_one(pool)
                    .await
                    .map_err(ApiError::from)?;
            if current == "running" {
                set_task_status(pool, task_id, TaskStatus::Cancelled, now)
                    .await
                    .map_err(ApiError::from)
            } else {
                read_task_detail(pool, task_id)
                    .await
                    .map_err(ApiError::from)
            }
        }
        other => Err(ApiError::internal(format!(
            "stored task status {other} is invalid"
        ))),
    }
}
