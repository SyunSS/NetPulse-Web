use sqlx::SqlitePool;

use crate::measurement::model::{ResultSet, TaskDetail, TaskPage};
use crate::measurement::repository::{read_task_detail, read_task_page, read_task_results};

use super::error::ApiError;

pub async fn ensure_task_owned(
    pool: &SqlitePool,
    user_id: &str,
    task_id: &str,
) -> Result<(), ApiError> {
    let exists: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM v2_task WHERE id = ? AND user_id = ?")
            .bind(task_id)
            .bind(user_id)
            .fetch_optional(pool)
            .await
            .map_err(ApiError::from)?;
    if exists.is_none() {
        return Err(ApiError::not_found(format!("task {task_id} not found")));
    }
    Ok(())
}

pub async fn task_detail(
    pool: &SqlitePool,
    user_id: &str,
    task_id: &str,
) -> Result<TaskDetail, ApiError> {
    ensure_task_owned(pool, user_id, task_id).await?;
    read_task_detail(pool, task_id)
        .await
        .map_err(ApiError::from)
}

pub async fn task_results(
    pool: &SqlitePool,
    user_id: &str,
    task_id: &str,
    generated_at: &str,
) -> Result<ResultSet, ApiError> {
    ensure_task_owned(pool, user_id, task_id).await?;
    read_task_results(pool, task_id, generated_at)
        .await
        .map_err(ApiError::from)
}

pub fn parse_page(page: Option<u32>, page_size: Option<u32>) -> Result<(u32, u32), ApiError> {
    let page = page.unwrap_or(1);
    let page_size = page_size.unwrap_or(20);
    if page < 1 {
        return Err(ApiError::invalid_request("page must be at least 1"));
    }
    if !(1..=100).contains(&page_size) {
        return Err(ApiError::invalid_request(
            "page_size must be between 1 and 100",
        ));
    }
    Ok((page, page_size))
}

pub async fn task_page(
    pool: &SqlitePool,
    user_id: &str,
    page: u32,
    page_size: u32,
) -> Result<TaskPage, ApiError> {
    read_task_page(pool, user_id, page, page_size)
        .await
        .map_err(ApiError::from)
}
