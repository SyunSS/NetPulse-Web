pub mod cron;
pub mod legacy;
pub mod lifecycle;
pub mod model;
pub mod repository;
pub mod scheduler;

#[cfg(test)]
mod tests;

pub use legacy::{
    import_legacy_plans, import_legacy_plans_at, LegacyPlanImportIssue, LegacyPlanImportReport,
};

use chrono::{DateTime, SecondsFormat, Utc};

pub fn format_utc(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub fn parse_utc(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|parsed| parsed.with_timezone(&Utc))
}

pub fn new_plan_id() -> String {
    format!("pln_{}", uuid::Uuid::new_v4().simple())
}

pub fn new_plan_item_id() -> String {
    format!("pit_{}", uuid::Uuid::new_v4().simple())
}

pub fn new_plan_run_id() -> String {
    format!("run_{}", uuid::Uuid::new_v4().simple())
}
