use axum::extract::{rejection::JsonRejection, Extension, Path, State};
use axum::http::{header::CACHE_CONTROL, HeaderValue, StatusCode};
use axum::response::Response;
use axum::routing::{delete, get};
use axum::{Json, Router};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ring::digest::{digest, SHA256};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, SqlitePool};
use uuid::Uuid;

use crate::api::v2::success;
use crate::services::auth_service::Claims;
use crate::utils::response::AppState;
use crate::v2::{error::ApiError, now_utc};

const TOKEN_PREFIX: &str = "np_mcp_";
const KEY_LIMIT: i64 = 20;

#[derive(FromRow)]
pub struct Principal {
    pub user_id: String,
    pub scope: String,
}

#[derive(Serialize, FromRow)]
struct KeyInfo {
    id: String,
    name: String,
    scope: String,
    created_at: String,
    prefix: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateKey {
    name: String,
    scope: String,
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v2/mcp-keys", get(list).post(create))
        .route("/api/v2/mcp-keys/:id", delete(revoke))
}

pub async fn authenticate(pool: &SqlitePool, token: &str) -> Result<Principal, ApiError> {
    if !token.starts_with(TOKEN_PREFIX) {
        return Err(ApiError::unauthorized("MCP 密钥无效"));
    }
    sqlx::query_as::<_, Principal>(
        "SELECT k.user_id, k.scope FROM mcp_keys k JOIN users u ON u.id = k.user_id
         WHERE k.token_hash = ?",
    )
    .bind(digest(&SHA256, token.as_bytes()).as_ref().to_vec())
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| ApiError::unauthorized("MCP 密钥无效"))
}

async fn list(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> Result<Response, ApiError> {
    let keys = sqlx::query_as::<_, KeyInfo>(
        "SELECT id, name, scope, created_at, prefix FROM mcp_keys
         WHERE user_id = ? ORDER BY created_at DESC, id DESC",
    )
    .bind(&claims.sub)
    .fetch_all(&state.db)
    .await?;
    Ok(success(StatusCode::OK, keys))
}

async fn create(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    payload: Result<Json<CreateKey>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = payload.map_err(|e| ApiError::invalid_request(e.body_text()))?;
    let name = request.name.trim();
    if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
        return Err(ApiError::invalid_request("密钥名称应为 1 至 64 个可见字符"));
    }
    if !matches!(request.scope.as_str(), "read" | "execute" | "plans") {
        return Err(ApiError::invalid_request("密钥权限无效"));
    }

    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| ApiError::internal("密钥生成失败"))?;
    let token = format!("{TOKEN_PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes));
    let key = KeyInfo {
        id: Uuid::new_v4().to_string(),
        name: name.to_owned(),
        scope: request.scope,
        created_at: now_utc(),
        prefix: token[..TOKEN_PREFIX.len() + 8].to_owned(),
    };
    let result = sqlx::query(
        "INSERT INTO mcp_keys (id, user_id, name, scope, created_at, prefix, token_hash)
         SELECT ?, ?, ?, ?, ?, ?, ? WHERE (SELECT COUNT(*) FROM mcp_keys WHERE user_id = ?) < ?",
    )
    .bind(&key.id)
    .bind(&claims.sub)
    .bind(&key.name)
    .bind(&key.scope)
    .bind(&key.created_at)
    .bind(&key.prefix)
    .bind(digest(&SHA256, token.as_bytes()).as_ref().to_vec())
    .bind(&claims.sub)
    .bind(KEY_LIMIT)
    .execute(&state.db)
    .await?;
    if result.rows_affected() == 0 {
        return Err(ApiError::conflict(format!(
            "每个账号最多创建 {KEY_LIMIT} 个 MCP 密钥"
        )));
    }
    let mut response = success(StatusCode::CREATED, json!({"key": key, "token": token}));
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

async fn revoke(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let result = sqlx::query("DELETE FROM mcp_keys WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(&claims.sub)
        .execute(&state.db)
        .await?;
    if result.rows_affected() == 0 {
        return Err(ApiError::not_found("MCP 密钥不存在"));
    }
    Ok(success(StatusCode::OK, ()))
}
