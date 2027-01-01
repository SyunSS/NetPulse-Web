use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Arc;

use futures::FutureExt;
use sqlx::SqlitePool;
use tokio::sync::{mpsc, oneshot, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::warn;

use crate::measurement::model::{AttemptStatus, TaskStatus, TaskType};
use crate::measurement::repository::set_item_platform;
use crate::v2::executor::ExecutorError;

use super::attempt::{self, now_or_after};
use super::config::ExecutorConfig;
use super::dispatch::CaptureDispatcher;
use super::store::{self, AttemptRecord, FinalizeOutcome, ItemRecord, TaskRecord};
use super::target;

pub enum SchedulerCommand {
    Submit {
        task_id: String,
        reply: oneshot::Sender<Result<(), ExecutorError>>,
    },
    Retry {
        task_id: String,
        item_ids: Vec<String>,
        reply: oneshot::Sender<Result<(), ExecutorError>>,
    },
    Cancel {
        task_id: String,
        reply: oneshot::Sender<Result<(), ExecutorError>>,
    },
    Shutdown {
        reply: oneshot::Sender<()>,
    },
}

struct ItemDone {
    task_id: String,
    item_id: String,
    error: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemPhase {
    Pending,
    Running,
    Done,
}

struct TrackedItem {
    record: ItemRecord,
    phase: ItemPhase,
}

struct TargetGroup {
    items: Vec<TrackedItem>,
}

struct ActiveTask {
    record: TaskRecord,
    cancel: CancellationToken,
    _permit: OwnedSemaphorePermit,
    groups: Vec<TargetGroup>,
    target_cursor: usize,
    in_flight: HashMap<String, JoinHandle<()>>,
    failed: Option<String>,
}

impl ActiveTask {
    fn rebuild_groups(&mut self, items: Vec<ItemRecord>) {
        let groups = group_items(items, |item| {
            if self.in_flight.contains_key(&item.item_id) {
                ItemPhase::Running
            } else {
                initial_phase(item)
            }
        });
        self.groups = groups;
        if self.target_cursor >= self.groups.len() {
            self.target_cursor = 0;
        }
    }

    fn mark_done(&mut self, item_id: &str) {
        for group in &mut self.groups {
            for item in &mut group.items {
                if item.record.item_id == item_id {
                    item.phase = ItemPhase::Done;
                    return;
                }
            }
        }
    }

    fn all_items_done(&self) -> bool {
        self.groups
            .iter()
            .all(|group| group.items.iter().all(|item| item.phase == ItemPhase::Done))
    }
}

pub async fn run(
    pool: SqlitePool,
    config: Arc<ExecutorConfig>,
    dispatcher: Arc<CaptureDispatcher>,
    mut commands: mpsc::UnboundedReceiver<SchedulerCommand>,
    recovered_tasks: Vec<String>,
) {
    let (done_tx, done_rx) = mpsc::unbounded_channel();
    let task_slots = Arc::new(Semaphore::new(config.task_concurrency));
    let light_slots = Arc::new(Semaphore::new(config.light_concurrency));
    let browser_slots = Arc::new(Semaphore::new(config.browser_concurrency));
    let mut scheduler = Scheduler {
        pool,
        config,
        dispatcher,
        pending: VecDeque::new(),
        pending_set: HashSet::new(),
        tasks: HashMap::new(),
        active_order: Vec::new(),
        dispatch_cursor: 0,
        task_slots,
        light_slots,
        browser_slots,
        done_tx,
        done_rx,
        shutting_down: false,
    };
    for task_id in recovered_tasks {
        if scheduler.pending_set.insert(task_id.clone()) {
            scheduler.pending.push_back(task_id);
        }
    }
    scheduler.pump().await;
    loop {
        tokio::select! {
            biased;
            command = commands.recv() => {
                let Some(command) = command else { break; };
                if scheduler.handle_command(command).await {
                    return;
                }
            }
            done = scheduler.done_rx.recv() => {
                if let Some(done) = done {
                    scheduler.handle_done(done);
                }
            }
        }
        scheduler.pump().await;
    }
    scheduler.shutdown_now().await;
}

struct Scheduler {
    pool: SqlitePool,
    config: Arc<ExecutorConfig>,
    dispatcher: Arc<CaptureDispatcher>,
    pending: VecDeque<String>,
    pending_set: HashSet<String>,
    tasks: HashMap<String, ActiveTask>,
    active_order: Vec<String>,
    dispatch_cursor: usize,
    task_slots: Arc<Semaphore>,
    light_slots: Arc<Semaphore>,
    browser_slots: Arc<Semaphore>,
    done_tx: mpsc::UnboundedSender<ItemDone>,
    done_rx: mpsc::UnboundedReceiver<ItemDone>,
    shutting_down: bool,
}

impl Scheduler {
    async fn handle_command(&mut self, command: SchedulerCommand) -> bool {
        match command {
            SchedulerCommand::Submit { task_id, reply } => {
                let result = self.submit(&task_id).await;
                let _ = reply.send(result);
                false
            }
            SchedulerCommand::Retry {
                task_id,
                item_ids,
                reply,
            } => {
                let result = self.retry(&task_id, &item_ids).await;
                let _ = reply.send(result);
                false
            }
            SchedulerCommand::Cancel { task_id, reply } => {
                let result = self.cancel(&task_id);
                let _ = reply.send(result);
                false
            }
            SchedulerCommand::Shutdown { reply } => {
                self.shutdown_now().await;
                let _ = reply.send(());
                true
            }
        }
    }

    async fn submit(&mut self, task_id: &str) -> Result<(), ExecutorError> {
        let Some(status) = store::task_status(&self.pool, task_id).await? else {
            return Err(ExecutorError::new(format!("task {task_id} not found")));
        };
        if !matches!(status, TaskStatus::Queued | TaskStatus::Running) {
            return Err(ExecutorError::new(format!(
                "task {task_id} is already terminal"
            )));
        }
        if self.pending_set.contains(task_id) || self.tasks.contains_key(task_id) {
            return Ok(());
        }
        if self.pending.len() >= self.config.queued_task_limit {
            return Err(ExecutorError::new("task queue is full"));
        }
        self.pending_set.insert(task_id.to_string());
        self.pending.push_back(task_id.to_string());
        Ok(())
    }

    async fn retry(&mut self, task_id: &str, item_ids: &[String]) -> Result<(), ExecutorError> {
        let Some(task) = store::load_task(&self.pool, task_id).await? else {
            return Err(ExecutorError::new(format!("task {task_id} not found")));
        };
        if !matches!(task.status, TaskStatus::Queued | TaskStatus::Running) {
            return Err(ExecutorError::new(format!("task {task_id} is not active")));
        }
        let items = store::load_items(&self.pool, task_id).await?;
        for item_id in item_ids {
            let Some(item) = items.iter().find(|item| &item.item_id == item_id) else {
                return Err(ExecutorError::new(format!(
                    "item {item_id} does not belong to task {task_id}"
                )));
            };
            let running = item
                .latest
                .as_ref()
                .is_some_and(|attempt| attempt.status == AttemptStatus::Running);
            if !running {
                return Err(ExecutorError::new(format!(
                    "item {item_id} has no running attempt to claim"
                )));
            }
        }
        if let Some(active) = self.tasks.get_mut(task_id) {
            active.record = task;
            active.rebuild_groups(items);
            return Ok(());
        }
        if self.pending_set.contains(task_id) {
            return Ok(());
        }
        if self.pending.len() >= self.config.queued_task_limit {
            return Err(ExecutorError::new("task queue is full"));
        }
        self.pending_set.insert(task_id.to_string());
        self.pending.push_back(task_id.to_string());
        Ok(())
    }

    fn cancel(&mut self, task_id: &str) -> Result<(), ExecutorError> {
        if self.pending_set.remove(task_id) {
            self.pending.retain(|pending| pending != task_id);
        }
        if let Some(task) = self.tasks.get_mut(task_id) {
            task.cancel.cancel();
        }
        Ok(())
    }

    fn handle_done(&mut self, done: ItemDone) {
        let Some(task) = self.tasks.get_mut(&done.task_id) else {
            return;
        };
        task.in_flight.remove(&done.item_id);
        task.mark_done(&done.item_id);
        if let Some(error) = done.error {
            if task.failed.is_none() {
                task.failed = Some(error);
            }
            task.cancel.cancel();
        }
    }

    async fn pump(&mut self) {
        if self.shutting_down {
            return;
        }
        self.sync_active_tasks().await;
        loop {
            let mut progress = self.activate_pending().await;
            progress |= self.dispatch_items();
            progress |= self.finalize_tasks().await;
            if !progress {
                break;
            }
        }
    }

    async fn sync_active_tasks(&mut self) -> bool {
        let mut progressed = false;
        let task_ids = self.active_order.clone();
        for task_id in task_ids {
            match store::task_status(&self.pool, &task_id).await {
                Ok(Some(TaskStatus::Cancelled)) => {
                    if let Some(task) = self.tasks.get_mut(&task_id) {
                        task.cancel.cancel();
                    }
                }
                Ok(Some(TaskStatus::Completed | TaskStatus::Failed)) | Ok(None) => {
                    if let Some(active) = self.detach_task(&task_id) {
                        for (_, handle) in active.in_flight {
                            handle.abort();
                        }
                    }
                    progressed = true;
                }
                Ok(Some(_)) => {}
                Err(error) => {
                    self.mark_failed(&task_id, error.message);
                    progressed = true;
                }
            }
        }
        progressed
    }

    async fn activate_pending(&mut self) -> bool {
        let mut progressed = false;
        loop {
            let Ok(permit) = self.task_slots.clone().try_acquire_owned() else {
                break;
            };
            let Some(task_id) = self.pending.pop_front() else {
                drop(permit);
                break;
            };
            self.pending_set.remove(&task_id);
            let mut task = match store::load_task(&self.pool, &task_id).await {
                Ok(Some(task)) => task,
                Ok(None) => {
                    drop(permit);
                    continue;
                }
                Err(error) => {
                    warn!("执行器无法读取任务 {task_id}: {error}");
                    drop(permit);
                    continue;
                }
            };
            let started = match task.status {
                TaskStatus::Queued => {
                    match store::start_task(&self.pool, &task_id, &attempt::now_utc()).await {
                        Ok(started) => started,
                        Err(error) => {
                            warn!("执行器无法启动任务 {task_id}: {error}");
                            false
                        }
                    }
                }
                TaskStatus::Running => true,
                _ => false,
            };
            if !started {
                drop(permit);
                if store::task_status(&self.pool, &task_id)
                    .await
                    .ok()
                    .flatten()
                    == Some(TaskStatus::Queued)
                {
                    self.pending_set.insert(task_id.clone());
                    self.pending.push_front(task_id);
                    break;
                }
                continue;
            }
            task.status = TaskStatus::Running;
            let (groups, failed) = match store::load_items(&self.pool, &task_id).await {
                Ok(items) => (group_items(items, initial_phase), None),
                Err(error) => {
                    warn!("执行器无法读取任务 {task_id} 的测量项: {error}");
                    (Vec::new(), Some(error.message))
                }
            };
            self.tasks.insert(
                task_id.clone(),
                ActiveTask {
                    record: task,
                    cancel: CancellationToken::new(),
                    _permit: permit,
                    groups,
                    target_cursor: 0,
                    in_flight: HashMap::new(),
                    failed,
                },
            );
            self.active_order.push(task_id);
            progressed = true;
        }
        progressed
    }

    fn dispatch_items(&mut self) -> bool {
        let mut progressed = false;
        let mut scanned = 0usize;
        loop {
            let count = self.active_order.len();
            if count == 0 || scanned >= count {
                break;
            }
            if self.dispatch_cursor >= count {
                self.dispatch_cursor = 0;
            }
            let task_id = self.active_order[self.dispatch_cursor].clone();
            let Some((group_index, item_index)) = self.select_item(&task_id) else {
                self.dispatch_cursor = (self.dispatch_cursor + 1) % count;
                scanned += 1;
                continue;
            };
            let browser = matches!(
                self.tasks[&task_id].record.task_type,
                TaskType::Website | TaskType::Video
            );
            let semaphore = if browser {
                self.browser_slots.clone()
            } else {
                self.light_slots.clone()
            };
            let Ok(permit) = semaphore.try_acquire_owned() else {
                self.dispatch_cursor = (self.dispatch_cursor + 1) % count;
                scanned += 1;
                continue;
            };
            let task = self
                .tasks
                .get_mut(&task_id)
                .expect("selected active task exists");
            let item = &mut task.groups[group_index].items[item_index];
            item.phase = ItemPhase::Running;
            let item_record = item.record.clone();
            task.target_cursor = (group_index + 1) % task.groups.len();
            let job = ItemJob {
                pool: self.pool.clone(),
                config: self.config.clone(),
                dispatcher: self.dispatcher.clone(),
                task: task.record.clone(),
                item: item_record.clone(),
                task_cancel: task.cancel.clone(),
                done_tx: self.done_tx.clone(),
            };
            let handle = spawn_item(job, permit);
            task.in_flight.insert(item_record.item_id.clone(), handle);
            self.dispatch_cursor = (self.dispatch_cursor + 1) % count;
            scanned = 0;
            progressed = true;
        }
        progressed
    }

    fn select_item(&self, task_id: &str) -> Option<(usize, usize)> {
        let task = self.tasks.get(task_id)?;
        if task.cancel.is_cancelled() || task.failed.is_some() || task.groups.is_empty() {
            return None;
        }
        let group_count = task.groups.len();
        for offset in 0..group_count {
            let group_index = (task.target_cursor + offset) % group_count;
            let group = &task.groups[group_index];
            if group
                .items
                .iter()
                .any(|item| item.phase == ItemPhase::Running)
            {
                continue;
            }
            let Some(item_index) = group
                .items
                .iter()
                .position(|item| item.phase != ItemPhase::Done)
            else {
                continue;
            };
            if group.items[item_index].phase == ItemPhase::Pending {
                return Some((group_index, item_index));
            }
        }
        None
    }

    async fn finalize_tasks(&mut self) -> bool {
        let mut progressed = false;
        let task_ids = self.active_order.clone();
        for task_id in task_ids {
            let Some(active) = self.tasks.get(&task_id) else {
                continue;
            };
            if !active.in_flight.is_empty() {
                continue;
            }
            let failed = active.failed.clone();
            let desired = if failed.is_some() {
                TaskStatus::Failed
            } else if active.cancel.is_cancelled() {
                TaskStatus::Cancelled
            } else if active.all_items_done() {
                TaskStatus::Completed
            } else {
                continue;
            };
            if desired == TaskStatus::Failed {
                if let Some(message) = failed.as_deref() {
                    self.terminate_running_failed(&task_id, message).await;
                }
            }
            let now = attempt::now_utc();
            match store::finalize_task(&self.pool, &task_id, desired, &now).await {
                Ok(FinalizeOutcome::Finalized | FinalizeOutcome::AlreadyTerminal) => {
                    self.detach_task(&task_id);
                    progressed = true;
                }
                Ok(FinalizeOutcome::NotReady) => {}
                Err(error) => {
                    warn!("执行器无法完成任务 {task_id}: {error}");
                }
            }
        }
        progressed
    }

    async fn terminate_running_failed(&self, task_id: &str, message: &str) {
        let Ok(Some(task)) = store::load_task(&self.pool, task_id).await else {
            return;
        };
        let Ok(items) = store::load_items(&self.pool, task_id).await else {
            return;
        };
        for item in items {
            let Some(running) = item.latest.as_ref() else {
                continue;
            };
            if running.status != AttemptStatus::Running {
                continue;
            }
            let finished = now_or_after(&running.started_at);
            let outcome = attempt::executor_failure_outcome(
                &task,
                &running.started_at,
                &finished,
                "executor_error",
                message,
            );
            if let Err(error) = store::save_terminal_attempt(
                &self.pool,
                &task,
                &item.item_id,
                running,
                outcome,
                &finished,
            )
            .await
            {
                warn!("执行器无法终止任务 {task_id} 的运行中尝试: {error}");
            }
        }
    }

    fn mark_failed(&mut self, task_id: &str, message: String) {
        if let Some(task) = self.tasks.get_mut(task_id) {
            if task.failed.is_none() {
                task.failed = Some(message);
            }
            task.cancel.cancel();
        }
    }

    fn detach_task(&mut self, task_id: &str) -> Option<ActiveTask> {
        let active = self.tasks.remove(task_id)?;
        if let Some(position) = self.active_order.iter().position(|id| id == task_id) {
            self.active_order.remove(position);
            if position < self.dispatch_cursor {
                self.dispatch_cursor -= 1;
            }
            if self.dispatch_cursor >= self.active_order.len() {
                self.dispatch_cursor = 0;
            }
        }
        Some(active)
    }

    async fn shutdown_now(&mut self) {
        if self.shutting_down {
            return;
        }
        self.shutting_down = true;
        self.pending.clear();
        self.pending_set.clear();
        for task in self.tasks.values() {
            task.cancel.cancel();
        }
        let deadline = tokio::time::Instant::now() + self.config.shutdown_timeout;
        loop {
            if self.tasks.values().all(|task| task.in_flight.is_empty()) {
                break;
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match tokio::time::timeout(remaining, self.done_rx.recv()).await {
                Ok(Some(done)) => self.handle_done(done),
                _ => break,
            }
        }
        self.active_order.clear();
        self.dispatch_cursor = 0;
        for (_, active) in self.tasks.drain() {
            for (_, handle) in active.in_flight {
                handle.abort();
            }
        }
    }
}

fn is_runnable(item: &ItemRecord) -> bool {
    item.latest
        .as_ref()
        .is_none_or(|attempt| attempt.status == AttemptStatus::Running)
}

fn initial_phase(item: &ItemRecord) -> ItemPhase {
    if is_runnable(item) {
        ItemPhase::Pending
    } else {
        ItemPhase::Done
    }
}

fn group_items(
    items: Vec<ItemRecord>,
    phase: impl Fn(&ItemRecord) -> ItemPhase,
) -> Vec<TargetGroup> {
    let mut groups: BTreeMap<i64, Vec<TrackedItem>> = BTreeMap::new();
    for item in items {
        let phase = phase(&item);
        groups
            .entry(item.target_index)
            .or_default()
            .push(TrackedItem {
                record: item,
                phase,
            });
    }
    groups
        .into_values()
        .map(|items| TargetGroup { items })
        .collect()
}

struct ItemJob {
    pool: SqlitePool,
    config: Arc<ExecutorConfig>,
    dispatcher: Arc<CaptureDispatcher>,
    task: TaskRecord,
    item: ItemRecord,
    task_cancel: CancellationToken,
    done_tx: mpsc::UnboundedSender<ItemDone>,
}

impl ItemJob {
    async fn run(&self) -> Result<(), ExecutorError> {
        if self.task_cancel.is_cancelled() {
            return Ok(());
        }
        if store::task_status(&self.pool, &self.task.task_id).await? != Some(TaskStatus::Running) {
            return Ok(());
        }
        let running = match &self.item.latest {
            Some(attempt) if attempt.status == AttemptStatus::Running => attempt.clone(),
            Some(_) => return Ok(()),
            None => {
                let now = attempt::now_utc();
                match store::create_initial_attempt(
                    &self.pool,
                    &self.task,
                    &self.item.item_id,
                    &now,
                )
                .await
                {
                    Ok(running) => running,
                    Err(error) => {
                        if store::task_status(&self.pool, &self.task.task_id).await?
                            != Some(TaskStatus::Running)
                        {
                            return Ok(());
                        }
                        return Err(error);
                    }
                }
            }
        };
        if self.task_cancel.is_cancelled()
            || store::task_status(&self.pool, &self.task.task_id).await?
                != Some(TaskStatus::Running)
        {
            let finished = now_or_after(&running.started_at);
            let outcome = attempt::cancelled_outcome(
                &self.task,
                &running.started_at,
                &finished,
                "任务取消，未发起采集",
            );
            self.save_terminal(&running, outcome, &finished).await?;
            return Ok(());
        }
        if self.task.task_type == TaskType::Video {
            let (platform, _) = self.dispatcher.video_platform(&self.item.target);
            if self.item.platform.as_deref() != Some(platform.as_str()) {
                if let Err(error) = set_item_platform(
                    &self.pool,
                    &self.task.task_id,
                    &self.item.item_id,
                    Some(platform.as_str()),
                )
                .await
                {
                    warn!("执行器无法写入视频平台元数据: {error}");
                }
            }
        }
        let outcome = match target::validate_target(
            self.task.task_type,
            &self.item.target,
            self.config.allow_private_targets,
        )
        .await
        {
            Err(message) => {
                let finished = now_or_after(&running.started_at);
                attempt::blocked_outcome(&self.task, &running.started_at, &finished, &message)
            }
            Ok(()) => {
                if store::task_status(&self.pool, &self.task.task_id).await?
                    != Some(TaskStatus::Running)
                    || self.task_cancel.is_cancelled()
                {
                    let finished = now_or_after(&running.started_at);
                    attempt::cancelled_outcome(
                        &self.task,
                        &running.started_at,
                        &finished,
                        "任务取消，未发起采集",
                    )
                } else {
                    self.capture_with_budget(&running).await
                }
            }
        };
        let finished = now_or_after(&running.started_at);
        self.save_terminal(&running, outcome, &finished).await
    }

    async fn capture_with_budget(
        &self,
        running: &AttemptRecord,
    ) -> crate::capture::outcome::CaptureOutcome {
        let item_cancel = self.task_cancel.child_token();
        let capture_cancel = item_cancel.clone();
        let mut future = Box::pin(self.dispatcher.capture(
            &self.task,
            &self.item.target,
            &running.started_at,
            capture_cancel,
        ));
        let mut timed_out = false;
        let mut captured = None;
        tokio::select! {
            outcome = future.as_mut() => {
                captured = Some(outcome);
            }
            _ = tokio::time::sleep(self.config.item_timeout) => {
                timed_out = true;
                item_cancel.cancel();
                if let Ok(outcome) = tokio::time::timeout(self.config.cancel_grace, future.as_mut()).await {
                    captured = Some(outcome);
                }
            }
        }
        if timed_out {
            drop(future);
            let finished = now_or_after(&running.started_at);
            if self.task_cancel.is_cancelled() {
                return attempt::cancelled_outcome(
                    &self.task,
                    &running.started_at,
                    &finished,
                    "任务在运行预算内被取消",
                );
            }
            return attempt::timed_out_outcome(
                &self.task,
                &running.started_at,
                &finished,
                "采集超出执行器运行预算",
            );
        }
        match captured {
            Some(outcome) => outcome,
            None => {
                let finished = now_or_after(&running.started_at);
                attempt::executor_failure_outcome(
                    &self.task,
                    &running.started_at,
                    &finished,
                    "capture_missing",
                    "采集器未返回结果",
                )
            }
        }
    }

    async fn save_terminal(
        &self,
        running: &AttemptRecord,
        outcome: crate::capture::outcome::CaptureOutcome,
        finished: &str,
    ) -> Result<(), ExecutorError> {
        match store::save_terminal_attempt(
            &self.pool,
            &self.task,
            &self.item.item_id,
            running,
            outcome,
            finished,
        )
        .await
        {
            Ok(_) => Ok(()),
            Err(error) => {
                let status = store::attempt_status(&self.pool, &running.attempt_id).await?;
                if status.is_some_and(|status| status != AttemptStatus::Running) {
                    return Ok(());
                }
                if store::task_status(&self.pool, &self.task.task_id).await?
                    != Some(TaskStatus::Running)
                {
                    return Ok(());
                }
                Err(error)
            }
        }
    }
}

fn spawn_item(job: ItemJob, permit: OwnedSemaphorePermit) -> JoinHandle<()> {
    tokio::spawn(async move {
        let _permit = permit;
        let result = std::panic::AssertUnwindSafe(job.run()).catch_unwind().await;
        let error = match result {
            Ok(Ok(())) => None,
            Ok(Err(error)) => Some(error.message),
            Err(_) => Some("item worker panicked".to_string()),
        };
        let _ = job.done_tx.send(ItemDone {
            task_id: job.task.task_id.clone(),
            item_id: job.item.item_id.clone(),
            error,
        });
    })
}
