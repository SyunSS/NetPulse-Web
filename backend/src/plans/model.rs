use serde::{Deserialize, Deserializer, Serialize};

use crate::measurement::model::{Mode, PlanDetail, Schedule, TaskStatus, TaskType};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanCreateRequest {
    pub name: String,
    pub enabled: Option<bool>,
    pub schedule: Option<Schedule>,
    pub items: Vec<PlanItemInput>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanItemInput {
    pub task_type: TaskType,
    pub mode: Mode,
    pub target: String,
    pub repeat_count: Option<u32>,
    pub max_attempts: Option<u32>,
    pub metric_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanUpdateRequest {
    pub name: Option<String>,
    pub enabled: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_nullable_schedule")]
    pub schedule: Option<Option<Schedule>>,
    pub items: Option<Vec<PlanItemInput>>,
}

fn deserialize_nullable_schedule<'de, D>(
    deserializer: D,
) -> Result<Option<Option<Schedule>>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::<Schedule>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanPage {
    pub items: Vec<PlanDetail>,
    pub page: u32,
    pub page_size: u32,
    pub total: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanRun {
    pub plan_run_id: String,
    pub plan_id: String,
    pub trigger: String,
    pub status: TaskStatus,
    pub scheduled_at: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub created_at: String,
    pub task_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanRunDetail {
    pub run: PlanRun,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanRunPage {
    pub items: Vec<PlanRun>,
    pub page: u32,
    pub page_size: u32,
    pub total: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanRunCreateRequest {
    pub trigger: String,
}

#[derive(Debug, Clone)]
pub struct ResolvedPlanItem {
    pub task_type: TaskType,
    pub mode: Mode,
    pub target: String,
    pub repeat_count: u32,
    pub max_attempts: u32,
    pub metric_ids: Vec<String>,
}
