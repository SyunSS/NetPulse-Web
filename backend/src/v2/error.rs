use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::measurement::error::MeasurementError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[allow(dead_code)]
pub enum ErrorCode {
    InvalidRequest,
    NotFound,
    Forbidden,
    Conflict,
    CursorInvalid,
    UnsupportedMode,
    RateLimited,
    Internal,
}

#[derive(Debug)]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
    pub status: StatusCode,
    pub retryable: bool,
    pub details: Option<Value>,
}

impl ApiError {
    pub fn new(
        code: ErrorCode,
        message: impl Into<String>,
        status: StatusCode,
        retryable: bool,
    ) -> Self {
        Self {
            code,
            message: message.into(),
            status,
            retryable,
            details: None,
        }
    }

    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::InvalidRequest,
            message,
            StatusCode::BAD_REQUEST,
            false,
        )
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::NotFound, message, StatusCode::NOT_FOUND, false)
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::Forbidden,
            message,
            StatusCode::UNAUTHORIZED,
            false,
        )
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Conflict, message, StatusCode::CONFLICT, false)
    }

    pub fn cursor_invalid(message: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::CursorInvalid,
            message,
            StatusCode::BAD_REQUEST,
            false,
        )
    }

    #[allow(dead_code)]
    pub fn unsupported_mode(message: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::UnsupportedMode,
            message,
            StatusCode::BAD_REQUEST,
            false,
        )
    }

    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::Internal,
            message,
            StatusCode::SERVICE_UNAVAILABLE,
            true,
        )
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::Internal,
            message,
            StatusCode::INTERNAL_SERVER_ERROR,
            true,
        )
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}

impl std::error::Error for ApiError {}

impl From<MeasurementError> for ApiError {
    fn from(error: MeasurementError) -> Self {
        match error {
            MeasurementError::Validation(message) => ApiError::invalid_request(message),
            MeasurementError::NotFound(message) => ApiError::not_found(message),
            MeasurementError::Conflict(message) => ApiError::conflict(message),
            MeasurementError::Database(error) => ApiError::internal(error.to_string()),
            MeasurementError::Json(error) => ApiError::internal(error.to_string()),
        }
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(error: sqlx::Error) -> Self {
        ApiError::internal(error.to_string())
    }
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    code: ErrorCode,
    message: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<&'a Value>,
    retryable: bool,
}

#[derive(Serialize)]
struct ErrorEnvelope<'a> {
    request_id: String,
    error: ErrorBody<'a>,
}

pub fn request_id() -> String {
    format!("req_{}", Uuid::new_v4().simple())
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = ErrorEnvelope {
            request_id: request_id(),
            error: ErrorBody {
                code: self.code,
                message: &self.message,
                details: self.details.as_ref(),
                retryable: self.retryable,
            },
        };
        (self.status, Json(body)).into_response()
    }
}
