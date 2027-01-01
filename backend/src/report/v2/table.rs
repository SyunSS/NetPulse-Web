use serde::Serialize;

use crate::measurement::model::{
    Artifact, Attempt, Item, PlaybackSummary, ResultSet, ResultSummary, Sample, Task,
};

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Cell {
    Null,
    Text(String),
    Number(f64),
    Unsigned(u64),
    Bool(bool),
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Column {
    pub(crate) key: &'static str,
    pub(crate) header: &'static str,
}

#[derive(Debug)]
pub(crate) struct Table {
    pub(crate) name: &'static str,
    pub(crate) columns: Vec<Column>,
    pub(crate) rows: Vec<Vec<Cell>>,
}

impl Table {
    pub(crate) fn record_type(&self) -> &'static str {
        match self.name {
            "Summary" => "summary",
            "Tasks" => "task",
            "Items" => "item",
            "Attempts" => "attempt",
            "Samples" => "sample",
            "Artifacts" => "artifact",
            "Requests" => "request",
            "Events" => "event",
            "Definitions" => "definition",
            other => other,
        }
    }
}

pub(crate) fn build_tables(result: &ResultSet) -> Vec<Table> {
    vec![
        summary_table(result),
        tasks_table(result),
        items_table(result),
        attempts_table(result),
        samples_table(result),
        artifacts_table(result),
        requests_table(result),
        events_table(result),
        definitions_table(result),
    ]
}

fn summary_table(result: &ResultSet) -> Table {
    let mut rows = vec![summary_row(
        "scope",
        &result.scope_id,
        None,
        &result.summary,
    )];
    for task_result in &result.tasks {
        let summary = ResultSummary {
            execution: task_result.task.execution.clone(),
            completeness: task_result.task.completeness.clone(),
            playback: task_result.task.playback.clone(),
        };
        rows.push(summary_row(
            "task",
            &result.scope_id,
            Some(&task_result.task),
            &summary,
        ));
    }
    Table {
        name: "Summary",
        columns: vec![
            col("record_scope", "record_scope"),
            col("scope_id", "scope_id"),
            col("task_id", "task_id"),
            col("task_type", "task_type"),
            col("task_status", "task_status"),
            col("planned", "planned"),
            col("not_started", "not_started"),
            col("running", "running"),
            col("completed", "completed"),
            col("failed", "failed"),
            col("cancelled", "cancelled"),
            col("completeness_numerator", "completeness_numerator"),
            col("completeness_denominator", "completeness_denominator"),
            col("completeness_rate", "completeness_rate"),
            col("playback_played", "playback_played"),
            col("playback_failed", "playback_failed"),
            col("playback_blocked", "playback_blocked"),
            col("playback_not_started", "playback_not_started"),
            col("playback_denominator", "playback_denominator"),
            col("playback_rate", "playback_rate"),
        ],
        rows,
    }
}

fn summary_row(
    record_scope: &str,
    scope_id: &str,
    task: Option<&Task>,
    summary: &ResultSummary,
) -> Vec<Cell> {
    let execution = &summary.execution;
    let completeness = &summary.completeness;
    let playback = summary.playback.as_ref();
    vec![
        text(record_scope),
        text(scope_id),
        task.map_or(Cell::Null, |value| text(&value.task_id)),
        task.map_or(Cell::Null, |value| contract_text(&value.task_type)),
        task.map_or(Cell::Null, |value| contract_text(&value.status)),
        count(execution.planned),
        count(execution.not_started),
        count(execution.running),
        count(execution.completed),
        count(execution.failed),
        count(execution.cancelled),
        count(completeness.numerator),
        count(completeness.denominator),
        optional_number(completeness.rate),
        playback.map_or(Cell::Null, |value| count(value.played)),
        playback.map_or(Cell::Null, |value| count(value.failed)),
        playback.map_or(Cell::Null, |value| count(value.blocked)),
        playback.map_or(Cell::Null, |value| count(value.not_started)),
        playback.map_or(Cell::Null, |value| count(value.denominator)),
        playback.map_or(Cell::Null, |value| optional_number(value.rate)),
    ]
}

fn tasks_table(result: &ResultSet) -> Table {
    let mut rows = Vec::new();
    for task_result in &result.tasks {
        let task = &task_result.task;
        rows.push(vec![
            text(&result.scope_id),
            text(&task.task_id),
            contract_text(&task.task_type),
            contract_text(&task.mode),
            count(task.target_count),
            count(task.repeat_count),
            count(task.max_attempts),
            json_text(&task.metric_ids),
            contract_text(&task.status),
            text(&task.created_at),
            optional_text(&task.started_at),
            optional_text(&task.finished_at),
            optional_text(&task.plan_id),
            optional_text(&task.plan_run_id),
            count(task.execution.planned),
            count(task.execution.not_started),
            count(task.execution.running),
            count(task.execution.completed),
            count(task.execution.failed),
            count(task.execution.cancelled),
            count(task.completeness.numerator),
            count(task.completeness.denominator),
            optional_number(task.completeness.rate),
            playback_cell(task.playback.as_ref(), |value| count(value.played)),
            playback_cell(task.playback.as_ref(), |value| count(value.failed)),
            playback_cell(task.playback.as_ref(), |value| count(value.blocked)),
            playback_cell(task.playback.as_ref(), |value| count(value.not_started)),
            playback_cell(task.playback.as_ref(), |value| count(value.denominator)),
            playback_cell(task.playback.as_ref(), |value| optional_number(value.rate)),
        ]);
    }
    Table {
        name: "Tasks",
        columns: vec![
            col("scope_id", "scope_id"),
            col("task_id", "task_id"),
            col("task_type", "task_type"),
            col("mode", "mode"),
            col("target_count", "target_count"),
            col("repeat_count", "repeat_count"),
            col("max_attempts", "max_attempts"),
            col("metric_ids", "metric_ids"),
            col("status", "status"),
            col("created_at", "created_at"),
            col("started_at", "started_at"),
            col("finished_at", "finished_at"),
            col("plan_id", "plan_id"),
            col("plan_run_id", "plan_run_id"),
            col("planned", "planned"),
            col("not_started", "not_started"),
            col("running", "running"),
            col("completed", "completed"),
            col("failed", "failed"),
            col("cancelled", "cancelled"),
            col("completeness_numerator", "completeness_numerator"),
            col("completeness_denominator", "completeness_denominator"),
            col("completeness_rate", "completeness_rate"),
            col("playback_played", "playback_played"),
            col("playback_failed", "playback_failed"),
            col("playback_blocked", "playback_blocked"),
            col("playback_not_started", "playback_not_started"),
            col("playback_denominator", "playback_denominator"),
            col("playback_rate", "playback_rate"),
        ],
        rows,
    }
}

fn items_table(result: &ResultSet) -> Table {
    let mut rows = Vec::new();
    for task_result in &result.tasks {
        for item in &task_result.items {
            rows.push(item_row(&result.scope_id, &task_result.task.task_id, item));
        }
    }
    Table {
        name: "Items",
        columns: vec![
            col("scope_id", "scope_id"),
            col("task_id", "task_id"),
            col("item_id", "item_id"),
            col("target", "target"),
            col("repeat_index", "repeat_index"),
            col("latest_attempt_id", "latest_attempt_id"),
        ],
        rows,
    }
}

fn item_row(scope_id: &str, task_id: &str, item: &Item) -> Vec<Cell> {
    vec![
        text(scope_id),
        text(task_id),
        text(&item.item_id),
        text(&item.target),
        count(item.repeat_index),
        optional_text(&item.latest_attempt_id),
    ]
}

fn attempts_table(result: &ResultSet) -> Table {
    let mut rows = Vec::new();
    for task_result in &result.tasks {
        for item in &task_result.items {
            for attempt in &item.attempts {
                rows.push(attempt_row(
                    &result.scope_id,
                    &task_result.task.task_id,
                    item,
                    attempt,
                ));
            }
        }
    }
    Table {
        name: "Attempts",
        columns: vec![
            col("scope_id", "scope_id"),
            col("task_id", "task_id"),
            col("item_id", "item_id"),
            col("target", "target"),
            col("repeat_index", "repeat_index"),
            col("attempt_id", "attempt_id"),
            col("sequence", "sequence"),
            col("kind", "kind"),
            col("retry_of_attempt_id", "retry_of_attempt_id"),
            col("status", "status"),
            col("validity", "validity"),
            col("invalid_reasons", "invalid_reasons"),
            col("playback_state", "playback_state"),
            col("play_success", "play_success"),
            col("playback_ended", "playback_ended"),
            col("playback_canceled", "playback_canceled"),
            col("startup_evidence", "startup_evidence"),
            col("started_at", "started_at"),
            col("finished_at", "finished_at"),
            col("error_code", "error_code"),
            col("error_message", "error_message"),
        ],
        rows,
    }
}

fn attempt_row(scope_id: &str, task_id: &str, item: &Item, attempt: &Attempt) -> Vec<Cell> {
    let playback = attempt.playback.as_ref();
    vec![
        text(scope_id),
        text(task_id),
        text(&item.item_id),
        text(&item.target),
        count(item.repeat_index),
        text(&attempt.attempt_id),
        count(attempt.sequence),
        text(&attempt.kind),
        optional_text(&attempt.retry_of_attempt_id),
        contract_text(&attempt.status),
        contract_text(&attempt.validity),
        json_text(&attempt.invalid_reasons),
        playback.map_or(Cell::Null, |value| contract_text(&value.state)),
        playback.map_or(Cell::Null, |value| Cell::Bool(value.play_success)),
        playback.map_or(Cell::Null, |value| Cell::Bool(value.ended)),
        playback.map_or(Cell::Null, |value| Cell::Bool(value.canceled)),
        playback.map_or(Cell::Null, |value| {
            value
                .startup_evidence
                .map_or(Cell::Null, |evidence| contract_text(&evidence))
        }),
        text(&attempt.started_at),
        optional_text(&attempt.finished_at),
        attempt
            .error
            .as_ref()
            .map_or(Cell::Null, |value| text(&value.code)),
        attempt
            .error
            .as_ref()
            .map_or(Cell::Null, |value| text(&value.message)),
    ]
}

fn samples_table(result: &ResultSet) -> Table {
    let mut rows = Vec::new();
    for task_result in &result.tasks {
        for item in &task_result.items {
            for attempt in &item.attempts {
                for sample in &attempt.samples {
                    rows.push(sample_row(
                        &result.scope_id,
                        &task_result.task.task_id,
                        &item.item_id,
                        &attempt.attempt_id,
                        sample,
                    ));
                }
            }
        }
    }
    Table {
        name: "Samples",
        columns: vec![
            col("scope_id", "scope_id"),
            col("task_id", "task_id"),
            col("item_id", "item_id"),
            col("attempt_id", "attempt_id"),
            col("sample_id", "sample_id"),
            col("metric_id", "metric_id"),
            col("definition_version", "definition_version"),
            col("status", "status"),
            col("value", "value"),
            col("unit", "unit"),
            col("source_kind", "source_kind"),
            col("source_name", "source_name"),
            col("source_version", "source_version"),
            col("precision_digits", "precision_digits"),
            col("observed_started_at", "observed_started_at"),
            col("observed_ended_at", "observed_ended_at"),
            col("reason_code", "reason_code"),
            col("reason_message", "reason_message"),
        ],
        rows,
    }
}

fn sample_row(
    scope_id: &str,
    task_id: &str,
    item_id: &str,
    attempt_id: &str,
    sample: &Sample,
) -> Vec<Cell> {
    vec![
        text(scope_id),
        text(task_id),
        text(item_id),
        text(attempt_id),
        text(&sample.sample_id),
        text(&sample.metric_id),
        text(&sample.definition_version),
        contract_text(&sample.status),
        optional_number(sample.value),
        contract_text(&sample.unit),
        contract_text(&sample.source.kind),
        text(&sample.source.name),
        optional_text(&sample.source.version),
        count(sample.precision_digits),
        text(&sample.observed_window.started_at),
        text(&sample.observed_window.ended_at),
        sample
            .reason
            .as_ref()
            .map_or(Cell::Null, |value| contract_text(&value.code)),
        sample
            .reason
            .as_ref()
            .map_or(Cell::Null, |value| optional_text(&value.message)),
    ]
}

fn artifacts_table(result: &ResultSet) -> Table {
    let mut rows = Vec::new();
    for task_result in &result.tasks {
        for item in &task_result.items {
            for attempt in &item.attempts {
                for artifact in &attempt.artifacts {
                    rows.push(artifact_row(
                        &result.scope_id,
                        &task_result.task.task_id,
                        &item.item_id,
                        &attempt.attempt_id,
                        artifact,
                    ));
                }
            }
        }
    }
    Table {
        name: "Artifacts",
        columns: vec![
            col("scope_id", "scope_id"),
            col("task_id", "task_id"),
            col("item_id", "item_id"),
            col("attempt_id", "attempt_id"),
            col("artifact_id", "artifact_id"),
            col("kind", "kind"),
            col("created_at", "created_at"),
            col("captured_started_at", "captured_started_at"),
            col("captured_ended_at", "captured_ended_at"),
            col("visibility", "visibility"),
            col("media_type", "media_type"),
            col("storage_key", "storage_key"),
            col("size_bytes", "size_bytes"),
            col("sha256", "sha256"),
        ],
        rows,
    }
}

fn artifact_row(
    scope_id: &str,
    task_id: &str,
    item_id: &str,
    attempt_id: &str,
    artifact: &Artifact,
) -> Vec<Cell> {
    vec![
        text(scope_id),
        text(task_id),
        text(item_id),
        text(attempt_id),
        text(&artifact.artifact_id),
        contract_text(&artifact.kind),
        text(&artifact.created_at),
        text(&artifact.captured_window.started_at),
        text(&artifact.captured_window.ended_at),
        contract_text(&artifact.visibility),
        optional_text(&artifact.media_type),
        optional_text(&artifact.storage_key),
        optional_unsigned(artifact.size_bytes),
        optional_text(&artifact.sha256),
    ]
}

fn requests_table(result: &ResultSet) -> Table {
    let mut rows = Vec::new();
    for task_result in &result.tasks {
        for item in &task_result.items {
            for attempt in &item.attempts {
                for artifact in &attempt.artifacts {
                    for request in artifact.requests.iter().flatten() {
                        rows.push(vec![
                            text(&result.scope_id),
                            text(&task_result.task.task_id),
                            text(&item.item_id),
                            text(&attempt.attempt_id),
                            text(&artifact.artifact_id),
                            text(&request.request_id),
                            optional_unsigned(request.status.map(u64::from)),
                            optional_unsigned(request.bytes),
                            optional_number(request.duration_ms),
                            text(&request.resource_type),
                        ]);
                    }
                }
            }
        }
    }
    Table {
        name: "Requests",
        columns: vec![
            col("scope_id", "scope_id"),
            col("task_id", "task_id"),
            col("item_id", "item_id"),
            col("attempt_id", "attempt_id"),
            col("artifact_id", "artifact_id"),
            col("request_id", "request_id"),
            col("status", "status"),
            col("bytes", "bytes"),
            col("duration_ms", "duration_ms"),
            col("resource_type", "resource_type"),
        ],
        rows,
    }
}

fn events_table(result: &ResultSet) -> Table {
    let mut rows = Vec::new();
    for task_result in &result.tasks {
        for item in &task_result.items {
            for attempt in &item.attempts {
                for (index, event) in attempt.events.iter().enumerate() {
                    rows.push(vec![
                        text(&result.scope_id),
                        text(&task_result.task.task_id),
                        text(&item.item_id),
                        text(&attempt.attempt_id),
                        Cell::Unsigned(index as u64),
                        Cell::Number(event.at_ms),
                        contract_text(&event.kind),
                        contract_text(&event.source.kind),
                        text(&event.source.name),
                        optional_text(&event.source.version),
                        optional_text(&event.detail),
                        json_text(&event.metric_ids),
                    ]);
                }
            }
        }
    }
    Table {
        name: "Events",
        columns: vec![
            col("scope_id", "scope_id"),
            col("task_id", "task_id"),
            col("item_id", "item_id"),
            col("attempt_id", "attempt_id"),
            col("event_index", "event_index"),
            col("at_ms", "at_ms"),
            col("kind", "kind"),
            col("source_kind", "source_kind"),
            col("source_name", "source_name"),
            col("source_version", "source_version"),
            col("detail", "detail"),
            col("metric_ids", "metric_ids"),
        ],
        rows,
    }
}

fn definitions_table(result: &ResultSet) -> Table {
    Table {
        name: "Definitions",
        columns: vec![col("metric_id", "metric_id"), col("version", "version")],
        rows: result
            .definitions
            .iter()
            .map(|reference| vec![text(&reference.metric_id), text(&reference.version)])
            .collect(),
    }
}

fn playback_cell(
    playback: Option<&PlaybackSummary>,
    map: impl FnOnce(&PlaybackSummary) -> Cell,
) -> Cell {
    playback.map_or(Cell::Null, map)
}

fn col(key: &'static str, header: &'static str) -> Column {
    Column { key, header }
}

fn text(value: &str) -> Cell {
    Cell::Text(value.to_string())
}

fn optional_text(value: &Option<String>) -> Cell {
    value.as_deref().map_or(Cell::Null, text)
}

fn optional_number(value: Option<f64>) -> Cell {
    value.map_or(Cell::Null, Cell::Number)
}

fn optional_unsigned(value: Option<u64>) -> Cell {
    value.map_or(Cell::Null, Cell::Unsigned)
}

fn count(value: impl Into<u64>) -> Cell {
    Cell::Unsigned(value.into())
}

fn contract_text<T: Serialize>(value: &T) -> Cell {
    let serialized = serde_json::to_value(value).expect("contract enum must serialize");
    Cell::Text(
        serialized
            .as_str()
            .expect("contract enum must serialize as a string")
            .to_string(),
    )
}

fn json_text<T: Serialize>(value: &T) -> Cell {
    Cell::Text(serde_json::to_string(value).expect("contract array must serialize"))
}
