use serde::de::DeserializeOwned;
use serde_json::json;
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};

use crate::measurement::model::{Mode, Plan, PlanDetail, PlanItem, Schedule, TaskStatus, TaskType};
use crate::v2::error::ApiError;

use super::model::{PlanPage, PlanRun, PlanRunDetail, PlanRunPage};

fn parse_text_enum<T: DeserializeOwned>(value: &str, field: &str) -> Result<T, ApiError> {
    serde_json::from_value(json!(value))
        .map_err(|_| ApiError::internal(format!("stored {field} is invalid")))
}

fn u32_value(value: i64, field: &str) -> Result<u32, ApiError> {
    u32::try_from(value).map_err(|_| ApiError::internal(format!("stored {field} is out of range")))
}

fn plan_from_row(row: &SqliteRow) -> Result<Plan, ApiError> {
    let enabled: i64 = row.try_get("enabled").map_err(ApiError::from)?;
    let cron_expression: Option<String> = row.try_get("cron_expression").map_err(ApiError::from)?;
    let cron_timezone: Option<String> = row.try_get("cron_timezone").map_err(ApiError::from)?;
    let schedule = match (cron_expression, cron_timezone) {
        (Some(cron), Some(timezone)) => Some(Schedule { cron, timezone }),
        (None, None) => None,
        _ => return Err(ApiError::internal("stored plan schedule is incomplete")),
    };
    Ok(Plan {
        plan_id: row.try_get("id").map_err(ApiError::from)?,
        name: row.try_get("name").map_err(ApiError::from)?,
        enabled: enabled != 0,
        schedule,
        created_at: row.try_get("created_at").map_err(ApiError::from)?,
        updated_at: row.try_get("updated_at").map_err(ApiError::from)?,
    })
}

fn plan_item_from_row(row: &SqliteRow) -> Result<PlanItem, ApiError> {
    let task_type: String = row.try_get("task_type").map_err(ApiError::from)?;
    let mode: String = row.try_get("mode").map_err(ApiError::from)?;
    let metric_ids_json: String = row.try_get("metric_ids_json").map_err(ApiError::from)?;
    let metric_ids: Vec<String> = serde_json::from_str(&metric_ids_json)
        .map_err(|_| ApiError::internal("stored plan item metric ids are invalid"))?;
    let repeat_count: i64 = row.try_get("repeat_count").map_err(ApiError::from)?;
    let max_attempts: i64 = row.try_get("max_attempts").map_err(ApiError::from)?;
    let order_index: i64 = row.try_get("order_index").map_err(ApiError::from)?;
    Ok(PlanItem {
        plan_item_id: row.try_get("id").map_err(ApiError::from)?,
        task_type: parse_text_enum::<TaskType>(&task_type, "plan item task_type")?,
        mode: parse_text_enum::<Mode>(&mode, "plan item mode")?,
        target: row.try_get("target").map_err(ApiError::from)?,
        repeat_count: u32_value(repeat_count, "plan item repeat_count")?,
        max_attempts: u32_value(max_attempts, "plan item max_attempts")?,
        metric_ids,
        order_index: u32_value(order_index, "plan item order_index")?,
    })
}

async fn load_plan_items(pool: &SqlitePool, plan_id: &str) -> Result<Vec<PlanItem>, ApiError> {
    let rows = sqlx::query(
        "SELECT id, task_type, mode, target, repeat_count, max_attempts, metric_ids_json, order_index FROM v2_plan_item WHERE plan_id = ? ORDER BY order_index ASC, id ASC",
    )
    .bind(plan_id)
    .fetch_all(pool)
    .await
    .map_err(ApiError::from)?;
    rows.iter().map(plan_item_from_row).collect()
}

pub async fn ensure_plan_owned(
    pool: &SqlitePool,
    user_id: &str,
    plan_id: &str,
) -> Result<(), ApiError> {
    let exists: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM v2_plan WHERE id = ? AND user_id = ?")
            .bind(plan_id)
            .bind(user_id)
            .fetch_optional(pool)
            .await
            .map_err(ApiError::from)?;
    if exists.is_none() {
        return Err(ApiError::not_found(format!("plan {plan_id} not found")));
    }
    Ok(())
}

pub async fn ensure_run_owned(
    pool: &SqlitePool,
    user_id: &str,
    run_id: &str,
) -> Result<(), ApiError> {
    let exists: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM v2_plan_run r JOIN v2_plan p ON p.id = r.plan_id WHERE r.id = ? AND p.user_id = ?",
    )
    .bind(run_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(ApiError::from)?;
    if exists.is_none() {
        return Err(ApiError::not_found(format!("plan run {run_id} not found")));
    }
    Ok(())
}

pub async fn plan_detail(
    pool: &SqlitePool,
    user_id: &str,
    plan_id: &str,
) -> Result<PlanDetail, ApiError> {
    let row = sqlx::query(
        "SELECT id, name, enabled, cron_expression, cron_timezone, created_at, updated_at FROM v2_plan WHERE id = ? AND user_id = ?",
    )
    .bind(plan_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::not_found(format!("plan {plan_id} not found")))?;
    let plan = plan_from_row(&row)?;
    let items = load_plan_items(pool, plan_id).await?;
    Ok(PlanDetail { plan, items })
}

pub async fn plan_page(
    pool: &SqlitePool,
    user_id: &str,
    page: u32,
    page_size: u32,
) -> Result<PlanPage, ApiError> {
    let offset = (page - 1).saturating_mul(page_size);
    let mut transaction = pool.begin().await.map_err(ApiError::from)?;
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM v2_plan WHERE user_id = ?")
        .bind(user_id)
        .fetch_one(&mut *transaction)
        .await
        .map_err(ApiError::from)?;
    let rows = sqlx::query(
        "SELECT id, name, enabled, cron_expression, cron_timezone, created_at, updated_at FROM v2_plan WHERE user_id = ? ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?",
    )
    .bind(user_id)
    .bind(i64::from(page_size))
    .bind(i64::from(offset))
    .fetch_all(&mut *transaction)
    .await
    .map_err(ApiError::from)?;
    let mut plans = Vec::with_capacity(rows.len());
    for row in &rows {
        let plan = plan_from_row(row)?;
        let items = load_plan_items(&pool, &plan.plan_id).await?;
        plans.push(PlanDetail { plan, items });
    }
    transaction.commit().await.map_err(ApiError::from)?;
    Ok(PlanPage {
        items: plans,
        page,
        page_size,
        total: u32::try_from(total).unwrap_or(u32::MAX),
    })
}

async fn run_task_ids(pool: &SqlitePool, run_id: &str) -> Result<Vec<String>, ApiError> {
    sqlx::query_scalar("SELECT id FROM v2_task WHERE plan_run_id = ? ORDER BY rowid ASC")
        .bind(run_id)
        .fetch_all(pool)
        .await
        .map_err(ApiError::from)
}

fn run_from_row(row: &SqliteRow, task_ids: Vec<String>) -> Result<PlanRun, ApiError> {
    let status: String = row.try_get("status").map_err(ApiError::from)?;
    Ok(PlanRun {
        plan_run_id: row.try_get("id").map_err(ApiError::from)?,
        plan_id: row.try_get("plan_id").map_err(ApiError::from)?,
        trigger: row.try_get("trigger_kind").map_err(ApiError::from)?,
        status: parse_text_enum::<TaskStatus>(&status, "plan run status")?,
        scheduled_at: row.try_get("scheduled_at").map_err(ApiError::from)?,
        started_at: row.try_get("started_at").map_err(ApiError::from)?,
        finished_at: row.try_get("finished_at").map_err(ApiError::from)?,
        created_at: row.try_get("created_at").map_err(ApiError::from)?,
        task_ids,
    })
}

pub async fn run_detail(
    pool: &SqlitePool,
    user_id: &str,
    run_id: &str,
) -> Result<PlanRunDetail, ApiError> {
    let row = sqlx::query(
        "SELECT r.id, r.plan_id, r.trigger_kind, r.status, r.scheduled_at, r.started_at, r.finished_at, r.created_at FROM v2_plan_run r JOIN v2_plan p ON p.id = r.plan_id WHERE r.id = ? AND p.user_id = ?",
    )
    .bind(run_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(ApiError::from)?
    .ok_or_else(|| ApiError::not_found(format!("plan run {run_id} not found")))?;
    let task_ids = run_task_ids(pool, run_id).await?;
    Ok(PlanRunDetail {
        run: run_from_row(&row, task_ids)?,
    })
}

pub async fn run_page(
    pool: &SqlitePool,
    user_id: &str,
    plan_id: &str,
    page: u32,
    page_size: u32,
) -> Result<PlanRunPage, ApiError> {
    ensure_plan_owned(pool, user_id, plan_id).await?;
    let offset = (page - 1).saturating_mul(page_size);
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM v2_plan_run WHERE plan_id = ?")
        .bind(plan_id)
        .fetch_one(pool)
        .await
        .map_err(ApiError::from)?;
    let rows = sqlx::query(
        "SELECT id, plan_id, trigger_kind, status, scheduled_at, started_at, finished_at, created_at FROM v2_plan_run WHERE plan_id = ? ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?",
    )
    .bind(plan_id)
    .bind(i64::from(page_size))
    .bind(i64::from(offset))
    .fetch_all(pool)
    .await
    .map_err(ApiError::from)?;
    let mut runs = Vec::with_capacity(rows.len());
    for row in &rows {
        let run_id: String = row.try_get("id").map_err(ApiError::from)?;
        let task_ids = run_task_ids(pool, &run_id).await?;
        runs.push(run_from_row(row, task_ids)?);
    }
    Ok(PlanRunPage {
        items: runs,
        page,
        page_size,
        total: u32::try_from(total).unwrap_or(u32::MAX),
    })
}
