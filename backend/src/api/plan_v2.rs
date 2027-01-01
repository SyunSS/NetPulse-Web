use axum::body::Body;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Extension, Path, Query, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use crate::plans::lifecycle;
use crate::plans::model::{PlanCreateRequest, PlanRunCreateRequest, PlanUpdateRequest};
use crate::plans::repository;
use crate::services::auth_service::Claims;
use crate::utils::response::AppState;
use crate::v2::error::ApiError;
use crate::v2::queries::parse_page;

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

pub fn plan_v2_routes() -> Router<AppState> {
    Router::new()
        .route("/api/v2/plans", get(list_plans).post(create_plan))
        .route(
            "/api/v2/plans/:plan_id",
            get(get_plan)
                .put(update_plan)
                .patch(update_plan)
                .delete(delete_plan),
        )
        .route("/api/v2/plans/:plan_id/enable", post(enable_plan))
        .route("/api/v2/plans/:plan_id/disable", post(disable_plan))
        .route(
            "/api/v2/plans/:plan_id/runs",
            get(list_runs).post(create_run),
        )
        .route("/api/v2/runs/:run_id/results", get(get_run_results))
        .route("/api/v2/runs/:run_id/export", get(export_run))
        .route("/api/v2/runs/:run_id/cancel", post(cancel_run))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageParams {
    page: Option<u32>,
    page_size: Option<u32>,
}

async fn list_plans(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    query: Result<Query<PageParams>, QueryRejection>,
) -> Result<Response, ApiError> {
    let Query(params) = query.map_err(reject_query)?;
    let (page, page_size) = parse_page(params.page, params.page_size)?;
    let data = repository::plan_page(&state.db, &claims.sub, page, page_size).await?;
    Ok(success(StatusCode::OK, data))
}

async fn create_plan(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    payload: Result<Json<PlanCreateRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = payload.map_err(reject_body)?;
    let detail =
        lifecycle::create_plan(&state.db, &claims.sub, &request, &crate::v2::now_utc()).await?;
    Ok(success(StatusCode::CREATED, detail))
}

async fn get_plan(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(plan_id): Path<String>,
) -> Result<Response, ApiError> {
    let detail = repository::plan_detail(&state.db, &claims.sub, &plan_id).await?;
    Ok(success(StatusCode::OK, detail))
}

async fn update_plan(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(plan_id): Path<String>,
    payload: Result<Json<PlanUpdateRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = payload.map_err(reject_body)?;
    let detail = lifecycle::update_plan(
        &state.db,
        &claims.sub,
        &plan_id,
        &request,
        &crate::v2::now_utc(),
    )
    .await?;
    Ok(success(StatusCode::OK, detail))
}

async fn delete_plan(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(plan_id): Path<String>,
) -> Result<Response, ApiError> {
    let detail =
        lifecycle::delete_plan(&state.db, &claims.sub, &plan_id, &crate::v2::now_utc()).await?;
    Ok(success(StatusCode::OK, detail))
}

async fn enable_plan(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(plan_id): Path<String>,
) -> Result<Response, ApiError> {
    let detail = lifecycle::set_plan_enabled(
        &state.db,
        &claims.sub,
        &plan_id,
        true,
        &crate::v2::now_utc(),
    )
    .await?;
    Ok(success(StatusCode::OK, detail))
}

async fn disable_plan(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(plan_id): Path<String>,
) -> Result<Response, ApiError> {
    let detail = lifecycle::set_plan_enabled(
        &state.db,
        &claims.sub,
        &plan_id,
        false,
        &crate::v2::now_utc(),
    )
    .await?;
    Ok(success(StatusCode::OK, detail))
}

async fn list_runs(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(plan_id): Path<String>,
    query: Result<Query<PageParams>, QueryRejection>,
) -> Result<Response, ApiError> {
    let Query(params) = query.map_err(reject_query)?;
    let (page, page_size) = parse_page(params.page, params.page_size)?;
    let data = repository::run_page(&state.db, &claims.sub, &plan_id, page, page_size).await?;
    Ok(success(StatusCode::OK, data))
}

async fn create_run(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(plan_id): Path<String>,
    payload: Result<Json<PlanRunCreateRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = payload.map_err(reject_body)?;
    let detail = lifecycle::start_manual_run(
        &state.db,
        state.task_executor.as_ref(),
        &claims.sub,
        &plan_id,
        &request,
        &crate::v2::now_utc(),
    )
    .await?;
    Ok(success(StatusCode::ACCEPTED, detail))
}

async fn get_run_results(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(run_id): Path<String>,
) -> Result<Response, ApiError> {
    repository::ensure_run_owned(&state.db, &claims.sub, &run_id).await?;
    let results =
        crate::measurement::repository::read_run_results(&state.db, &run_id, &crate::v2::now_utc())
            .await
            .map_err(ApiError::from)?;
    Ok(success(StatusCode::OK, results))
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

async fn export_run(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(run_id): Path<String>,
    query: Result<Query<ExportParams>, QueryRejection>,
) -> Result<Response, ApiError> {
    let Query(params) = query.map_err(reject_query)?;
    let format = match params.format.unwrap_or(ExportFormatParam::Xlsx) {
        ExportFormatParam::Xlsx => crate::report::v2::ExportFormat::Xlsx,
        ExportFormatParam::XlsxLegacy => crate::report::v2::ExportFormat::XlsxLegacy,
        ExportFormatParam::Csv => crate::report::v2::ExportFormat::Csv,
        ExportFormatParam::Json => crate::report::v2::ExportFormat::Json,
    };
    repository::ensure_run_owned(&state.db, &claims.sub, &run_id).await?;
    let results =
        crate::measurement::repository::read_run_results(&state.db, &run_id, &crate::v2::now_utc())
            .await
            .map_err(ApiError::from)?;
    let bytes = crate::report::v2::export_result_set(&results, format)
        .map_err(|error| ApiError::internal(format!("export generation failed: {error}")))?;
    if bytes.is_empty() {
        return Err(ApiError::internal("export generation produced no content"));
    }
    let content_type = HeaderValue::from_str(format.content_type())
        .map_err(|error| ApiError::internal(error.to_string()))?;
    let disposition = HeaderValue::from_str(&format!(
        "attachment; filename=\"{}.{}\"",
        run_id,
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

async fn cancel_run(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(run_id): Path<String>,
) -> Result<Response, ApiError> {
    let detail = lifecycle::cancel_run(
        &state.db,
        state.task_executor.as_ref(),
        &claims.sub,
        &run_id,
        &crate::v2::now_utc(),
    )
    .await?;
    Ok(success(StatusCode::ACCEPTED, detail))
}
