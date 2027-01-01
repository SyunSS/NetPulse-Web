use async_trait::async_trait;

#[derive(Debug, Clone)]
pub struct ExecutorError {
    pub message: String,
}

impl ExecutorError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for ExecutorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ExecutorError {}

#[async_trait]
pub trait TaskExecutor: Send + Sync {
    async fn submit_task(&self, task_id: &str) -> Result<(), ExecutorError>;
    async fn retry_items(&self, task_id: &str, item_ids: &[String]) -> Result<(), ExecutorError>;
    async fn cancel_task(&self, task_id: &str) -> Result<(), ExecutorError>;
}
