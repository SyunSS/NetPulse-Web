use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use sqlx::{Row, SqlitePool};
use tokio::sync::{mpsc, oneshot, Mutex};
use tokio::task::JoinHandle;
use tracing::{info, warn};

use crate::measurement::model::AttemptStatus;
use crate::v2::executor::{ExecutorError, TaskExecutor};

use super::attempt::{now_or_after, process_exit_outcome};
use super::config::ExecutorConfig;
use super::dispatch::CaptureDispatcher;
use super::scheduler::{self, SchedulerCommand};
use super::store::{self, AttemptRecord};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Created,
    Running,
    Stopped,
}

struct ExecutorState {
    phase: Mutex<Phase>,
    command_tx: mpsc::UnboundedSender<SchedulerCommand>,
    command_rx: Mutex<Option<mpsc::UnboundedReceiver<SchedulerCommand>>>,
    scheduler: Mutex<Option<JoinHandle<()>>>,
}

pub struct Executor {
    pool: SqlitePool,
    config: Arc<ExecutorConfig>,
    dispatcher: Arc<CaptureDispatcher>,
    state: Arc<ExecutorState>,
}

impl Executor {
    pub fn new(pool: SqlitePool, config: ExecutorConfig) -> Result<Self, ExecutorError> {
        config.validate().map_err(ExecutorError::new)?;
        let dispatcher = Arc::new(CaptureDispatcher::new(&config)?);
        let (command_tx, command_rx) = mpsc::unbounded_channel();
        Ok(Self {
            pool,
            config: Arc::new(config),
            dispatcher,
            state: Arc::new(ExecutorState {
                phase: Mutex::new(Phase::Created),
                command_tx,
                command_rx: Mutex::new(Some(command_rx)),
                scheduler: Mutex::new(None),
            }),
        })
    }

    pub async fn start(&self) -> Result<(), ExecutorError> {
        let mut phase = self.state.phase.lock().await;
        match *phase {
            Phase::Running => return Ok(()),
            Phase::Stopped => return Err(ExecutorError::new("executor has been shut down")),
            Phase::Created => {}
        }
        let recovered = recover_interrupted(&self.pool).await?;
        let receiver = self
            .state
            .command_rx
            .lock()
            .await
            .take()
            .ok_or_else(|| ExecutorError::new("executor command receiver is unavailable"))?;
        let pool = self.pool.clone();
        let config = self.config.clone();
        let dispatcher = self.dispatcher.clone();
        let handle = tokio::spawn(async move {
            scheduler::run(pool, config, dispatcher, receiver, recovered).await;
        });
        *self.state.scheduler.lock().await = Some(handle);
        *phase = Phase::Running;
        Ok(())
    }

    pub async fn shutdown(&self) -> Result<(), ExecutorError> {
        let mut phase = self.state.phase.lock().await;
        match *phase {
            Phase::Stopped => return Ok(()),
            Phase::Created => {
                *phase = Phase::Stopped;
                drop(phase);
                self.dispatcher.shutdown().await;
                return Ok(());
            }
            Phase::Running => {}
        }
        let (reply, response) = oneshot::channel();
        let sent = self
            .state
            .command_tx
            .send(SchedulerCommand::Shutdown { reply });
        if sent.is_ok() {
            let wait = self.config.shutdown_timeout + Duration::from_secs(5);
            let _ = tokio::time::timeout(wait, response).await;
        }
        if let Some(mut handle) = self.state.scheduler.lock().await.take() {
            tokio::select! {
                _ = &mut handle => {}
                _ = tokio::time::sleep(Duration::from_secs(1)) => {
                    handle.abort();
                    let _ = handle.await;
                }
            }
        }
        self.dispatcher.shutdown().await;
        *phase = Phase::Stopped;
        Ok(())
    }

    async fn submit_command(&self, task_id: &str) -> Result<(), ExecutorError> {
        if *self.state.phase.lock().await != Phase::Running {
            return Err(ExecutorError::new("executor is not running"));
        }
        let (reply, response) = oneshot::channel();
        self.state
            .command_tx
            .send(SchedulerCommand::Submit {
                task_id: task_id.to_string(),
                reply,
            })
            .map_err(|_| ExecutorError::new("executor scheduler is unavailable"))?;
        response
            .await
            .map_err(|_| ExecutorError::new("executor scheduler dropped the request"))?
    }

    async fn retry_command(&self, task_id: &str, item_ids: &[String]) -> Result<(), ExecutorError> {
        if *self.state.phase.lock().await != Phase::Running {
            return Err(ExecutorError::new("executor is not running"));
        }
        let (reply, response) = oneshot::channel();
        self.state
            .command_tx
            .send(SchedulerCommand::Retry {
                task_id: task_id.to_string(),
                item_ids: item_ids.to_vec(),
                reply,
            })
            .map_err(|_| ExecutorError::new("executor scheduler is unavailable"))?;
        response
            .await
            .map_err(|_| ExecutorError::new("executor scheduler dropped the request"))?
    }

    async fn cancel_command(&self, task_id: &str) -> Result<(), ExecutorError> {
        if *self.state.phase.lock().await != Phase::Running {
            return Ok(());
        }
        let (reply, response) = oneshot::channel();
        if self
            .state
            .command_tx
            .send(SchedulerCommand::Cancel {
                task_id: task_id.to_string(),
                reply,
            })
            .is_err()
        {
            return Ok(());
        }
        response
            .await
            .map_err(|_| ExecutorError::new("executor scheduler dropped the cancel request"))?
    }
}

#[async_trait]
impl TaskExecutor for Executor {
    async fn submit_task(&self, task_id: &str) -> Result<(), ExecutorError> {
        self.submit_command(task_id).await
    }

    async fn retry_items(&self, task_id: &str, item_ids: &[String]) -> Result<(), ExecutorError> {
        self.retry_command(task_id, item_ids).await
    }

    async fn cancel_task(&self, task_id: &str) -> Result<(), ExecutorError> {
        self.cancel_command(task_id).await
    }
}

async fn recover_interrupted(pool: &SqlitePool) -> Result<Vec<String>, ExecutorError> {
    let rows = sqlx::query(
        "SELECT a.id AS attempt_id, a.item_id AS item_id, a.sequence AS sequence, a.kind AS kind, a.retry_of_attempt_id AS retry_of_attempt_id, a.started_at AS started_at, i.task_id AS task_id FROM v2_attempt a JOIN v2_item i ON i.id = a.item_id JOIN v2_task t ON t.id = i.task_id WHERE a.status = 'running' AND t.status = 'running' ORDER BY t.id, i.target_index, i.repeat_index, a.sequence",
    )
    .fetch_all(pool)
    .await
    .map_err(|error| ExecutorError::new(format!("load interrupted attempts: {error}")))?;
    let mut recovered_attempts = 0usize;
    for row in rows {
        let attempt_id: String = row
            .try_get("attempt_id")
            .map_err(|error| ExecutorError::new(format!("load interrupted attempts: {error}")))?;
        let item_id: String = row
            .try_get("item_id")
            .map_err(|error| ExecutorError::new(format!("load interrupted attempts: {error}")))?;
        let task_id: String = row
            .try_get("task_id")
            .map_err(|error| ExecutorError::new(format!("load interrupted attempts: {error}")))?;
        let sequence: i64 = row
            .try_get("sequence")
            .map_err(|error| ExecutorError::new(format!("load interrupted attempts: {error}")))?;
        let kind: String = row
            .try_get("kind")
            .map_err(|error| ExecutorError::new(format!("load interrupted attempts: {error}")))?;
        let retry_of_attempt_id: Option<String> = row
            .try_get("retry_of_attempt_id")
            .map_err(|error| ExecutorError::new(format!("load interrupted attempts: {error}")))?;
        let started_at: String = row
            .try_get("started_at")
            .map_err(|error| ExecutorError::new(format!("load interrupted attempts: {error}")))?;
        let sequence = u32::try_from(sequence)
            .map_err(|_| ExecutorError::new("stored attempt sequence is out of range"))?;
        let Some(task) = store::load_task(pool, &task_id).await? else {
            continue;
        };
        let running = AttemptRecord {
            attempt_id: attempt_id.clone(),
            sequence,
            kind,
            retry_of_attempt_id,
            status: AttemptStatus::Running,
            started_at: started_at.clone(),
        };
        let finished = now_or_after(&started_at);
        let outcome = process_exit_outcome(
            &task,
            &started_at,
            &finished,
            "执行器进程在采集结束前退出，重启后终止该 Attempt",
        );
        match store::save_terminal_attempt(pool, &task, &item_id, &running, outcome, &finished)
            .await
        {
            Ok(_) => recovered_attempts += 1,
            Err(error) => warn!("恢复中断 Attempt {attempt_id} 失败: {error}"),
        }
    }
    if recovered_attempts > 0 {
        info!("执行器启动恢复：终止 {recovered_attempts} 个中断的 running Attempt");
    }
    let task_ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM v2_task WHERE status IN ('queued', 'running') ORDER BY created_at, id",
    )
    .fetch_all(pool)
    .await
    .map_err(|error| ExecutorError::new(format!("load resumable tasks: {error}")))?;
    Ok(task_ids)
}
