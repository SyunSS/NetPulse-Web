use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqlitePool};

use super::error::ApiError;

const CURSOR_PREFIX: &str = "cur_";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventsParams {
    pub after: Option<String>,
    pub limit: Option<u32>,
    pub task_id: Option<String>,
    pub plan_run_id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    s: i64,
    b: u64,
}

#[derive(Debug, Serialize)]
pub struct EventPayload {
    pub status: Option<String>,
    pub error_code: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Event {
    pub sequence: i64,
    pub occurred_at: String,
    #[serde(rename = "type")]
    pub event_type: String,
    pub task_id: Option<String>,
    pub plan_id: Option<String>,
    pub plan_run_id: Option<String>,
    pub item_id: Option<String>,
    pub attempt_id: Option<String>,
    pub sample_id: Option<String>,
    pub payload: EventPayload,
}

#[derive(Debug, Serialize)]
pub struct EventPage {
    pub events: Vec<Event>,
    pub next_cursor: String,
    pub has_more: bool,
}

fn binding(user_id: &str, task_id: Option<&str>, plan_run_id: Option<&str>) -> u64 {
    let mut hasher = DefaultHasher::new();
    user_id.hash(&mut hasher);
    task_id.hash(&mut hasher);
    plan_run_id.hash(&mut hasher);
    hasher.finish()
}

fn encode_cursor(sequence: i64, binding: u64) -> String {
    let raw = serde_json::to_vec(&Cursor {
        s: sequence,
        b: binding,
    })
    .unwrap_or_default();
    format!("{CURSOR_PREFIX}{}", URL_SAFE_NO_PAD.encode(raw))
}

fn decode_cursor(raw: &str) -> Result<Cursor, ApiError> {
    let encoded = raw
        .strip_prefix(CURSOR_PREFIX)
        .ok_or_else(|| ApiError::cursor_invalid("cursor must start with cur_"))?;
    let bytes = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| ApiError::cursor_invalid("cursor is not valid base64url"))?;
    let cursor: Cursor = serde_json::from_slice(&bytes)
        .map_err(|_| ApiError::cursor_invalid("cursor payload is invalid"))?;
    if cursor.s < 0 {
        return Err(ApiError::cursor_invalid("cursor sequence is invalid"));
    }
    Ok(cursor)
}

fn valid_task_id(value: &str) -> bool {
    value.len() > 4
        && value.starts_with("tsk_")
        && value[4..].chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '_' || character == '-'
        })
}

fn valid_run_id(value: &str) -> bool {
    value.len() > 4
        && value.starts_with("run_")
        && value[4..].chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '_' || character == '-'
        })
}

pub async fn read_events(
    pool: &SqlitePool,
    user_id: &str,
    params: EventsParams,
) -> Result<EventPage, ApiError> {
    let limit = params.limit.unwrap_or(100);
    if !(1..=200).contains(&limit) {
        return Err(ApiError::invalid_request("limit must be between 1 and 200"));
    }
    if let Some(task_id) = &params.task_id {
        if !valid_task_id(task_id) {
            return Err(ApiError::invalid_request("task_id is invalid"));
        }
    }
    if let Some(plan_run_id) = &params.plan_run_id {
        if !valid_run_id(plan_run_id) {
            return Err(ApiError::invalid_request("plan_run_id is invalid"));
        }
    }
    let filter_binding = binding(
        user_id,
        params.task_id.as_deref(),
        params.plan_run_id.as_deref(),
    );
    let after_sequence = match params.after.as_deref() {
        Some(raw) => {
            let cursor = decode_cursor(raw)?;
            if cursor.b != filter_binding {
                return Err(ApiError::cursor_invalid(
                    "cursor is bound to a different filter",
                ));
            }
            cursor.s
        }
        None => 0,
    };
    let rows = sqlx::query(
        "SELECT e.sequence, e.occurred_at, e.event_type, e.task_id, e.plan_id, e.plan_run_id, e.item_id, e.attempt_id, e.sample_id, e.payload_json FROM v2_event e LEFT JOIN v2_task t ON t.id = e.task_id LEFT JOIN v2_plan_run r ON r.id = e.plan_run_id LEFT JOIN v2_plan p ON p.id = COALESCE(e.plan_id, r.plan_id) WHERE e.sequence > ? AND (t.user_id = ? OR (e.task_id IS NULL AND p.user_id = ?)) AND (? IS NULL OR e.task_id = ?) AND (? IS NULL OR e.plan_run_id = ?) ORDER BY e.sequence ASC LIMIT ?",
    )
    .bind(after_sequence)
    .bind(user_id)
    .bind(user_id)
    .bind(params.task_id.as_deref())
    .bind(params.task_id.as_deref())
    .bind(params.plan_run_id.as_deref())
    .bind(params.plan_run_id.as_deref())
    .bind(i64::from(limit) + 1)
    .fetch_all(pool)
    .await
    .map_err(ApiError::from)?;
    let has_more = rows.len() > limit as usize;
    let mut events = Vec::with_capacity(rows.len().min(limit as usize));
    let mut last_sequence = after_sequence;
    for row in rows.into_iter().take(limit as usize) {
        let sequence: i64 = row.try_get("sequence").map_err(ApiError::from)?;
        let payload_json: String = row.try_get("payload_json").map_err(ApiError::from)?;
        let payload: serde_json::Value = serde_json::from_str(&payload_json)
            .map_err(|_| ApiError::internal("stored event payload is invalid"))?;
        events.push(Event {
            sequence,
            occurred_at: row.try_get("occurred_at").map_err(ApiError::from)?,
            event_type: row.try_get("event_type").map_err(ApiError::from)?,
            task_id: row.try_get("task_id").map_err(ApiError::from)?,
            plan_id: row.try_get("plan_id").map_err(ApiError::from)?,
            plan_run_id: row.try_get("plan_run_id").map_err(ApiError::from)?,
            item_id: row.try_get("item_id").map_err(ApiError::from)?,
            attempt_id: row.try_get("attempt_id").map_err(ApiError::from)?,
            sample_id: row.try_get("sample_id").map_err(ApiError::from)?,
            payload: EventPayload {
                status: payload
                    .get("status")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string),
                error_code: payload
                    .get("error_code")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string),
            },
        });
        last_sequence = sequence;
    }
    Ok(EventPage {
        events,
        next_cursor: encode_cursor(last_sequence, filter_binding),
        has_more,
    })
}
