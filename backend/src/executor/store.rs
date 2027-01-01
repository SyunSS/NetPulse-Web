use serde::de::DeserializeOwned;
use serde_json::json;
use sqlx::{Row, SqlitePool};

use crate::capture::outcome::CaptureOutcome;
use crate::measurement::error::MeasurementError;
use crate::measurement::model::{Attempt, AttemptStatus, Mode, TaskStatus, TaskType};
use crate::measurement::repository::{save_attempt, set_task_status};
use crate::v2::executor::ExecutorError;

use super::attempt::{initial_attempt, terminal_attempt};

#[derive(Debug, Clone)]
pub struct TaskRecord {
    pub task_id: String,
    pub user_id: String,
    pub task_type: TaskType,
    pub mode: Mode,
    pub metric_ids: Vec<String>,
    pub status: TaskStatus,
}

#[derive(Debug, Clone)]
pub struct AttemptRecord {
    pub attempt_id: String,
    pub sequence: u32,
    pub kind: String,
    pub retry_of_attempt_id: Option<String>,
    pub status: AttemptStatus,
    pub started_at: String,
}

#[derive(Debug, Clone)]
pub struct ItemRecord {
    pub item_id: String,
    pub target: String,
    pub platform: Option<String>,
    pub target_index: i64,
    pub repeat_index: i64,
    pub latest: Option<AttemptRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinalizeOutcome {
    Finalized,
    AlreadyTerminal,
    NotReady,
}

fn decode<T: DeserializeOwned>(raw: &str, field: &str) -> Result<T, ExecutorError> {
    serde_json::from_value(json!(raw))
        .map_err(|_| ExecutorError::new(format!("stored {field} is invalid")))
}

fn database_error(context: &str, error: impl std::fmt::Display) -> ExecutorError {
    ExecutorError::new(format!("{context}: {error}"))
}

pub async fn task_status(
    pool: &SqlitePool,
    task_id: &str,
) -> Result<Option<TaskStatus>, ExecutorError> {
    let raw: Option<String> = sqlx::query_scalar("SELECT status FROM v2_task WHERE id = ?")
        .bind(task_id)
        .fetch_optional(pool)
        .await
        .map_err(|error| database_error("load task status", error))?;
    raw.map(|value| decode(&value, "task status")).transpose()
}

pub async fn attempt_status(
    pool: &SqlitePool,
    attempt_id: &str,
) -> Result<Option<AttemptStatus>, ExecutorError> {
    let raw: Option<String> = sqlx::query_scalar("SELECT status FROM v2_attempt WHERE id = ?")
        .bind(attempt_id)
        .fetch_optional(pool)
        .await
        .map_err(|error| database_error("load attempt status", error))?;
    raw.map(|value| decode(&value, "attempt status"))
        .transpose()
}

pub async fn load_task(
    pool: &SqlitePool,
    task_id: &str,
) -> Result<Option<TaskRecord>, ExecutorError> {
    let row = sqlx::query(
        "SELECT id, user_id, task_type, mode, metric_ids_json, status FROM v2_task WHERE id = ?",
    )
    .bind(task_id)
    .fetch_optional(pool)
    .await
    .map_err(|error| database_error("load task", error))?;
    let Some(row) = row else {
        return Ok(None);
    };
    let task_type: String = row
        .try_get("task_type")
        .map_err(|error| database_error("load task", error))?;
    let mode: String = row
        .try_get("mode")
        .map_err(|error| database_error("load task", error))?;
    let status: String = row
        .try_get("status")
        .map_err(|error| database_error("load task", error))?;
    let metric_ids_json: String = row
        .try_get("metric_ids_json")
        .map_err(|error| database_error("load task", error))?;
    Ok(Some(TaskRecord {
        task_id: row
            .try_get("id")
            .map_err(|error| database_error("load task", error))?,
        user_id: row
            .try_get("user_id")
            .map_err(|error| database_error("load task", error))?,
        task_type: decode(&task_type, "task_type")?,
        mode: decode(&mode, "task mode")?,
        metric_ids: serde_json::from_str(&metric_ids_json)
            .map_err(|_| ExecutorError::new("stored task metric ids are invalid"))?,
        status: decode(&status, "task status")?,
    }))
}

pub async fn load_items(
    pool: &SqlitePool,
    task_id: &str,
) -> Result<Vec<ItemRecord>, ExecutorError> {
    let rows = sqlx::query(
        "SELECT i.id AS item_id, i.target AS target, i.platform_key AS platform, i.target_index AS target_index, i.repeat_index AS repeat_index, a.id AS attempt_id, a.sequence AS sequence, a.kind AS kind, a.retry_of_attempt_id AS retry_of_attempt_id, a.status AS attempt_status, a.started_at AS started_at FROM v2_item i LEFT JOIN v2_attempt a ON a.id = (SELECT id FROM v2_attempt WHERE item_id = i.id ORDER BY sequence DESC LIMIT 1) WHERE i.task_id = ? ORDER BY i.target_index, i.repeat_index, i.id",
    )
    .bind(task_id)
    .fetch_all(pool)
    .await
    .map_err(|error| database_error("load task items", error))?;
    rows.into_iter()
        .map(|row| {
            let attempt_id: Option<String> = row
                .try_get("attempt_id")
                .map_err(|error| database_error("load task items", error))?;
            let latest = match attempt_id {
                None => None,
                Some(attempt_id) => {
                    let sequence: i64 = row
                        .try_get("sequence")
                        .map_err(|error| database_error("load task items", error))?;
                    let kind: String = row
                        .try_get("kind")
                        .map_err(|error| database_error("load task items", error))?;
                    let retry_of_attempt_id: Option<String> = row
                        .try_get("retry_of_attempt_id")
                        .map_err(|error| database_error("load task items", error))?;
                    let status: String = row
                        .try_get("attempt_status")
                        .map_err(|error| database_error("load task items", error))?;
                    let started_at: String = row
                        .try_get("started_at")
                        .map_err(|error| database_error("load task items", error))?;
                    let sequence = u32::try_from(sequence).map_err(|_| {
                        ExecutorError::new("stored attempt sequence is out of range")
                    })?;
                    Some(AttemptRecord {
                        attempt_id,
                        sequence,
                        kind,
                        retry_of_attempt_id,
                        status: decode(&status, "attempt status")?,
                        started_at,
                    })
                }
            };
            Ok(ItemRecord {
                item_id: row
                    .try_get("item_id")
                    .map_err(|error| database_error("load task items", error))?,
                target: row
                    .try_get("target")
                    .map_err(|error| database_error("load task items", error))?,
                platform: row
                    .try_get("platform")
                    .map_err(|error| database_error("load task items", error))?,
                target_index: row
                    .try_get("target_index")
                    .map_err(|error| database_error("load task items", error))?,
                repeat_index: row
                    .try_get("repeat_index")
                    .map_err(|error| database_error("load task items", error))?,
                latest,
            })
        })
        .collect()
}

pub async fn create_initial_attempt(
    pool: &SqlitePool,
    task: &TaskRecord,
    item_id: &str,
    now: &str,
) -> Result<AttemptRecord, ExecutorError> {
    let attempt = initial_attempt(task, now);
    save_attempt(pool, &task.task_id, item_id, &attempt)
        .await
        .map_err(|error| database_error("create running attempt", error))?;
    Ok(AttemptRecord {
        attempt_id: attempt.attempt_id,
        sequence: attempt.sequence,
        kind: attempt.kind,
        retry_of_attempt_id: attempt.retry_of_attempt_id,
        status: attempt.status,
        started_at: attempt.started_at,
    })
}

pub async fn save_terminal_attempt(
    pool: &SqlitePool,
    task: &TaskRecord,
    item_id: &str,
    running: &AttemptRecord,
    outcome: CaptureOutcome,
    finished_at: &str,
) -> Result<Attempt, ExecutorError> {
    let attempt = terminal_attempt(task, running, outcome, finished_at)?;
    save_attempt(pool, &task.task_id, item_id, &attempt)
        .await
        .map_err(|error| database_error("save terminal attempt", error))?;
    Ok(attempt)
}

pub async fn start_task(
    pool: &SqlitePool,
    task_id: &str,
    now: &str,
) -> Result<bool, ExecutorError> {
    match set_task_status(pool, task_id, TaskStatus::Running, now).await {
        Ok(detail) => Ok(detail.task.status == TaskStatus::Running),
        Err(MeasurementError::Conflict(_)) => {
            Ok(task_status(pool, task_id).await? == Some(TaskStatus::Running))
        }
        Err(error) => Err(database_error("start task", error)),
    }
}

pub async fn finalize_task(
    pool: &SqlitePool,
    task_id: &str,
    desired: TaskStatus,
    now: &str,
) -> Result<FinalizeOutcome, ExecutorError> {
    match set_task_status(pool, task_id, desired, now).await {
        Ok(detail) => Ok(if detail.task.status == desired {
            FinalizeOutcome::Finalized
        } else {
            FinalizeOutcome::AlreadyTerminal
        }),
        Err(MeasurementError::Conflict(_)) => match task_status(pool, task_id).await? {
            Some(TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Cancelled) => {
                Ok(FinalizeOutcome::AlreadyTerminal)
            }
            _ => Ok(FinalizeOutcome::NotReady),
        },
        Err(error) => Err(database_error("finalize task", error)),
    }
}
