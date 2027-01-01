use std::sync::OnceLock;

use super::model::{Catalog, MetricDefinition, Mode, ModeKey, ModePolicy, TaskType};

pub const CATALOG_JSON: &str = include_str!("../../../contracts/metrics.json");

pub fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        serde_json::from_str(CATALOG_JSON).expect("invalid bundled measurement metric catalog")
    })
}

pub fn mode_policy(task_type: TaskType, mode: Mode) -> &'static ModePolicy {
    let key = ModeKey::from_task(task_type, mode);
    catalog()
        .modes
        .iter()
        .find(|policy| policy.mode == key)
        .expect("measurement catalog mode policy missing")
}

pub fn definition(metric_id: &str) -> Option<&'static MetricDefinition> {
    catalog()
        .metrics
        .iter()
        .find(|metric| metric.metric_id == metric_id)
}

pub fn mode_definitions(task_type: TaskType, mode: Mode) -> Vec<&'static MetricDefinition> {
    let policy = mode_policy(task_type, mode);
    policy
        .metric_ids
        .iter()
        .map(|metric_id| definition(metric_id).expect("mode metric definition missing"))
        .collect()
}
