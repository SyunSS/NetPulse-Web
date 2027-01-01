use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use sqlx::{Row, SqlitePool};
use tokio::task::JoinHandle;
use tracing::warn;

use crate::measurement::model::Schedule;
use crate::v2::error::ApiError;
use crate::v2::executor::TaskExecutor;

use super::cron::PlanSchedule;
use super::lifecycle::{self, ScheduledOutcome};
use super::{format_utc, parse_utc};

pub const RECONCILE_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Default)]
pub struct TickOutcome {
    pub reconciled: usize,
    pub started: usize,
    pub busy_skipped: usize,
    pub next_wake: Option<DateTime<Utc>>,
}

async fn scheduled_plans(pool: &SqlitePool) -> Result<Vec<(String, Schedule)>, ApiError> {
    let rows = sqlx::query(
        "SELECT id, cron_expression, cron_timezone FROM v2_plan WHERE enabled = 1 AND cron_expression IS NOT NULL AND cron_timezone IS NOT NULL ORDER BY created_at, id",
    )
    .fetch_all(pool)
    .await
    .map_err(ApiError::from)?;
    let mut plans = Vec::with_capacity(rows.len());
    for row in rows {
        let plan_id: String = row.try_get("id").map_err(ApiError::from)?;
        let cron: String = row.try_get("cron_expression").map_err(ApiError::from)?;
        let timezone: String = row.try_get("cron_timezone").map_err(ApiError::from)?;
        plans.push((plan_id, Schedule { cron, timezone }));
    }
    Ok(plans)
}

async fn next_wake_for_plan(
    pool: &SqlitePool,
    plan_id: &str,
    schedule: &Schedule,
    now: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    let parsed = match PlanSchedule::parse(schedule) {
        Ok(parsed) => parsed,
        Err(error) => {
            warn!("计划 {plan_id} 的调度表达式无效: {error}");
            return None;
        }
    };
    let row = sqlx::query(
        "SELECT created_at, updated_at, (SELECT MAX(r.scheduled_at) FROM v2_plan_run r WHERE r.plan_id = p.id AND r.trigger_kind = 'scheduled') AS last_scheduled FROM v2_plan p WHERE p.id = ?",
    )
    .bind(plan_id)
    .fetch_optional(pool)
    .await
    .ok()??;
    let created_at: String = row.try_get("created_at").ok()?;
    let updated_at: String = row.try_get("updated_at").ok()?;
    let last_scheduled: Option<String> = row.try_get("last_scheduled").ok()?;
    let mut anchor = parse_utc(&updated_at).unwrap_or(now);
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
    let base = anchor.max(now);
    parsed.next_after(base)
}

pub async fn tick(
    pool: &SqlitePool,
    executor: Option<&Arc<dyn TaskExecutor>>,
    now: DateTime<Utc>,
) -> Result<TickOutcome, ApiError> {
    let now_text = format_utc(now);
    let mut outcome = TickOutcome {
        reconciled: lifecycle::reconcile_runs(pool, &now_text).await?,
        ..TickOutcome::default()
    };
    let plans = scheduled_plans(pool).await?;
    let mut next_wake: Option<DateTime<Utc>> = None;
    for (plan_id, schedule) in &plans {
        if let Some(executor) = executor {
            match lifecycle::process_due_plan(pool, executor, plan_id, now, &now_text).await {
                Ok(ScheduledOutcome::Started) => outcome.started += 1,
                Ok(ScheduledOutcome::BusySkipped) => outcome.busy_skipped += 1,
                Ok(ScheduledOutcome::NotDue) | Ok(ScheduledOutcome::AlreadyHandled) => {}
                Err(error) => {
                    warn!("计划 {plan_id} 到期处理失败: {error}");
                }
            }
        }
        if let Some(next) = next_wake_for_plan(pool, plan_id, schedule, now).await {
            next_wake = Some(match next_wake {
                Some(current) => current.min(next),
                None => next,
            });
        }
    }
    outcome.next_wake = next_wake;
    Ok(outcome)
}

pub fn spawn(pool: SqlitePool, executor: Option<Arc<dyn TaskExecutor>>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut next_wake: Option<DateTime<Utc>> = None;
        loop {
            let now = Utc::now();
            let wait = next_wake
                .map(|wake| (wake - now).to_std().unwrap_or_default())
                .unwrap_or_default();
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
            let now = Utc::now();
            match tick(&pool, executor.as_ref(), now).await {
                Ok(outcome) => {
                    let reconcile_wake = now
                        + chrono::Duration::from_std(RECONCILE_INTERVAL)
                            .unwrap_or_else(|_| chrono::Duration::seconds(30));
                    next_wake = Some(
                        outcome
                            .next_wake
                            .map(|next| next.min(reconcile_wake))
                            .unwrap_or(reconcile_wake),
                    );
                }
                Err(error) => {
                    warn!("计划调度 tick 失败: {error}");
                    next_wake = Some(now + chrono::Duration::seconds(30));
                }
            }
        }
    })
}
