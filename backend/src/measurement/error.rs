use thiserror::Error;

#[derive(Debug, Error)]
pub enum MeasurementError {
    #[error("invalid measurement input: {0}")]
    Validation(String),
    #[error("measurement record not found: {0}")]
    NotFound(String),
    #[error("measurement state conflict: {0}")]
    Conflict(String),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

pub type MeasurementResult<T> = Result<T, MeasurementError>;
