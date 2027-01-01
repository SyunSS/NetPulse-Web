use axum::body::Body;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Extension, Path, Query, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderValue, Request, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use crate::measurement::model::{CreateTaskRequest, RetryTaskRequest};
use crate::measurement::repository::read_legacy_task;
use crate::services::auth_service::{AuthService, Claims};
use crate::utils::response::AppState;
use crate::v2::error::ApiError;
use crate::v2::{events, lifecycle, now_utc, overview, queries};

#[derive(Serialize)]
struct Success<T: Serialize> {
    request_id: String,
    data: T,
}

fn success<T: Serialize>(status: StatusCode, data: T) -> Response {
    (
        status,
        Json(Success {
            request_id: crate::v2::error::request_id(),
            data,
        }),
    )
        .into_response()
}

fn reject_body(rejection: JsonRejection) -> ApiError {
    ApiError::invalid_request(rejection.body_text())
}

fn reject_query(rejection: QueryRejection) -> ApiError {
    ApiError::invalid_request(rejection.body_text())
}

fn valid_item_id(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("itm_") else {
        return false;
    };
    let mut chars = rest.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphanumeric()
        && chars.all(|character| {
            character.is_ascii_alphanumeric() || character == '_' || character == '-'
        })
}

pub fn v2_routes() -> Router<AppState> {
    Router::new()
        .route("/api/v2/tasks", post(create_task).get(list_tasks))
        .route("/api/v2/tasks/bulk-delete", post(bulk_delete_tasks))
        .route("/api/v2/tasks/:task_id", get(get_task).delete(delete_task))
        .route("/api/v2/tasks/:task_id/results", get(get_task_results))
        .route("/api/v2/tasks/:task_id/export", get(export_task))
        .route("/api/v2/tasks/:task_id/retry", post(retry_task))
        .route("/api/v2/tasks/:task_id/cancel", post(cancel_task))
        .route("/api/v2/metrics", get(get_metrics))
        .route("/api/v2/events", get(get_events))
        .route("/api/v2/legacy/tasks/:legacy_task_id", get(get_legacy_task))
        .route("/api/v2/overview", post(post_overview))
}

pub async fn auth_middleware(
    State(state): State<AppState>,
    mut request: Request<Body>,
    next: Next,
) -> Result<Response, ApiError> {
    let token = request
        .headers()
        .get("Authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    let Some(token) = token else {
        return Err(ApiError::unauthorized("missing bearer token"));
    };
    match AuthService::verify_current_user(&state.db, &state.config, token).await {
        Ok(claims) => {
            request.extensions_mut().insert(claims);
            Ok(next.run(request).await)
        }
        Err(_) => Err(ApiError::unauthorized("token is invalid or expired")),
    }
}

async fn create_task(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    payload: Result<Json<CreateTaskRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = payload.map_err(reject_body)?;
    let detail = lifecycle::create_task(
        &state.db,
        state.task_executor.as_ref(),
        &claims.sub,
        &request,
        &now_utc(),
    )
    .await?;
    Ok(success(StatusCode::CREATED, detail))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskListParams {
    page: Option<u32>,
    page_size: Option<u32>,
}

async fn list_tasks(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    query: Result<Query<TaskListParams>, QueryRejection>,
) -> Result<Response, ApiError> {
    let Query(params) = query.map_err(reject_query)?;
    let (page, page_size) = queries::parse_page(params.page, params.page_size)?;
    let page = queries::task_page(&state.db, &claims.sub, page, page_size).await?;
    Ok(success(StatusCode::OK, page))
}

async fn get_task(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(task_id): Path<String>,
) -> Result<Response, ApiError> {
    let detail = queries::task_detail(&state.db, &claims.sub, &task_id).await?;
    Ok(success(StatusCode::OK, detail))
}

async fn get_task_results(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(task_id): Path<String>,
) -> Result<Response, ApiError> {
    let results = queries::task_results(&state.db, &claims.sub, &task_id, &now_utc()).await?;
    Ok(success(StatusCode::OK, results))
}

async fn delete_task(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(task_id): Path<String>,
) -> Result<Response, ApiError> {
    lifecycle::delete_task(&state.db, &claims.sub, &task_id).await?;
    Ok(success(
        StatusCode::OK,
        serde_json::json!({ "task_id": task_id, "deleted": true }),
    ))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BulkDeleteTasksRequest {
    task_ids: Vec<String>,
}

async fn bulk_delete_tasks(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    payload: Result<Json<BulkDeleteTasksRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = payload.map_err(reject_body)?;
    let result = lifecycle::delete_tasks(&state.db, &claims.sub, &request.task_ids).await?;
    Ok(success(StatusCode::OK, result))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportParams {
    format: Option<ExportFormatParam>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum ExportFormatParam {
    Xlsx,
    #[serde(rename = "xlsx-legacy")]
    XlsxLegacy,
    Csv,
    Json,
}

async fn export_task(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(task_id): Path<String>,
    query: Result<Query<ExportParams>, QueryRejection>,
) -> Result<Response, ApiError> {
    let Query(params) = query.map_err(reject_query)?;
    let format = match params.format.unwrap_or(ExportFormatParam::Xlsx) {
        ExportFormatParam::Xlsx => crate::report::v2::ExportFormat::Xlsx,
        ExportFormatParam::XlsxLegacy => crate::report::v2::ExportFormat::XlsxLegacy,
        ExportFormatParam::Csv => crate::report::v2::ExportFormat::Csv,
        ExportFormatParam::Json => crate::report::v2::ExportFormat::Json,
    };
    let results = queries::task_results(&state.db, &claims.sub, &task_id, &now_utc()).await?;
    let bytes = crate::report::v2::export_result_set(&results, format)
        .map_err(|error| ApiError::internal(format!("export generation failed: {error}")))?;
    if bytes.is_empty() {
        return Err(ApiError::internal("export generation produced no content"));
    }
    let content_type = HeaderValue::from_str(format.content_type())
        .map_err(|error| ApiError::internal(error.to_string()))?;
    let disposition = HeaderValue::from_str(&format!(
        "attachment; filename=\"netpulse-{}.{}\"",
        task_id,
        format.extension()
    ))
    .map_err(|error| ApiError::internal(error.to_string()))?;
    let mut response = Response::new(Body::from(bytes));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(CONTENT_TYPE, content_type);
    response
        .headers_mut()
        .insert(CONTENT_DISPOSITION, disposition);
    Ok(response)
}

async fn retry_task(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(task_id): Path<String>,
    payload: Result<Json<RetryTaskRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = payload.map_err(reject_body)?;
    for item_id in &request.item_ids {
        if !valid_item_id(item_id) {
            return Err(ApiError::invalid_request(format!(
                "item_id {item_id} is invalid"
            )));
        }
    }
    let detail = lifecycle::retry_task(
        &state.db,
        state.task_executor.as_ref(),
        &claims.sub,
        &task_id,
        &request,
        &now_utc(),
    )
    .await?;
    Ok(success(StatusCode::ACCEPTED, detail))
}

async fn cancel_task(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(task_id): Path<String>,
) -> Result<Response, ApiError> {
    let detail = lifecycle::cancel_task(
        &state.db,
        state.task_executor.as_ref(),
        &claims.sub,
        &task_id,
        &now_utc(),
    )
    .await?;
    Ok(success(StatusCode::ACCEPTED, detail))
}

async fn get_metrics(
    State(_state): State<AppState>,
    Extension(_claims): Extension<Claims>,
) -> Result<Response, ApiError> {
    let catalog = serde_json::to_value(crate::measurement::catalog::catalog())
        .map_err(|error| ApiError::internal(error.to_string()))?;
    Ok(success(StatusCode::OK, catalog))
}

async fn get_events(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    query: Result<Query<events::EventsParams>, QueryRejection>,
) -> Result<Response, ApiError> {
    let Query(params) = query.map_err(reject_query)?;
    let page = events::read_events(&state.db, &claims.sub, params).await?;
    Ok(success(StatusCode::OK, page))
}

async fn get_legacy_task(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(legacy_task_id): Path<String>,
) -> Result<Response, ApiError> {
    let legacy = read_legacy_task(&state.db, &claims.sub, &legacy_task_id)
        .await
        .map_err(ApiError::from)?;
    let legacy = legacy
        .ok_or_else(|| ApiError::not_found(format!("legacy task {legacy_task_id} not found")))?;
    Ok(success(StatusCode::OK, legacy))
}

async fn post_overview(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    payload: Result<Json<overview::OverviewQuery>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(query) = payload.map_err(reject_body)?;
    let data = overview::overview(&state.db, &claims.sub, query, &now_utc()).await?;
    Ok(success(StatusCode::OK, data))
}
