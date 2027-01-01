use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde::de::DeserializeOwned;
use serde_json::json;
use sqlx::{Row, Sqlite, SqlitePool, Transaction};

use crate::measurement::catalog::catalog;
use crate::measurement::error::MeasurementError;
use crate::measurement::ids;
use crate::measurement::model::{
    CreateTaskRequest, Mode, PlanDetail, Schedule, TaskStatus, TaskType,
};
use crate::measurement::repository::set_task_status;
use crate::measurement::rules::resolve_task_request;
use crate::v2::error::ApiError;
use crate::v2::executor::TaskExecutor;
use crate::v2::lifecycle as task_lifecycle;

use super::cron::PlanSchedule;
use super::model::{
    PlanCreateRequest, PlanItemInput, PlanRunCreateRequest, PlanRunDetail, PlanUpdateRequest,
    ResolvedPlanItem,
};
use super::repository;
use super::{format_utc, parse_utc};

const MAX_PLAN_ITEMS: usize = 1000;

fn parse_text_enum<T: DeserializeOwned>(value: &str, field: &str) -> Result<T, ApiError> {
    serde_json::from_value(json!(value))
        .map_err(|_| ApiError::internal(format!("stored {field} is invalid")))
}

fn enum_text<T: serde::Serialize>(value: &T) -> Result<String, ApiError> {
    let serialized =
        serde_json::to_string(value).map_err(|error| ApiError::internal(error.to_string()))?;
    Ok(serialized.trim_matches('"').to_string())
}

fn u32_value(value: i64, field: &str) -> Result<u32, ApiError> {
    u32::try_from(value).map_err(|_| ApiError::internal(format!("stored {field} is out of range")))
}

fn validate_name(name: &str) -> Result<(), ApiError> {
    if name.trim().is_empty() {
        return Err(ApiError::invalid_request("plan name must not be empty"));
    }
    Ok(())
}

fn validate_schedule(schedule: Option<&Schedule>, now: DateTime<Utc>) -> Result<(), ApiError> {
    let Some(schedule) = schedule else {
        return Ok(());
    };
    if schedule.cron.trim().is_empty() {
        return Err(ApiError::invalid_request("schedule.cron must not be empty"));
    }
    if schedule.timezone.trim().is_empty() {
        return Err(ApiError::invalid_request(
            "schedule.timezone must not be empty",
        ));
    }
    let parsed = PlanSchedule::parse(schedule)?;
    parsed.validate(now)
}

fn resolve_items(items: &[PlanItemInput]) -> Result<Vec<ResolvedPlanItem>, ApiError> {
    if items.is_empty() {
        return Err(ApiError::invalid_request("plan requires at least one item"));
    }
    if items.len() > MAX_PLAN_ITEMS {
        return Err(ApiError::invalid_request(format!(
            "plan must not exceed {MAX_PLAN_ITEMS} items"
        )));
    }
    let mut resolved_items = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let request = CreateTaskRequest {
            task_type: Some(item.task_type),
            mode: Some(item.mode),
            targets: Some(vec![item.target.clone()]),
            repeat_count: item.repeat_count,
            max_attempts: item.max_attempts,
            metric_ids: item.metric_ids.clone(),
        };
        let resolved = resolve_task_request(&request).map_err(|error| match error {
            MeasurementError::Validation(message) => {
                ApiError::invalid_request(format!("item {}: {message}", index + 1))
            }
            other => ApiError::internal(other.to_string()),
        })?;
        let target = resolved
            .targets
            .into_iter()
            .next()
            .ok_or_else(|| ApiError::internal("resolved plan item is missing a target"))?;
        resolved_items.push(ResolvedPlanItem {
            task_type: resolved.task_type,
            mode: resolved.mode,
            target,
            repeat_count: resolved.repeat_count,
            max_attempts: resolved.max_attempts,
            metric_ids: resolved.metric_ids,
        });
    }
    Ok(resolved_items)
}

async fn insert_plan_items(
    transaction: &mut Transaction<'_, Sqlite>,
    plan_id: &str,
    items: &[ResolvedPlanItem],
    now: &str,
) -> Result<(), ApiError> {
    for (order_index, item) in items.iter().enumerate() {
        let item_id = super::new_plan_item_id();
        let metric_ids_json = serde_json::to_string(&item.metric_ids)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        sqlx::query(
            "INSERT INTO v2_plan_item (id, plan_id, task_type, mode, target, repeat_count, max_attempts, metric_ids_json, order_index, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&item_id)
        .bind(plan_id)
        .bind(enum_text(&item.task_type)?)
        .bind(enum_text(&item.mode)?)
        .bind(&item.target)
        .bind(i64::from(item.repeat_count))
        .bind(i64::from(item.max_attempts))
        .bind(metric_ids_json)
        .bind(order_index as i64)
        .bind(now)
        .execute(&mut **transaction)
        .await
        .map_err(ApiError::from)?;
    }
    Ok(())
}

pub async fn create_plan(
    pool: &SqlitePool,
    user_id: &str,
    request: &PlanCreateRequest,
    now: &str,
) -> Result<PlanDetail, ApiError> {
    let now_dt =
        parse_utc(now).ok_or_else(|| ApiError::invalid_request("now must be RFC3339 UTC"))?;
    validate_name(&request.name)?;
    validate_schedule(request.schedule.as_ref(), now_dt)?;
    let items = resolve_items(&request.items)?;
    let plan_id = super::new_plan_id();
    let enabled = i64::from(request.enabled.unwrap_or(true));
    let cron_expression = request
        .schedule
        .as_ref()
        .map(|schedule| schedule.cron.clone());
    let cron_timezone = request
        .schedule
        .as_ref()
        .map(|schedule| schedule.timezone.clone());
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::from)?;
    sqlx::query(
        "INSERT INTO v2_plan (id, user_id, name, enabled, cron_expression, cron_timezone, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&plan_id)
    .bind(user_id)
    .bind(&request.name)
    .bind(enabled)
    .bind(cron_expression.as_deref())
    .bind(cron_timezone.as_deref())
    .bind(now)
    .bind(now)
    .execute(&mut *transaction)
    .await
    .map_err(ApiError::from)?;
    insert_plan_items(&mut transaction, &plan_id, &items, now).await?;
    transaction.commit().await.map_err(ApiError::from)?;
    repository::plan_detail(pool, user_id, &plan_id).await
}

fn stored_schedule(
    cron: Option<String>,
    timezone: Option<String>,
) -> Result<Option<Schedule>, ApiError> {
    match (cron, timezone) {
        (Some(cron), Some(timezone)) => Ok(Some(Schedule { cron, timezone })),
        (None, None) => Ok(None),
        _ => Err(ApiError::internal("stored plan schedule is incomplete")),
    }
}

pub async fn update_plan(
    pool: &SqlitePool,
    user_id: &str,
    plan_id: &str,
    request: &PlanUpdateRequest,
    now: &str,
) -> Result<PlanDetail, ApiError> {
    let now_dt =
        parse_utc(now).ok_or_else(|| ApiError::invalid_request("now must be RFC3339 UTC"))?;
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::from)?;
    let row = sqlx::query(
        "SELECT name, enabled, cron_expression, cron_timezone FROM v2_plan WHERE id = ? AND user_id = ?",
    )
    .bind(plan_id)
    .bind(user_id)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::not_found(format!("plan {plan_id} not found")))?;
    let current_name: String = row.try_get("name").map_err(ApiError::from)?;
    let current_enabled: i64 = row.try_get("enabled").map_err(ApiError::from)?;
    let current_cron: Option<String> = row.try_get("cron_expression").map_err(ApiError::from)?;
    let current_timezone: Option<String> = row.try_get("cron_timezone").map_err(ApiError::from)?;
    let current_schedule = stored_schedule(current_cron, current_timezone)?;
    let name = request.name.clone().unwrap_or(current_name);
    validate_name(&name)?;
    let enabled = i64::from(request.enabled.unwrap_or(current_enabled != 0));
    let schedule = match &request.schedule {
        None => current_schedule,
        Some(None) => None,
        Some(Some(schedule)) => Some(schedule.clone()),
    };
    validate_schedule(schedule.as_ref(), now_dt)?;
    let items = match &request.items {
        Some(items) => Some(resolve_items(items)?),
        None => None,
    };
    if let Some(items) = &items {
        sqlx::query("DELETE FROM v2_plan_item WHERE plan_id = ?")
            .bind(plan_id)
            .execute(&mut *transaction)
            .await
            .map_err(ApiError::from)?;
        insert_plan_items(&mut transaction, plan_id, items, now).await?;
    }
    let cron_expression = schedule.as_ref().map(|value| value.cron.clone());
    let cron_timezone = schedule.as_ref().map(|value| value.timezone.clone());
    sqlx::query(
        "UPDATE v2_plan SET name = ?, enabled = ?, cron_expression = ?, cron_timezone = ?, updated_at = ? WHERE id = ? AND user_id = ?",
    )
    .bind(&name)
    .bind(enabled)
    .bind(cron_expression.as_deref())
    .bind(cron_timezone.as_deref())
    .bind(now)
    .bind(plan_id)
    .bind(user_id)
    .execute(&mut *transaction)
    .await
    .map_err(ApiError::from)?;
    transaction.commit().await.map_err(ApiError::from)?;
    repository::plan_detail(pool, user_id, plan_id).await
}

pub async fn set_plan_enabled(
    pool: &SqlitePool,
    user_id: &str,
    plan_id: &str,
    enabled: bool,
    now: &str,
) -> Result<PlanDetail, ApiError> {
    let current: Option<i64> =
        sqlx::query_scalar("SELECT enabled FROM v2_plan WHERE id = ? AND user_id = ?")
            .bind(plan_id)
            .bind(user_id)
            .fetch_optional(pool)
            .await
            .map_err(ApiError::from)?;
    let Some(current) = current else {
        return Err(ApiError::not_found(format!("plan {plan_id} not found")));
    };
    if (current != 0) != enabled {
        sqlx::query("UPDATE v2_plan SET enabled = ?, updated_at = ? WHERE id = ? AND user_id = ?")
            .bind(i64::from(enabled))
            .bind(now)
            .bind(plan_id)
            .bind(user_id)
            .execute(pool)
            .await
            .map_err(ApiError::from)?;
    }
    repository::plan_detail(pool, user_id, plan_id).await
}

pub async fn delete_plan(
    pool: &SqlitePool,
    user_id: &str,
    plan_id: &str,
    _now: &str,
) -> Result<PlanDetail, ApiError> {
    let detail = repository::plan_detail(pool, user_id, plan_id).await?;
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::from)?;
    let active_runs: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM v2_plan_run WHERE plan_id = ? AND status IN ('queued', 'running')",
    )
    .bind(plan_id)
    .fetch_one(&mut *transaction)
    .await
    .map_err(ApiError::from)?;
    let active_tasks: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM v2_task WHERE plan_id = ? AND user_id = ? AND status IN ('queued', 'running')",
    )
    .bind(plan_id)
    .bind(user_id)
    .fetch_one(&mut *transaction)
    .await
    .map_err(ApiError::from)?;
    if active_runs > 0 || active_tasks > 0 {
        return Err(ApiError::conflict(
            "计划仍有排队中或执行中的运行，请先取消并等待结束后再删除。",
        ));
    }
    let task_ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM v2_task WHERE plan_id = ? AND user_id = ? ORDER BY created_at, id",
    )
    .bind(plan_id)
    .bind(user_id)
    .fetch_all(&mut *transaction)
    .await
    .map_err(ApiError::from)?;
    for task_id in task_ids {
        task_lifecycle::delete_task_records(&mut transaction, user_id, &task_id).await?;
    }
    sqlx::query(
        "DELETE FROM v2_event WHERE plan_id = ? OR plan_run_id IN (SELECT id FROM v2_plan_run WHERE plan_id = ?)",
    )
    .bind(plan_id)
    .bind(plan_id)
    .execute(&mut *transaction)
    .await
    .map_err(ApiError::from)?;
    sqlx::query("DELETE FROM v2_plan_run WHERE plan_id = ?")
        .bind(plan_id)
        .execute(&mut *transaction)
        .await
        .map_err(ApiError::from)?;
    sqlx::query("DELETE FROM v2_plan_item WHERE plan_id = ?")
        .bind(plan_id)
        .execute(&mut *transaction)
        .await
        .map_err(ApiError::from)?;
    let removed = sqlx::query("DELETE FROM v2_plan WHERE id = ? AND user_id = ?")
        .bind(plan_id)
        .bind(user_id)
        .execute(&mut *transaction)
        .await
        .map_err(ApiError::from)?;
    if removed.rows_affected() != 1 {
        return Err(ApiError::not_found(format!("plan {plan_id} not found")));
    }
    transaction.commit().await.map_err(ApiError::from)?;
    Ok(detail)
}

struct StartedRun {
    run_id: String,
    task_ids: Vec<String>,
}

async fn load_resolved_items(
    transaction: &mut Transaction<'_, Sqlite>,
    plan_id: &str,
) -> Result<Vec<ResolvedPlanItem>, ApiError> {
    let rows = sqlx::query(
        "SELECT task_type, mode, target, repeat_count, max_attempts, metric_ids_json FROM v2_plan_item WHERE plan_id = ? ORDER BY order_index ASC, id ASC",
    )
    .bind(plan_id)
    .fetch_all(&mut **transaction)
    .await
    .map_err(ApiError::from)?;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let task_type: String = row.try_get("task_type").map_err(ApiError::from)?;
        let mode: String = row.try_get("mode").map_err(ApiError::from)?;
        let metric_ids_json: String = row.try_get("metric_ids_json").map_err(ApiError::from)?;
        let metric_ids: Vec<String> = serde_json::from_str(&metric_ids_json)
            .map_err(|_| ApiError::internal("stored plan item metric ids are invalid"))?;
        let repeat_count: i64 = row.try_get("repeat_count").map_err(ApiError::from)?;
        let max_attempts: i64 = row.try_get("max_attempts").map_err(ApiError::from)?;
        items.push(ResolvedPlanItem {
            task_type: parse_text_enum::<TaskType>(&task_type, "plan item task_type")?,
            mode: parse_text_enum::<Mode>(&mode, "plan item mode")?,
            target: row.try_get("target").map_err(ApiError::from)?,
            repeat_count: u32_value(repeat_count, "plan item repeat_count")?,
            max_attempts: u32_value(max_attempts, "plan item max_attempts")?,
            metric_ids,
        });
    }
    Ok(items)
}

#[allow(clippy::too_many_arguments)]
async fn insert_event(
    transaction: &mut Transaction<'_, Sqlite>,
    occurred_at: &str,
    event_type: &str,
    task_id: Option<&str>,
    plan_id: &str,
    plan_run_id: &str,
    status: Option<&str>,
    error_code: Option<&str>,
) -> Result<(), ApiError> {
    let payload = json!({"status": status, "error_code": error_code}).to_string();
    sqlx::query(
        "INSERT INTO v2_event (occurred_at, event_type, task_id, plan_id, plan_run_id, item_id, attempt_id, sample_id, payload_json) VALUES (?, ?, ?, ?, ?, NULL, NULL, NULL, ?)",
    )
    .bind(occurred_at)
    .bind(event_type)
    .bind(task_id)
    .bind(plan_id)
    .bind(plan_run_id)
    .bind(payload)
    .execute(&mut **transaction)
    .await
    .map_err(ApiError::from)?;
    Ok(())
}

async fn insert_run_with_snapshot(
    transaction: &mut Transaction<'_, Sqlite>,
    plan_id: &str,
    user_id: &str,
    trigger: &str,
    scheduled_at: Option<&str>,
    now: &str,
) -> Result<StartedRun, ApiError> {
    let items = load_resolved_items(transaction, plan_id).await?;
    if items.is_empty() {
        return Err(ApiError::conflict("plan has no items"));
    }
    let run_id = super::new_plan_run_id();
    sqlx::query(
        "INSERT INTO v2_plan_run (id, plan_id, trigger_kind, status, scheduled_at, started_at, finished_at, created_at) VALUES (?, ?, ?, 'queued', ?, NULL, NULL, ?)",
    )
    .bind(&run_id)
    .bind(plan_id)
    .bind(trigger)
    .bind(scheduled_at)
    .bind(now)
    .execute(&mut **transaction)
    .await
    .map_err(ApiError::from)?;
    let catalog_version = catalog().catalog_version.clone();
    let mut task_ids = Vec::with_capacity(items.len());
    for item in &items {
        let task_id = ids::task_id();
        let metric_ids_json = serde_json::to_string(&item.metric_ids)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let task_type_text = enum_text(&item.task_type)?;
        let mode_text = enum_text(&item.mode)?;
        sqlx::query(
            "INSERT INTO v2_task (id, user_id, plan_id, plan_run_id, task_type, mode, target_count, repeat_count, max_attempts, metric_catalog_version, metric_ids_json, status, created_at, started_at, finished_at) VALUES (?, ?, ?, ?, ?, ?, 1, ?, ?, ?, ?, 'queued', ?, NULL, NULL)",
        )
        .bind(&task_id)
        .bind(user_id)
        .bind(plan_id)
        .bind(&run_id)
        .bind(&task_type_text)
        .bind(&mode_text)
        .bind(i64::from(item.repeat_count))
        .bind(i64::from(item.max_attempts))
        .bind(&catalog_version)
        .bind(&metric_ids_json)
        .bind(now)
        .execute(&mut **transaction)
        .await
        .map_err(ApiError::from)?;
        let platform = (item.task_type == TaskType::Video).then_some("unknown");
        for repeat_index in 1..=item.repeat_count {
            let item_id = ids::item_id();
            sqlx::query(
                "INSERT INTO v2_item (id, task_id, target, platform_key, target_index, repeat_index, created_at) VALUES (?, ?, ?, ?, 0, ?, ?)",
            )
            .bind(&item_id)
            .bind(&task_id)
            .bind(&item.target)
            .bind(platform)
            .bind(i64::from(repeat_index))
            .bind(now)
            .execute(&mut **transaction)
            .await
            .map_err(ApiError::from)?;
        }
        insert_event(
            transaction,
            now,
            "task.created",
            Some(&task_id),
            plan_id,
            &run_id,
            Some("queued"),
            None,
        )
        .await?;
        task_ids.push(task_id);
    }
    insert_event(
        transaction,
        now,
        "plan.run.started",
        None,
        plan_id,
        &run_id,
        Some("queued"),
        None,
    )
    .await?;
    Ok(StartedRun { run_id, task_ids })
}

async fn force_task_failed(pool: &SqlitePool, task_id: &str, now: &str) -> Result<(), ApiError> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::from)?;
    let row = sqlx::query("SELECT plan_id, plan_run_id FROM v2_task WHERE id = ?")
        .bind(task_id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(ApiError::from)?;
    let Some(row) = row else {
        return Err(ApiError::not_found(format!("task {task_id} not found")));
    };
    let plan_id: Option<String> = row.try_get("plan_id").map_err(ApiError::from)?;
    let plan_run_id: Option<String> = row.try_get("plan_run_id").map_err(ApiError::from)?;
    let updated = sqlx::query(
        "UPDATE v2_task SET status = 'failed', finished_at = ? WHERE id = ? AND status = 'queued'",
    )
    .bind(now)
    .bind(task_id)
    .execute(&mut *transaction)
    .await
    .map_err(ApiError::from)?;
    if updated.rows_affected() == 1 {
        if let (Some(plan_id), Some(plan_run_id)) = (plan_id.as_deref(), plan_run_id.as_deref()) {
            insert_event(
                &mut transaction,
                now,
                "task.finished",
                Some(task_id),
                plan_id,
                plan_run_id,
                Some("failed"),
                None,
            )
            .await?;
        }
    }
    transaction.commit().await.map_err(ApiError::from)?;
    Ok(())
}

async fn mark_task_failed(pool: &SqlitePool, task_id: &str, now: &str) -> Result<(), ApiError> {
    let status: Option<String> = sqlx::query_scalar("SELECT status FROM v2_task WHERE id = ?")
        .bind(task_id)
        .fetch_optional(pool)
        .await
        .map_err(ApiError::from)?;
    match status.as_deref() {
        Some("queued") => match set_task_status(pool, task_id, TaskStatus::Failed, now).await {
            Ok(_) => Ok(()),
            Err(_) => force_task_failed(pool, task_id, now).await,
        },
        Some(_) => Ok(()),
        None => Err(ApiError::not_found(format!("task {task_id} not found"))),
    }
}

async fn finalize_run(
    pool: &SqlitePool,
    run_id: &str,
    final_status: TaskStatus,
    now: &str,
    error_code: Option<&str>,
) -> Result<bool, ApiError> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::from)?;
    let row = sqlx::query(
        "SELECT plan_id FROM v2_plan_run WHERE id = ? AND status IN ('queued', 'running')",
    )
    .bind(run_id)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(ApiError::from)?;
    let Some(row) = row else {
        return Ok(false);
    };
    let plan_id: String = row.try_get("plan_id").map_err(ApiError::from)?;
    let status_text = enum_text(&final_status)?;
    let updated = sqlx::query(
        "UPDATE v2_plan_run SET status = ?, started_at = COALESCE(started_at, ?), finished_at = ? WHERE id = ? AND status IN ('queued', 'running')",
    )
    .bind(&status_text)
    .bind(now)
    .bind(now)
    .bind(run_id)
    .execute(&mut *transaction)
    .await
    .map_err(ApiError::from)?;
    let changed = updated.rows_affected() == 1;
    if changed {
        insert_event(
            &mut transaction,
            now,
            "plan.run.finished",
            None,
            &plan_id,
            run_id,
            Some(&status_text),
            error_code,
        )
        .await?;
    }
    transaction.commit().await.map_err(ApiError::from)?;
    Ok(changed)
}

async fn dispatch_run(
    pool: &SqlitePool,
    executor: &Arc<dyn TaskExecutor>,
    run_id: &str,
    task_ids: &[String],
    now: &str,
) -> Result<(), ApiError> {
    let mut submitted = 0usize;
    for task_id in task_ids {
        match executor.submit_task(task_id).await {
            Ok(()) => submitted += 1,
            Err(_) => mark_task_failed(pool, task_id, now).await?,
        }
    }
    if submitted == 0 {
        finalize_run(
            pool,
            run_id,
            TaskStatus::Failed,
            now,
            Some("dispatch_failed"),
        )
        .await?;
    } else {
        let mut transaction = pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(ApiError::from)?;
        sqlx::query(
            "UPDATE v2_plan_run SET status = 'running', started_at = COALESCE(started_at, ?) WHERE id = ? AND status = 'queued'",
        )
        .bind(now)
        .bind(run_id)
        .execute(&mut *transaction)
        .await
        .map_err(ApiError::from)?;
        transaction.commit().await.map_err(ApiError::from)?;
    }
    Ok(())
}

pub async fn start_manual_run(
    pool: &SqlitePool,
    executor: Option<&Arc<dyn TaskExecutor>>,
    user_id: &str,
    plan_id: &str,
    request: &PlanRunCreateRequest,
    now: &str,
) -> Result<PlanRunDetail, ApiError> {
    if request.trigger != "manual" {
        return Err(ApiError::invalid_request("trigger must be manual"));
    }
    parse_utc(now).ok_or_else(|| ApiError::invalid_request("now must be RFC3339 UTC"))?;
    repository::ensure_plan_owned(pool, user_id, plan_id).await?;
    let Some(executor) = executor else {
        return Err(ApiError::unavailable(
            "plan executor is not configured; no plan run was started",
        ));
    };
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::from)?;
    let owner: Option<String> =
        sqlx::query_scalar("SELECT user_id FROM v2_plan WHERE id = ? AND user_id = ?")
            .bind(plan_id)
            .bind(user_id)
            .fetch_optional(&mut *transaction)
            .await
            .map_err(ApiError::from)?;
    let Some(owner) = owner else {
        return Err(ApiError::not_found(format!("plan {plan_id} not found")));
    };
    let active: Option<String> = sqlx::query_scalar(
        "SELECT id FROM v2_plan_run WHERE plan_id = ? AND status IN ('queued', 'running') LIMIT 1",
    )
    .bind(plan_id)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(ApiError::from)?;
    if active.is_some() {
        return Err(ApiError::conflict("plan already has an active run"));
    }
    let started =
        insert_run_with_snapshot(&mut transaction, plan_id, &owner, "manual", None, now).await?;
    transaction.commit().await.map_err(ApiError::from)?;
    dispatch_run(pool, executor, &started.run_id, &started.task_ids, now).await?;
    repository::run_detail(pool, user_id, &started.run_id).await
}

pub async fn cancel_run(
    pool: &SqlitePool,
    executor: Option<&Arc<dyn TaskExecutor>>,
    user_id: &str,
    run_id: &str,
    now: &str,
) -> Result<PlanRunDetail, ApiError> {
    repository::ensure_run_owned(pool, user_id, run_id).await?;
    let status: String = sqlx::query_scalar("SELECT status FROM v2_plan_run WHERE id = ?")
        .bind(run_id)
        .fetch_one(pool)
        .await
        .map_err(ApiError::from)?;
    match status.as_str() {
        "cancelled" => return repository::run_detail(pool, user_id, run_id).await,
        "completed" | "failed" => {
            return Err(ApiError::conflict(format!(
                "plan run {run_id} has already finished"
            )))
        }
        _ => {}
    }
    let task_ids: Vec<String> =
        sqlx::query_scalar("SELECT id FROM v2_task WHERE plan_run_id = ? ORDER BY rowid ASC")
            .bind(run_id)
            .fetch_all(pool)
            .await
            .map_err(ApiError::from)?;
    if task_ids.is_empty() {
        finalize_run(pool, run_id, TaskStatus::Cancelled, now, None).await?;
        return repository::run_detail(pool, user_id, run_id).await;
    }
    for task_id in &task_ids {
        let task_status: String = sqlx::query_scalar("SELECT status FROM v2_task WHERE id = ?")
            .bind(task_id)
            .fetch_one(pool)
            .await
            .map_err(ApiError::from)?;
        if !matches!(task_status.as_str(), "queued" | "running") {
            continue;
        }
        let mut task_now = now.to_string();
        for attempt in 0..=3 {
            match task_lifecycle::cancel_task(pool, executor, user_id, task_id, &task_now).await {
                Ok(_) => break,
                Err(error) if attempt < 3 => {
                    let running_started_at: Option<String> = sqlx::query_scalar(
                        "SELECT MAX(a.started_at) FROM v2_attempt a JOIN v2_item i ON i.id = a.item_id WHERE i.task_id = ? AND a.status = 'running'",
                    )
                    .bind(task_id)
                    .fetch_one(pool)
                    .await
                    .map_err(ApiError::from)?;
                    let progressed = match (
                        parse_utc(&task_now),
                        running_started_at.as_deref().and_then(parse_utc),
                    ) {
                        (Some(current), Some(started)) if started > current => {
                            task_now = format_utc(started);
                            true
                        }
                        _ => false,
                    };
                    if !progressed {
                        return Err(error);
                    }
                }
                Err(error) => return Err(error),
            }
        }
    }
    reconcile_runs(pool, now).await?;
    repository::run_detail(pool, user_id, run_id).await
}

pub async fn reconcile_runs(pool: &SqlitePool, now: &str) -> Result<usize, ApiError> {
    let mut finalized = 0usize;
    let run_ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM v2_plan_run WHERE status IN ('queued', 'running') ORDER BY created_at, id",
    )
    .fetch_all(pool)
    .await
    .map_err(ApiError::from)?;
    for run_id in run_ids {
        let statuses: Vec<String> =
            sqlx::query_scalar("SELECT status FROM v2_task WHERE plan_run_id = ?")
                .bind(&run_id)
                .fetch_all(pool)
                .await
                .map_err(ApiError::from)?;
        if statuses.is_empty() {
            continue;
        }
        let all_terminal = statuses
            .iter()
            .all(|status| matches!(status.as_str(), "completed" | "failed" | "cancelled"));
        if all_terminal {
            let final_status = if statuses.iter().any(|status| status == "failed") {
                TaskStatus::Failed
            } else if statuses.iter().any(|status| status == "cancelled") {
                TaskStatus::Cancelled
            } else {
                TaskStatus::Completed
            };
            let error_code = match final_status {
                TaskStatus::Failed => Some("task_failed"),
                TaskStatus::Cancelled => Some("canceled_by_user"),
                _ => None,
            };
            if finalize_run(pool, &run_id, final_status, now, error_code).await? {
                finalized += 1;
            }
            continue;
        }
        let mut transaction = pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(ApiError::from)?;
        let run_status: Option<String> =
            sqlx::query_scalar("SELECT status FROM v2_plan_run WHERE id = ?")
                .bind(&run_id)
                .fetch_optional(&mut *transaction)
                .await
                .map_err(ApiError::from)?;
        if run_status.as_deref() == Some("queued")
            && statuses.iter().any(|status| status != "queued")
        {
            sqlx::query(
                "UPDATE v2_plan_run SET status = 'running', started_at = COALESCE(started_at, ?) WHERE id = ? AND status = 'queued'",
            )
            .bind(now)
            .bind(&run_id)
            .execute(&mut *transaction)
            .await
            .map_err(ApiError::from)?;
        }
        transaction.commit().await.map_err(ApiError::from)?;
    }
    Ok(finalized)
}

pub(super) enum ScheduledOutcome {
    NotDue,
    AlreadyHandled,
    BusySkipped,
    Started,
}

pub(super) async fn process_due_plan(
    pool: &SqlitePool,
    executor: &Arc<dyn TaskExecutor>,
    plan_id: &str,
    now_dt: DateTime<Utc>,
    now: &str,
) -> Result<ScheduledOutcome, ApiError> {
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::from)?;
    let row = sqlx::query(
        "SELECT user_id, enabled, cron_expression, cron_timezone, created_at, updated_at FROM v2_plan WHERE id = ?",
    )
    .bind(plan_id)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(ApiError::from)?;
    let Some(row) = row else {
        return Ok(ScheduledOutcome::NotDue);
    };
    let user_id: String = row.try_get("user_id").map_err(ApiError::from)?;
    let enabled: i64 = row.try_get("enabled").map_err(ApiError::from)?;
    let cron: Option<String> = row.try_get("cron_expression").map_err(ApiError::from)?;
    let timezone: Option<String> = row.try_get("cron_timezone").map_err(ApiError::from)?;
    if enabled == 0 {
        return Ok(ScheduledOutcome::NotDue);
    }
    let schedule = stored_schedule(cron, timezone)?;
    let Some(schedule) = schedule else {
        return Ok(ScheduledOutcome::NotDue);
    };
    let parsed = PlanSchedule::parse(&schedule)?;
    let created_at: String = row.try_get("created_at").map_err(ApiError::from)?;
    let updated_at: String = row.try_get("updated_at").map_err(ApiError::from)?;
    let last_scheduled: Option<String> = sqlx::query_scalar(
        "SELECT MAX(scheduled_at) FROM v2_plan_run WHERE plan_id = ? AND trigger_kind = 'scheduled'",
    )
    .bind(plan_id)
    .fetch_one(&mut *transaction)
    .await
    .map_err(ApiError::from)?;
    let mut anchor = parse_utc(&updated_at).unwrap_or(now_dt);
    if let Some(created) = parse_utc(&created_at) {
        if created > anchor {
            anchor = created;
        }
    }
    if let Some(last) = last_scheduled.as_deref().and_then(parse_utc) {
        if last > anchor {
            anchor = last;
        }
    }
    let Some(latest) = parsed.latest_at_or_before(now_dt) else {
        return Ok(ScheduledOutcome::NotDue);
    };
    if latest <= anchor {
        return Ok(ScheduledOutcome::NotDue);
    }
    let slot = format_utc(latest);
    let already: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM v2_plan_run WHERE plan_id = ? AND trigger_kind = 'scheduled' AND scheduled_at = ? LIMIT 1",
    )
    .bind(plan_id)
    .bind(&slot)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(ApiError::from)?;
    if already.is_some() {
        return Ok(ScheduledOutcome::AlreadyHandled);
    }
    let active: Option<String> = sqlx::query_scalar(
        "SELECT id FROM v2_plan_run WHERE plan_id = ? AND status IN ('queued', 'running') ORDER BY created_at LIMIT 1",
    )
    .bind(plan_id)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(ApiError::from)?;
    if active.is_some() {
        let run_id = super::new_plan_run_id();
        sqlx::query(
            "INSERT INTO v2_plan_run (id, plan_id, trigger_kind, status, scheduled_at, started_at, finished_at, created_at) VALUES (?, ?, 'scheduled', 'cancelled', ?, NULL, ?, ?)",
        )
        .bind(&run_id)
        .bind(plan_id)
        .bind(&slot)
        .bind(now)
        .bind(now)
        .execute(&mut *transaction)
        .await
        .map_err(ApiError::from)?;
        insert_event(
            &mut transaction,
            now,
            "plan.run.finished",
            None,
            plan_id,
            &run_id,
            Some("cancelled"),
            Some("plan_busy"),
        )
        .await?;
        transaction.commit().await.map_err(ApiError::from)?;
        return Ok(ScheduledOutcome::BusySkipped);
    }
    let started = insert_run_with_snapshot(
        &mut transaction,
        plan_id,
        &user_id,
        "scheduled",
        Some(&slot),
        now,
    )
    .await?;
    transaction.commit().await.map_err(ApiError::from)?;
    dispatch_run(pool, executor, &started.run_id, &started.task_ids, now).await?;
    Ok(ScheduledOutcome::Started)
}
