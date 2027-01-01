use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::{Row, Sqlite, SqlitePool, Transaction};
use tracing::warn;

use crate::measurement::catalog::mode_policy;
use crate::measurement::error::MeasurementError;
use crate::measurement::model::{CreateTaskRequest, Mode, Schedule, TaskType};
use crate::measurement::rules::resolve_task_request;
use crate::v2::error::ApiError;

use super::cron::PlanSchedule;
use super::{format_utc, parse_utc};

#[derive(Debug, Clone, Default, Serialize)]
pub struct LegacyPlanImportReport {
    pub imported_plans: u32,
    pub imported_items: u32,
    pub already_imported_plans: u32,
    pub skipped_plans: u32,
    pub skipped_source_items: u32,
    pub issues: Vec<LegacyPlanImportIssue>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LegacyPlanImportIssue {
    pub legacy_plan_id: String,
    pub legacy_item_id: Option<String>,
    pub target: Option<String>,
    pub code: String,
    pub message: String,
}

impl LegacyPlanImportReport {
    fn issue(
        &mut self,
        legacy_plan_id: &str,
        legacy_item_id: Option<&str>,
        target: Option<&str>,
        code: &str,
        message: impl Into<String>,
    ) {
        let message = message.into();
        warn!("旧计划迁移 {legacy_plan_id} [{code}]: {message}");
        self.issues.push(LegacyPlanImportIssue {
            legacy_plan_id: legacy_plan_id.to_string(),
            legacy_item_id: legacy_item_id.map(str::to_string),
            target: target.map(str::to_string),
            code: code.to_string(),
            message,
        });
    }
}

struct NewPlanItem {
    item_id: String,
    task_type: TaskType,
    mode: Mode,
    target: String,
    repeat_count: u32,
    max_attempts: u32,
    metric_ids: Vec<String>,
}

pub async fn import_legacy_plans(pool: &SqlitePool) -> Result<LegacyPlanImportReport, ApiError> {
    import_legacy_plans_at(pool, Utc::now()).await
}

pub async fn import_legacy_plans_at(
    pool: &SqlitePool,
    now: DateTime<Utc>,
) -> Result<LegacyPlanImportReport, ApiError> {
    let mut report = LegacyPlanImportReport::default();
    let has_plans: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'task_plans'",
    )
    .fetch_one(pool)
    .await
    .map_err(ApiError::from)?;
    let has_items: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'task_plan_items'",
    )
    .fetch_one(pool)
    .await
    .map_err(ApiError::from)?;
    if has_plans == 0 || has_items == 0 {
        return Ok(report);
    }
    let mut transaction = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(ApiError::from)?;
    let plan_rows = sqlx::query(
        "SELECT id, user_id, name, description, cron_expression, enabled, last_run_at, created_at, updated_at FROM task_plans ORDER BY created_at, id",
    )
    .fetch_all(&mut *transaction)
    .await
    .map_err(ApiError::from)?;
    for plan_row in plan_rows {
        import_plan_row(&mut transaction, &mut report, &plan_row, now).await?;
    }
    transaction.commit().await.map_err(ApiError::from)?;
    Ok(report)
}

async fn import_plan_row(
    transaction: &mut Transaction<'_, Sqlite>,
    report: &mut LegacyPlanImportReport,
    plan_row: &sqlx::sqlite::SqliteRow,
    now: DateTime<Utc>,
) -> Result<(), ApiError> {
    let legacy_plan_id: String = plan_row.try_get("id").map_err(ApiError::from)?;
    let plan_id = format!("pln_{legacy_plan_id}");
    let existing: Option<i64> = sqlx::query_scalar("SELECT 1 FROM v2_plan WHERE id = ?")
        .bind(&plan_id)
        .fetch_optional(&mut **transaction)
        .await
        .map_err(ApiError::from)?;
    if existing.is_some() {
        report.already_imported_plans += 1;
        return Ok(());
    }
    let user_id: String = plan_row.try_get("user_id").map_err(ApiError::from)?;
    let legacy_name: String = plan_row.try_get("name").map_err(ApiError::from)?;
    if legacy_name.trim().is_empty() {
        report.skipped_plans += 1;
        report.issue(
            &legacy_plan_id,
            None,
            None,
            "plan_invalid_name",
            "legacy plan name is empty",
        );
        return Ok(());
    }
    let description: Option<String> = plan_row.try_get("description").map_err(ApiError::from)?;
    if description
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty())
    {
        report.issue(
            &legacy_plan_id,
            None,
            None,
            "plan_description_dropped",
            "v2 plans do not store a description",
        );
    }
    let cron_expression: Option<String> = plan_row
        .try_get("cron_expression")
        .map_err(ApiError::from)?;
    let schedule = match cron_expression {
        None => None,
        Some(expression) => {
            let trimmed = expression.trim();
            if trimmed.is_empty() {
                report.skipped_plans += 1;
                report.issue(
                    &legacy_plan_id,
                    None,
                    None,
                    "plan_invalid_cron",
                    "legacy cron expression is empty",
                );
                return Ok(());
            }
            let schedule = Schedule {
                cron: trimmed.to_string(),
                timezone: "UTC".to_string(),
            };
            let valid = PlanSchedule::parse(&schedule).and_then(|parsed| parsed.validate(now));
            if let Err(error) = valid {
                report.skipped_plans += 1;
                report.issue(
                    &legacy_plan_id,
                    None,
                    None,
                    "plan_invalid_cron",
                    format!("legacy cron expression cannot be scheduled: {error}"),
                );
                return Ok(());
            }
            Some(schedule)
        }
    };
    let enabled: i64 = plan_row.try_get("enabled").map_err(ApiError::from)?;
    let legacy_created: String = plan_row.try_get("created_at").map_err(ApiError::from)?;
    let legacy_updated: String = plan_row.try_get("updated_at").map_err(ApiError::from)?;
    let legacy_last_run: Option<String> =
        plan_row.try_get("last_run_at").map_err(ApiError::from)?;
    let created_at = match parse_utc(&legacy_created) {
        Some(value) => value,
        None => {
            report.issue(
                &legacy_plan_id,
                None,
                None,
                "plan_invalid_timestamp",
                "legacy created_at is invalid and was replaced with the import time",
            );
            now
        }
    };
    let mut updated_at = match parse_utc(&legacy_updated) {
        Some(value) => value,
        None => {
            report.issue(
                &legacy_plan_id,
                None,
                None,
                "plan_invalid_timestamp",
                "legacy updated_at is invalid and was replaced with the import time",
            );
            now
        }
    };
    if let Some(last_run) = legacy_last_run.as_deref().and_then(parse_utc) {
        if last_run > updated_at {
            updated_at = last_run;
        }
    }

    let item_rows = sqlx::query(
        "SELECT id, task_type, urls, options, repeat_count FROM task_plan_items WHERE plan_id = ? ORDER BY order_index ASC, id ASC",
    )
    .bind(&legacy_plan_id)
    .fetch_all(&mut **transaction)
    .await
    .map_err(ApiError::from)?;
    if item_rows.is_empty() {
        report.skipped_plans += 1;
        report.issue(
            &legacy_plan_id,
            None,
            None,
            "plan_no_items",
            "legacy plan has no items",
        );
        return Ok(());
    }
    let mut items: Vec<NewPlanItem> = Vec::new();
    for item_row in &item_rows {
        import_item_row(transaction, report, &legacy_plan_id, item_row, &mut items).await?;
    }
    if items.is_empty() {
        report.skipped_plans += 1;
        report.issue(
            &legacy_plan_id,
            None,
            None,
            "plan_no_valid_items",
            "legacy plan has no valid item to migrate",
        );
        return Ok(());
    }

    let cron_expression = schedule.as_ref().map(|value| value.cron.as_str());
    let cron_timezone = schedule.as_ref().map(|value| value.timezone.as_str());
    sqlx::query(
        "INSERT INTO v2_plan (id, user_id, name, enabled, cron_expression, cron_timezone, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&plan_id)
    .bind(&user_id)
    .bind(&legacy_name)
    .bind(i64::from(enabled != 0))
    .bind(cron_expression)
    .bind(cron_timezone)
    .bind(format_utc(created_at))
    .bind(format_utc(updated_at))
    .execute(&mut **transaction)
    .await
    .map_err(ApiError::from)?;
    let item_created_at = format_utc(now);
    for (order_index, item) in items.iter().enumerate() {
        let metric_ids_json = serde_json::to_string(&item.metric_ids)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        sqlx::query(
            "INSERT INTO v2_plan_item (id, plan_id, task_type, mode, target, repeat_count, max_attempts, metric_ids_json, order_index, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&item.item_id)
        .bind(&plan_id)
        .bind(enum_text(&item.task_type)?)
        .bind(enum_text(&item.mode)?)
        .bind(&item.target)
        .bind(i64::from(item.repeat_count))
        .bind(i64::from(item.max_attempts))
        .bind(metric_ids_json)
        .bind(order_index as i64)
        .bind(&item_created_at)
        .execute(&mut **transaction)
        .await
        .map_err(ApiError::from)?;
    }
    report.imported_plans += 1;
    report.imported_items += items.len() as u32;
    Ok(())
}

fn enum_text<T: serde::Serialize>(value: &T) -> Result<String, ApiError> {
    let serialized =
        serde_json::to_string(value).map_err(|error| ApiError::internal(error.to_string()))?;
    Ok(serialized.trim_matches('"').to_string())
}

async fn import_item_row(
    _transaction: &mut Transaction<'_, Sqlite>,
    report: &mut LegacyPlanImportReport,
    legacy_plan_id: &str,
    item_row: &sqlx::sqlite::SqliteRow,
    items: &mut Vec<NewPlanItem>,
) -> Result<(), ApiError> {
    let legacy_item_id: String = item_row.try_get("id").map_err(ApiError::from)?;
    let task_type_text: String = item_row.try_get("task_type").map_err(ApiError::from)?;
    let task_type = match serde_json::from_value::<TaskType>(json!(task_type_text)) {
        Ok(task_type) => task_type,
        Err(_) => {
            report.skipped_source_items += 1;
            report.issue(
                legacy_plan_id,
                Some(&legacy_item_id),
                None,
                "item_invalid_task_type",
                format!("legacy task_type {task_type_text} is not supported by v2"),
            );
            return Ok(());
        }
    };
    let repeat_count: i64 = item_row.try_get("repeat_count").map_err(ApiError::from)?;
    if !(1..=100).contains(&repeat_count) {
        report.skipped_source_items += 1;
        report.issue(
            legacy_plan_id,
            Some(&legacy_item_id),
            None,
            "item_invalid_repeat_count",
            format!("legacy repeat_count {repeat_count} is outside 1..=100"),
        );
        return Ok(());
    }
    let urls_raw: String = item_row.try_get("urls").map_err(ApiError::from)?;
    let urls: Vec<String> = match serde_json::from_str(&urls_raw) {
        Ok(urls) => urls,
        Err(_) => {
            report.skipped_source_items += 1;
            report.issue(
                legacy_plan_id,
                Some(&legacy_item_id),
                None,
                "item_invalid_urls",
                "legacy urls field is not a JSON string array",
            );
            return Ok(());
        }
    };
    if urls.is_empty() {
        report.skipped_source_items += 1;
        report.issue(
            legacy_plan_id,
            Some(&legacy_item_id),
            None,
            "item_invalid_urls",
            "legacy urls array is empty",
        );
        return Ok(());
    }
    let options_raw: Option<String> = item_row.try_get("options").map_err(ApiError::from)?;
    let options: Value = match options_raw {
        None => json!({}),
        Some(raw) => match serde_json::from_str::<Value>(&raw) {
            Ok(Value::Null) => json!({}),
            Ok(value) if value.is_object() => value,
            _ => {
                report.skipped_source_items += 1;
                report.issue(
                    legacy_plan_id,
                    Some(&legacy_item_id),
                    None,
                    "item_invalid_options",
                    "legacy options field is not a JSON object",
                );
                return Ok(());
            }
        },
    };
    let mode = legacy_mode(task_type, &options);
    record_unsupported_options(report, legacy_plan_id, &legacy_item_id, &options);
    let Some(metric_ids) = legacy_metric_ids(
        report,
        legacy_plan_id,
        &legacy_item_id,
        task_type,
        mode,
        &options,
    ) else {
        report.skipped_source_items += 1;
        return Ok(());
    };
    let mut imported_target = false;
    for (target_index, target) in urls.iter().enumerate() {
        let request = CreateTaskRequest {
            task_type: Some(task_type),
            mode: Some(mode),
            targets: Some(vec![target.clone()]),
            repeat_count: Some(repeat_count as u32),
            max_attempts: Some(1),
            metric_ids: Some(metric_ids.clone()),
        };
        match resolve_task_request(&request) {
            Ok(resolved) => {
                let Some(resolved_target) = resolved.targets.into_iter().next() else {
                    continue;
                };
                items.push(NewPlanItem {
                    item_id: format!("pit_{legacy_item_id}_{target_index}"),
                    task_type: resolved.task_type,
                    mode: resolved.mode,
                    target: resolved_target,
                    repeat_count: resolved.repeat_count,
                    max_attempts: resolved.max_attempts,
                    metric_ids: resolved.metric_ids,
                });
                imported_target = true;
            }
            Err(MeasurementError::Validation(message)) => {
                report.issue(
                    legacy_plan_id,
                    Some(&legacy_item_id),
                    Some(target),
                    "item_invalid_target",
                    message,
                );
            }
            Err(other) => return Err(ApiError::internal(other.to_string())),
        }
    }
    if !imported_target {
        report.skipped_source_items += 1;
    }
    Ok(())
}

fn legacy_mode(task_type: TaskType, options: &Value) -> Mode {
    if task_type == TaskType::Ping {
        let ping_count = options.get("ping_count").and_then(|value| {
            value.as_u64().or_else(|| {
                value
                    .as_i64()
                    .filter(|count| *count > 0)
                    .map(|count| count as u64)
            })
        });
        if ping_count.is_some_and(|count| count > 20) {
            return Mode::Full;
        }
    }
    Mode::Quick
}

fn record_unsupported_options(
    report: &mut LegacyPlanImportReport,
    legacy_plan_id: &str,
    legacy_item_id: &str,
    options: &Value,
) {
    let Some(map) = options.as_object() else {
        return;
    };
    for key in map.keys() {
        if !matches!(key.as_str(), "metrics" | "ping_count" | "repeat_count") {
            report.issue(
                legacy_plan_id,
                Some(legacy_item_id),
                None,
                "item_unsupported_option",
                format!("legacy option {key} has no v2 equivalent and was dropped"),
            );
        }
    }
    if let Some(value) = map.get("ping_count") {
        let valid = value
            .as_u64()
            .map(|count| (1..=100).contains(&count))
            .or_else(|| value.as_i64().map(|count| (1..=100).contains(&count)))
            .unwrap_or(false);
        if !valid {
            report.issue(
                legacy_plan_id,
                Some(legacy_item_id),
                None,
                "item_invalid_option",
                "legacy options.ping_count is not an integer in 1..=100",
            );
        }
    }
}

fn legacy_metric_name(task_type: TaskType, legacy_name: &str) -> Option<&'static str> {
    match task_type {
        TaskType::Website => match legacy_name {
            "dns_time" => Some("website.dns_ms"),
            "tcp_time" => Some("website.tcp_ms"),
            "tls_time" => Some("website.tls_ms"),
            "ttfb" => Some("website.ttfb_ms"),
            "http_status" => Some("website.response_status"),
            "fcp" => Some("website.fcp_ms"),
            "dom_load" => Some("website.dom_content_loaded_ms"),
            "load_time" => Some("website.load_ms"),
            "total_size" => Some("website.transfer_bytes"),
            "lcp" => Some("website.lcp_ms"),
            "cls" => Some("website.cls"),
            _ => None,
        },
        TaskType::Video => match legacy_name {
            "dns_time" => Some("video.dns_ms"),
            "tcp_time" => Some("video.tcp_ms"),
            "http_status" => Some("video.http_status"),
            _ => None,
        },
        TaskType::Download => match legacy_name {
            "dns_time" => Some("download.dns_ms"),
            "tcp_time" => Some("download.tcp_ms"),
            "tls_time" => Some("download.tls_ms"),
            "ttfb" => Some("download.ttfb_ms"),
            "http_status" => Some("download.response_status"),
            "total_size" => Some("download.transfer_bytes"),
            _ => None,
        },
        TaskType::Ping => None,
    }
}

fn legacy_metric_ids(
    report: &mut LegacyPlanImportReport,
    legacy_plan_id: &str,
    legacy_item_id: &str,
    task_type: TaskType,
    mode: Mode,
    options: &Value,
) -> Option<Vec<String>> {
    let policy = mode_policy(task_type, mode);
    let Some(metrics) = options.get("metrics") else {
        return Some(policy.metric_ids.clone());
    };
    if metrics.is_null() {
        return Some(policy.metric_ids.clone());
    }
    let Some(values) = metrics.as_array() else {
        report.issue(
            legacy_plan_id,
            Some(legacy_item_id),
            None,
            "item_invalid_metrics",
            "legacy options.metrics is not an array",
        );
        return None;
    };
    if values.is_empty() {
        return Some(policy.metric_ids.clone());
    }
    let mut mapped: Vec<String> = Vec::new();
    for value in values {
        let Some(name) = value.as_str() else {
            report.issue(
                legacy_plan_id,
                Some(legacy_item_id),
                None,
                "item_unsupported_metric",
                format!("legacy metric entry {value} is not a string and was dropped"),
            );
            continue;
        };
        match legacy_metric_name(task_type, name) {
            Some(metric_id) if policy.metric_ids.iter().any(|id| id == metric_id) => {
                if !mapped.iter().any(|existing| existing == metric_id) {
                    mapped.push(metric_id.to_string());
                }
            }
            _ => report.issue(
                legacy_plan_id,
                Some(legacy_item_id),
                None,
                "item_unsupported_metric",
                format!("legacy metric {name} has no v2 equivalent for this mode and was dropped"),
            ),
        }
    }
    if mapped.is_empty() {
        Some(policy.metric_ids.clone())
    } else {
        Some(mapped)
    }
}
