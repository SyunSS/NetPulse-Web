use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::http::StatusCode;
use chrono::{DateTime, Duration as ChronoDuration, SecondsFormat, Utc};
use serde_json::{json, Value};
use sqlx::SqlitePool;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::config::{
    AppConfig, BrowserConfig, DatabaseConfig, JwtConfig, LoggingConfig, ServerConfig,
    StorageConfig, TaskConfig, VideoBrowserConfig,
};
use crate::measurement::ids;
use crate::measurement::model::{
    Attempt, AttemptError, AttemptStatus, CreateTaskRequest, InvalidReason, Mode, Playback,
    PlaybackState, Reason, ReasonCode, Sample, SampleStatus, Source, StartupEvidence, Task,
    TaskDetail, TaskStatus, TaskType, Unit, Validity,
};
use crate::measurement::repository::{
    create_task, read_task_detail, save_attempt, set_task_status,
};
use crate::utils::ratelimit::RateLimiter;
use crate::utils::response::{AppState, ProgressMessage, TaskJob};

use super::executor::{ExecutorError, TaskExecutor};
use super::overview::{DimKey, Granularity};

const PASSWORD: &str = "Passw0rd!";

struct TestUser {
    id: String,
    token: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ExecutorCall {
    Submit(String),
    Retry {
        task_id: String,
        item_ids: Vec<String>,
    },
    Cancel(String),
}

struct ChannelExecutor {
    sender: mpsc::UnboundedSender<ExecutorCall>,
}

#[async_trait]
impl TaskExecutor for ChannelExecutor {
    async fn submit_task(&self, task_id: &str) -> Result<(), ExecutorError> {
        self.sender
            .send(ExecutorCall::Submit(task_id.to_string()))
            .map_err(|error| ExecutorError::new(error.to_string()))
    }

    async fn retry_items(&self, task_id: &str, item_ids: &[String]) -> Result<(), ExecutorError> {
        self.sender
            .send(ExecutorCall::Retry {
                task_id: task_id.to_string(),
                item_ids: item_ids.to_vec(),
            })
            .map_err(|error| ExecutorError::new(error.to_string()))
    }

    async fn cancel_task(&self, task_id: &str) -> Result<(), ExecutorError> {
        self.sender
            .send(ExecutorCall::Cancel(task_id.to_string()))
            .map_err(|error| ExecutorError::new(error.to_string()))
    }
}

struct TestServer {
    base: String,
    client: reqwest::Client,
    pool: SqlitePool,
    path: PathBuf,
    handle: JoinHandle<()>,
}

fn test_config(database_path: &str) -> AppConfig {
    AppConfig {
        server: ServerConfig {
            host: "127.0.0.1".to_string(),
            port: 0,
            trusted_proxies: Vec::new(),
        },
        database: DatabaseConfig {
            path: database_path.to_string(),
        },
        logging: LoggingConfig {
            level: "error".to_string(),
            file_dir: "./logs".to_string(),
            format: "console".to_string(),
            console: false,
            file: false,
        },
        browser: BrowserConfig {
            path: "/usr/bin/chromium".to_string(),
            headless: true,
        },
        task: TaskConfig {
            concurrency: 1,
            timeout_seconds: 30,
            allow_private_targets: false,
        },
        storage: StorageConfig {
            screenshot_dir: "./storage/screenshots".to_string(),
            excel_dir: "./storage/excel".to_string(),
            secure_dir: "./storage/secure".to_string(),
        },
        jwt: JwtConfig {
            secret: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string(),
            expiration_hours: 24,
        },
        video_platforms: Vec::new(),
        video_browser: VideoBrowserConfig {
            path: "/usr/bin/chromium".to_string(),
            headless: true,
            user_data_dir: None,
        },
    }
}

impl TestServer {
    async fn start(executor: Option<Arc<dyn TaskExecutor>>) -> Self {
        let path = std::env::temp_dir().join(format!(
            "netpulse-v2-api-{}-{}.sqlite",
            std::process::id(),
            Uuid::new_v4().simple()
        ));
        let path_text = path.to_string_lossy().to_string();
        let pool = crate::database::init_db(&path_text)
            .await
            .expect("temporary database initializes");
        let config = test_config(&path_text);
        let (task_tx, _task_rx) = mpsc::channel::<TaskJob>(4);
        let (progress_tx, _progress_rx) = broadcast::channel::<ProgressMessage>(8);
        let (cancel_tx, _cancel_rx) = broadcast::channel::<String>(8);
        let state = AppState {
            db: pool.clone(),
            config,
            task_tx,
            progress_tx,
            cancel_tx,
            rate_limiter: Arc::new(RateLimiter::new(100_000, 60)),
            task_executor: executor,
        };
        let app = crate::api::build_router(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test listener");
        let address = listener.local_addr().expect("listener address");
        let handle = tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await;
        });
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .expect("http client");
        Self {
            base: format!("http://{address}"),
            client,
            pool,
            path,
            handle,
        }
    }

    async fn stop(self) {
        self.handle.abort();
        self.pool.close().await;
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(PathBuf::from(format!("{}-wal", self.path.display())));
        let _ = std::fs::remove_file(PathBuf::from(format!("{}-shm", self.path.display())));
    }

    async fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut builder = self
            .client
            .request(method, format!("{}{}", self.base, path));
        if let Some(token) = token {
            builder = builder.bearer_auth(token);
        }
        if let Some(body) = body {
            builder = builder.json(&body);
        }
        let response = builder.send().await.expect("http request");
        let status = response.status();
        let value = response.json::<Value>().await.unwrap_or(Value::Null);
        (status, value)
    }

    async fn get(&self, path: &str, token: Option<&str>) -> (StatusCode, Value) {
        self.request(reqwest::Method::GET, path, token, None).await
    }

    async fn post(
        &self,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        self.request(reqwest::Method::POST, path, token, body).await
    }

    async fn user(&self, username: &str) -> TestUser {
        let credentials = json!({
            "username": username,
            "password": PASSWORD,
        });
        let (status, body) = self
            .post("/api/auth/register", None, Some(credentials.clone()))
            .await;
        assert_eq!(status, StatusCode::OK, "register failed: {body}");
        assert_eq!(body["code"], 0, "register failed: {body}");
        let (status, body) = self.post("/api/auth/login", None, Some(credentials)).await;
        assert_eq!(status, StatusCode::OK, "login failed: {body}");
        assert_eq!(body["code"], 0, "login failed: {body}");
        TestUser {
            id: body["data"]["user"]["id"]
                .as_str()
                .expect("login user id")
                .to_string(),
            token: body["data"]["token"]
                .as_str()
                .expect("login token")
                .to_string(),
        }
    }
}

fn assert_error(body: &Value, code: &str) {
    assert!(
        body["request_id"]
            .as_str()
            .is_some_and(|value| !value.is_empty()),
        "missing request_id: {body}"
    );
    assert_eq!(body["error"]["code"], code, "unexpected error body: {body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .is_some_and(|value| !value.is_empty()),
        "missing error message: {body}"
    );
    assert!(
        body["error"]["retryable"].is_boolean(),
        "missing retryable: {body}"
    );
    assert!(
        body["error"].get("details").is_none(),
        "details must stay omitted: {body}"
    );
}

fn at(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .expect("valid fixture timestamp")
        .with_timezone(&Utc)
}

fn stamp(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn default_observed_value(metric: &crate::measurement::model::MetricDefinition) -> f64 {
    if metric.unit == Unit::StatusCode {
        200.0
    } else if metric.unit == Unit::Ratio {
        0.0
    } else {
        1.0
    }
}

fn reason_for(status: SampleStatus) -> Option<ReasonCode> {
    match status {
        SampleStatus::Observed => None,
        SampleStatus::Nullable => Some(ReasonCode::NoCandidates),
        SampleStatus::NotCollected => Some(ReasonCode::WindowClosed),
        SampleStatus::Unsupported => Some(ReasonCode::NotExposed),
        SampleStatus::CollectionFailed => Some(ReasonCode::Timeout),
        SampleStatus::Blocked => Some(ReasonCode::AutoplayBlocked),
    }
}

fn build_samples(
    task: &Task,
    start: &str,
    finish: &str,
    overrides: &[(&str, SampleStatus, Option<f64>)],
) -> Vec<Sample> {
    let mut samples = Vec::new();
    for metric_id in &task.metric_ids {
        let metric = crate::measurement::catalog::definition(metric_id)
            .expect("task metric definition exists");
        let (status, value) = overrides
            .iter()
            .find(|(id, _, _)| *id == metric_id.as_str())
            .map(|(_, status, value)| (*status, *value))
            .unwrap_or((SampleStatus::Observed, Some(default_observed_value(metric))));
        let value = match status {
            SampleStatus::Observed => Some(value.unwrap_or_else(|| default_observed_value(metric))),
            _ => None,
        };
        let reason = reason_for(status).map(|code| Reason {
            code,
            message: None,
        });
        samples.push(Sample {
            sample_id: ids::sample_id(),
            metric_id: metric.metric_id.clone(),
            definition_version: metric.version.clone(),
            status,
            value,
            unit: metric.unit,
            source: Source {
                kind: metric.source_kind,
                name: "tests.probe".to_string(),
                version: Some("1".to_string()),
            },
            precision_digits: metric.precision_digits,
            observed_window: crate::measurement::model::Window {
                started_at: start.to_string(),
                ended_at: finish.to_string(),
            },
            reason,
        });
    }
    samples
}

fn playback_for(task: &Task, state: PlaybackState, canceled: bool) -> Option<Playback> {
    if task.task_type != TaskType::Video {
        return None;
    }
    Some(Playback {
        state,
        play_success: state == PlaybackState::Played,
        ended: false,
        canceled,
        startup_evidence: (state == PlaybackState::Played).then_some(StartupEvidence::Rvfc),
    })
}

fn terminal_attempt(
    task: &Task,
    sequence: u32,
    retry_of: Option<String>,
    start: &str,
    finish: &str,
    status: AttemptStatus,
    overrides: &[(&str, SampleStatus, Option<f64>)],
) -> Attempt {
    let (validity, invalid_reasons, error, playback) = match status {
        AttemptStatus::Completed => (
            Validity::Valid,
            Vec::new(),
            None,
            playback_for(task, PlaybackState::Played, false),
        ),
        AttemptStatus::Failed => (
            Validity::Valid,
            Vec::new(),
            Some(AttemptError {
                code: "timeout".to_string(),
                message: "fixture failure".to_string(),
            }),
            playback_for(task, PlaybackState::Failed, false),
        ),
        AttemptStatus::Cancelled => (
            Validity::Invalid,
            vec![InvalidReason::CanceledPartial],
            Some(AttemptError {
                code: "canceled_by_user".to_string(),
                message: "fixture cancellation".to_string(),
            }),
            playback_for(task, PlaybackState::Failed, true),
        ),
        AttemptStatus::Running => (Validity::Valid, Vec::new(), None, None),
    };
    Attempt {
        attempt_id: ids::attempt_id(),
        sequence,
        kind: if sequence == 1 { "initial" } else { "retry" }.to_string(),
        retry_of_attempt_id: retry_of,
        status,
        validity,
        invalid_reasons,
        playback,
        started_at: start.to_string(),
        finished_at: (status != AttemptStatus::Running).then(|| finish.to_string()),
        error,
        samples: if status == AttemptStatus::Running {
            Vec::new()
        } else {
            build_samples(task, start, finish, overrides)
        },
        artifacts: Vec::new(),
        events: Vec::new(),
    }
}

fn running_attempt(task: &Task, sequence: u32, retry_of: Option<String>, start: &str) -> Attempt {
    Attempt {
        attempt_id: ids::attempt_id(),
        sequence,
        kind: if sequence == 1 { "initial" } else { "retry" }.to_string(),
        retry_of_attempt_id: retry_of,
        status: AttemptStatus::Running,
        validity: Validity::Valid,
        invalid_reasons: Vec::new(),
        playback: playback_for(task, PlaybackState::NotStarted, false),
        started_at: start.to_string(),
        finished_at: None,
        error: None,
        samples: Vec::new(),
        artifacts: Vec::new(),
        events: Vec::new(),
    }
}

async fn create_seeded_task(
    pool: &SqlitePool,
    user_id: &str,
    task_type: TaskType,
    mode: Mode,
    targets: &[&str],
    repeat_count: u32,
    max_attempts: u32,
    created_at: &str,
) -> TaskDetail {
    let request = CreateTaskRequest {
        task_type: Some(task_type),
        mode: Some(mode),
        targets: Some(targets.iter().map(|target| target.to_string()).collect()),
        repeat_count: Some(repeat_count),
        max_attempts: Some(max_attempts),
        metric_ids: None,
    };
    create_task(pool, user_id, &request, created_at)
        .await
        .expect("seed task")
}

async fn finish_single_attempt_task(
    pool: &SqlitePool,
    detail: &TaskDetail,
    item_index: usize,
    attempt: &Attempt,
    task_status: TaskStatus,
    finished_at: &str,
) {
    let item = &detail.items[item_index];
    if task_status == TaskStatus::Completed {
        let _ = set_task_status(
            pool,
            &detail.task.task_id,
            TaskStatus::Running,
            &attempt.started_at,
        )
        .await;
    }
    save_attempt(pool, &detail.task.task_id, &item.item_id, attempt)
        .await
        .expect("save fixture attempt");
    set_task_status(pool, &detail.task.task_id, task_status, finished_at)
        .await
        .expect("finish fixture task");
}

impl TestServer {
    async fn raw_get(
        &self,
        path: &str,
        token: Option<&str>,
    ) -> (StatusCode, reqwest::header::HeaderMap, Vec<u8>) {
        let mut builder = self.client.get(format!("{}{}", self.base, path));
        if let Some(token) = token {
            builder = builder.bearer_auth(token);
        }
        let response = builder.send().await.expect("http request");
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = response.bytes().await.expect("response body").to_vec();
        (status, headers, bytes)
    }
}

async fn api_task(server: &TestServer, token: &str, body: Value) -> Value {
    let (status, response) = server.post("/api/v2/tasks", Some(token), Some(body)).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "create task failed: {response}"
    );
    response["data"].clone()
}

fn overview_body(
    from: &str,
    to: &str,
    timezone: &str,
    granularity: Granularity,
    dimensions: Vec<super::overview::DimKey>,
    metrics: Vec<(&str, &str)>,
) -> Value {
    let mut query = json!({
        "from": from,
        "to": to,
        "timezone": timezone,
        "granularity": serde_json::to_value(granularity).unwrap(),
        "dimensions": dimensions,
        "metrics": metrics
            .into_iter()
            .map(|(metric_id, aggregation)| json!({"metric_id": metric_id, "aggregation": aggregation}))
            .collect::<Vec<_>>(),
        "filters": {},
        "comparison": "none",
        "anomaly_rule": null,
    });
    query["comparison"] = json!("none");
    query
}

#[tokio::test]
async fn tasks_require_auth_and_isolate_users() {
    let server = TestServer::start(None).await;
    let alice = server.user("alice").await;
    let bob = server.user("bob").await;

    let (status, body) = server.get("/api/v2/tasks", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_error(&body, "forbidden");

    let created = api_task(
        &server,
        &alice.token,
        json!({"task_type": "website", "mode": "quick", "targets": ["http://example.test/one"]}),
    )
    .await;
    let task_id = created["task"]["task_id"].as_str().unwrap().to_string();
    assert_eq!(created["task"]["status"], "queued");
    assert_eq!(created["items"].as_array().unwrap().len(), 1);
    assert!(created["task"]["finished_at"].is_null());

    let (status, body) = server
        .get(&format!("/api/v2/tasks/{task_id}"), Some(&alice.token))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["task"]["task_id"], task_id);
    assert!(body["data"].get("metric_definitions").is_some());

    for path in [
        format!("/api/v2/tasks/{task_id}"),
        format!("/api/v2/tasks/{task_id}/results"),
        format!("/api/v2/tasks/{task_id}/export"),
    ] {
        let (status, body) = server.get(&path, Some(&bob.token)).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "cross-user read leaked {path}: {body}"
        );
        assert_error(&body, "not_found");
    }
    let (status, body) = server
        .post(
            &format!("/api/v2/tasks/{task_id}/retry"),
            Some(&bob.token),
            Some(json!({"item_ids": []})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_error(&body, "not_found");
    let (status, body) = server
        .post(
            &format!("/api/v2/tasks/{task_id}/cancel"),
            Some(&bob.token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_error(&body, "not_found");

    let (status, body) = server
        .get("/api/v2/tasks?page=1&page_size=20", Some(&bob.token))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["total"], 0);
    assert!(body["data"]["items"].as_array().unwrap().is_empty());

    let (status, body) = server
        .get("/api/v2/tasks?page=1&page_size=20", Some(&alice.token))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["total"], 1);
    assert_eq!(body["data"]["items"][0]["task_id"], task_id);

    let (status, body) = server
        .get(
            &format!("/api/v2/tasks/{task_id}/results"),
            Some(&alice.token),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["scope"], "task");
    assert_eq!(body["data"]["scope_id"], task_id);
    assert_eq!(
        body["data"]["tasks"][0]["items"][0]["platform"],
        Value::Null
    );

    let (status, body) = server
        .post(
            &format!("/api/v2/tasks/{task_id}/cancel"),
            Some(&alice.token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(body["data"]["task"]["status"], "cancelled");
    let (status, body) = server
        .post(
            &format!("/api/v2/tasks/{task_id}/cancel"),
            Some(&alice.token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(body["data"]["task"]["status"], "cancelled");

    let (status, body) = server.get("/api/v2/metrics", Some(&alice.token)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["catalog_version"], "1.0.0");
    assert_eq!(body["data"]["modes"].as_array().unwrap().len(), 8);
    assert!(!body["data"]["metrics"].as_array().unwrap().is_empty());

    server.stop().await;
}

#[tokio::test]
async fn task_pagination_uses_page_and_page_size() {
    let server = TestServer::start(None).await;
    let user = server.user("pager").await;
    let mut task_ids = Vec::new();
    for index in 0..3 {
        let created = api_task(
            &server,
            &user.token,
            json!({
                "task_type": "ping",
                "mode": "quick",
                "targets": [format!("host{index}.example.test")],
            }),
        )
        .await;
        task_ids.push(created["task"]["task_id"].as_str().unwrap().to_string());
    }
    let (status, body) = server
        .get("/api/v2/tasks?page=1&page_size=2", Some(&user.token))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["page"], 1);
    assert_eq!(body["data"]["page_size"], 2);
    assert_eq!(body["data"]["total"], 3);
    assert_eq!(body["data"]["items"].as_array().unwrap().len(), 2);
    let (status, body) = server
        .get("/api/v2/tasks?page=2&page_size=2", Some(&user.token))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["items"].as_array().unwrap().len(), 1);
    let seen: HashSet<String> = body["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .chain(
            server
                .get("/api/v2/tasks?page=1&page_size=2", Some(&user.token))
                .await
                .1["data"]["items"]
                .as_array()
                .unwrap()
                .iter(),
        )
        .map(|task| task["task_id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(seen.len(), 3);
    assert_eq!(seen, task_ids.into_iter().collect());
    let (status, body) = server
        .get("/api/v2/tasks?page=3&page_size=2", Some(&user.token))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["data"]["items"].as_array().unwrap().is_empty());
    server.stop().await;
}

#[tokio::test]
async fn invalid_inputs_return_contract_errors() {
    let server = TestServer::start(None).await;
    let user = server.user("validator").await;
    for path in [
        "/api/v2/tasks?page=0",
        "/api/v2/tasks?page_size=0",
        "/api/v2/tasks?page_size=101",
        "/api/v2/tasks?page=1&page_size=20&unexpected=1",
    ] {
        let (status, body) = server.get(path, Some(&user.token)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}: {body}");
        assert_error(&body, "invalid_request");
    }
    let invalid_creates = [
        json!({"task_type": "website", "mode": "quick", "targets": []}),
        json!({"task_type": "website", "mode": "quick", "targets": ["http://a.test", "http://a.test"]}),
        json!({"task_type": "website", "mode": "quick", "targets": ["http://a.test"], "metric_ids": ["video.startup_ms"]}),
        json!({"task_type": "website", "mode": "quick", "targets": ["http://a.test"], "repeat_count": 0}),
        json!({"task_type": "website", "mode": "quick", "targets": ["http://a.test"], "unknown": true}),
    ];
    for body in invalid_creates {
        let (status, response) = server
            .post("/api/v2/tasks", Some(&user.token), Some(body))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{response}");
        assert_error(&response, "invalid_request");
    }
    let (status, body) = server
        .post(
            "/api/v2/tasks",
            Some(&user.token),
            Some(json!({"task_type": "website"})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_error(&body, "invalid_request");

    let (status, body) = server
        .get("/api/v2/events?limit=0", Some(&user.token))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_error(&body, "invalid_request");
    let (status, body) = server
        .get("/api/v2/events?after=not-a-cursor", Some(&user.token))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_error(&body, "cursor_invalid");
    let (status, body) = server
        .get("/api/v2/events?task_id=bad", Some(&user.token))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_error(&body, "invalid_request");

    let (status, body) = server
        .get("/api/v2/events?limit=1", Some(&user.token))
        .await;
    assert_eq!(status, StatusCode::OK);
    let cursor = body["data"]["next_cursor"].as_str().unwrap().to_string();
    let (status, body) = server
        .get(
            &format!("/api/v2/events?limit=1&after={cursor}&task_id=tsk_other"),
            Some(&user.token),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_error(&body, "cursor_invalid");

    let invalid_overviews = [
        overview_body(
            "2026-01-01T00:00:00Z",
            "2026-01-01T00:00:00Z",
            "UTC",
            Granularity::Total,
            vec![],
            vec![("website.lcp_ms", "mean")],
        ),
        overview_body(
            "2026-01-01T00:00:00Z",
            "2026-01-01T01:00:00Z",
            "Not/AZone",
            Granularity::Total,
            vec![],
            vec![("website.lcp_ms", "mean")],
        ),
        overview_body(
            "2026-01-01T00:00:00Z",
            "2026-01-01T01:00:00Z",
            "UTC",
            Granularity::Total,
            vec![],
            vec![("website.unknown", "mean")],
        ),
        overview_body(
            "2026-01-01T00:00:00Z",
            "2026-01-01T01:00:00Z",
            "UTC",
            Granularity::Total,
            vec![],
            vec![("website.response_status", "mean")],
        ),
        overview_body(
            "2026-01-01T00:00:00Z",
            "2026-01-01T01:00:00Z",
            "UTC",
            Granularity::Total,
            vec![],
            vec![],
        ),
    ];
    for body in invalid_overviews {
        let (status, response) = server
            .post("/api/v2/overview", Some(&user.token), Some(body))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{response}");
        assert_error(&response, "invalid_request");
    }
    let (status, body) = server
        .post(
            "/api/v2/overview",
            Some(&user.token),
            Some(json!({"bogus": true})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_error(&body, "invalid_request");

    let (status, body) = server
        .post(
            "/api/v2/tasks/tsk_missing/retry",
            Some(&user.token),
            Some(json!({"item_ids": ["bad"]})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_error(&body, "invalid_request");
    server.stop().await;
}

async fn seed_website_task(
    server: &TestServer,
    user_id: &str,
    finished: DateTime<Utc>,
    target: &str,
    overrides: &[(&str, SampleStatus, Option<f64>)],
) -> TaskDetail {
    let created_at = stamp(finished - ChronoDuration::minutes(10));
    let detail = create_seeded_task(
        &server.pool,
        user_id,
        TaskType::Website,
        Mode::Quick,
        &[target],
        1,
        1,
        &created_at,
    )
    .await;
    let attempt = terminal_attempt(
        &detail.task,
        1,
        None,
        &stamp(finished - ChronoDuration::minutes(5)),
        &stamp(finished),
        AttemptStatus::Completed,
        overrides,
    );
    finish_single_attempt_task(
        &server.pool,
        &detail,
        0,
        &attempt,
        TaskStatus::Completed,
        &stamp(finished),
    )
    .await;
    detail
}

#[tokio::test]
async fn overview_buckets_use_iana_timezone_and_dst() {
    let server = TestServer::start(None).await;
    let user = server.user("overview-dst").await;

    for finished in [
        "2026-03-08T06:30:00.000Z",
        "2026-03-08T07:30:00.000Z",
        "2026-03-08T08:30:00.000Z",
    ] {
        seed_website_task(
            &server,
            &user.id,
            at(finished),
            "http://dst.test/spring",
            &[],
        )
        .await;
    }
    let body = overview_body(
        "2026-03-08T06:00:00.000Z",
        "2026-03-08T09:00:00.000Z",
        "America/New_York",
        Granularity::Hour,
        vec![],
        vec![("website.lcp_ms", "mean")],
    );
    let (status, response) = server
        .post("/api/v2/overview", Some(&user.token), Some(body))
        .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let buckets: Vec<&str> = response["data"]["series"]
        .as_array()
        .unwrap()
        .iter()
        .map(|series| series["bucket_start"].as_str().unwrap())
        .collect();
    assert_eq!(
        buckets,
        vec![
            "2026-03-08T06:00:00.000Z",
            "2026-03-08T07:00:00.000Z",
            "2026-03-08T08:00:00.000Z"
        ]
    );

    for finished in [
        "2026-11-01T05:30:00.000Z",
        "2026-11-01T06:30:00.000Z",
        "2026-11-01T07:30:00.000Z",
    ] {
        seed_website_task(&server, &user.id, at(finished), "http://dst.test/fall", &[]).await;
    }
    let body = overview_body(
        "2026-11-01T04:00:00.000Z",
        "2026-11-01T08:00:00.000Z",
        "America/New_York",
        Granularity::Hour,
        vec![],
        vec![("website.lcp_ms", "mean")],
    );
    let (status, response) = server
        .post("/api/v2/overview", Some(&user.token), Some(body))
        .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let series = response["data"]["series"].as_array().unwrap();
    let buckets: Vec<&str> = series
        .iter()
        .map(|entry| entry["bucket_start"].as_str().unwrap())
        .collect();
    assert_eq!(
        buckets,
        vec![
            "2026-11-01T05:00:00.000Z",
            "2026-11-01T06:00:00.000Z",
            "2026-11-01T07:00:00.000Z"
        ]
    );
    for entry in series {
        assert_eq!(entry["execution"]["completed"], 1);
    }

    seed_website_task(
        &server,
        &user.id,
        at("2026-01-04T15:59:00.000Z"),
        "http://week.test/sunday",
        &[],
    )
    .await;
    seed_website_task(
        &server,
        &user.id,
        at("2026-01-04T16:01:00.000Z"),
        "http://week.test/monday",
        &[],
    )
    .await;
    let body = overview_body(
        "2026-01-04T00:00:00.000Z",
        "2026-01-06T00:00:00.000Z",
        "Asia/Shanghai",
        Granularity::Week,
        vec![],
        vec![("website.lcp_ms", "mean")],
    );
    let (status, response) = server
        .post("/api/v2/overview", Some(&user.token), Some(body))
        .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let buckets: Vec<&str> = response["data"]["series"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["bucket_start"].as_str().unwrap())
        .collect();
    assert_eq!(
        buckets,
        vec!["2025-12-28T16:00:00.000Z", "2026-01-04T16:00:00.000Z"]
    );
    server.stop().await;
}

#[tokio::test]
async fn overview_keeps_zero_and_excludes_non_observed_from_denominators() {
    let server = TestServer::start(None).await;
    let user = server.user("overview-quality").await;
    let finished_a = at("2026-02-01T10:00:00.000Z");
    let finished_b = finished_a + ChronoDuration::minutes(1);
    let finished_c = finished_a + ChronoDuration::minutes(2);
    let detail_a = seed_website_task(
        &server,
        &user.id,
        finished_a,
        "http://zero.test/quality",
        &[
            (
                "website.response_status",
                SampleStatus::Observed,
                Some(200.0),
            ),
            ("website.cls", SampleStatus::Observed, Some(0.0)),
            ("website.lcp_ms", SampleStatus::Blocked, None),
            ("website.fcp_ms", SampleStatus::CollectionFailed, None),
        ],
    )
    .await;
    seed_website_task(
        &server,
        &user.id,
        finished_b,
        "http://zero.test/quality",
        &[
            (
                "website.response_status",
                SampleStatus::Observed,
                Some(404.0),
            ),
            ("website.cls", SampleStatus::Observed, Some(0.0)),
            ("website.lcp_ms", SampleStatus::Observed, Some(100.0)),
            ("website.fcp_ms", SampleStatus::Observed, Some(50.0)),
        ],
    )
    .await;
    let detail_c = seed_website_task(
        &server,
        &user.id,
        finished_c,
        "http://blocked.test/quality",
        &[("website.lcp_ms", SampleStatus::Blocked, None)],
    )
    .await;

    let body = overview_body(
        "2026-02-01T09:00:00.000Z",
        "2026-02-01T11:00:00.000Z",
        "UTC",
        Granularity::Total,
        vec![DimKey::Target],
        vec![
            ("website.cls", "mean"),
            ("website.response_status", "success_ratio"),
            ("website.lcp_ms", "mean"),
            ("website.fcp_ms", "mean"),
        ],
    );
    let (status, response) = server
        .post("/api/v2/overview", Some(&user.token), Some(body))
        .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let series = response["data"]["series"].as_array().unwrap();
    assert_eq!(series.len(), 2);
    let zero = series
        .iter()
        .find(|entry| entry["dimensions"]["target"] == "http://zero.test/quality")
        .expect("zero series");
    let aggregates = zero["aggregates"].as_array().unwrap();
    let cls = &aggregates[0];
    assert_eq!(cls["aggregation"], "mean");
    assert_eq!(cls["value"], 0.0);
    assert_eq!(cls["numerator"], 0.0);
    assert_eq!(cls["denominator"], 2);
    assert_eq!(cls["status"], "observed");
    assert_eq!(cls["counts"]["observed"], 2);
    let status_ratio = &aggregates[1];
    assert_eq!(status_ratio["aggregation"], "success_ratio");
    assert_eq!(status_ratio["unit"], "ratio");
    assert_eq!(status_ratio["value"], 0.5);
    assert_eq!(status_ratio["numerator"], 1.0);
    assert_eq!(status_ratio["denominator"], 2);
    let lcp = &aggregates[2];
    assert_eq!(lcp["value"], 100.0);
    assert_eq!(lcp["denominator"], 1);
    assert_eq!(lcp["counts"]["blocked"], 1);
    assert_eq!(lcp["counts"]["observed"], 1);
    let fcp = &aggregates[3];
    assert_eq!(fcp["value"], 50.0);
    assert_eq!(fcp["denominator"], 1);
    assert_eq!(fcp["counts"]["collection_failed"], 1);
    assert_eq!(zero["completeness"]["numerator"], 1);
    assert_eq!(zero["completeness"]["denominator"], 2);
    assert_eq!(zero["completeness"]["rate"], 0.5);

    let blocked = series
        .iter()
        .find(|entry| entry["dimensions"]["target"] == "http://blocked.test/quality")
        .expect("blocked series");
    let blocked_lcp = &blocked["aggregates"][2];
    assert!(blocked_lcp["value"].is_null());
    assert_eq!(blocked_lcp["denominator"], 0);
    assert_eq!(blocked_lcp["status"], "blocked");
    assert_eq!(blocked_lcp["counts"]["blocked"], 1);
    assert_eq!(blocked["completeness"]["numerator"], 0);
    assert_eq!(blocked["completeness"]["denominator"], 1);

    let anomalies = response["data"]["anomalies"].as_array().unwrap();
    assert!(anomalies.iter().any(|anomaly| {
        anomaly["kind"] == "blocked"
            && anomaly["metric_id"] == "website.lcp_ms"
            && anomaly["evidence"][0]["sample_id"].is_string()
    }));
    let no_data: Vec<&Value> = anomalies
        .iter()
        .filter(|anomaly| anomaly["kind"] == "no_data" && anomaly["metric_id"].is_null())
        .collect();
    assert_eq!(no_data.len(), 2);
    let zero_evidence = no_data
        .iter()
        .find(|anomaly| anomaly["dimensions"]["target"] == "http://zero.test/quality")
        .unwrap();
    assert_eq!(
        zero_evidence["evidence"][0]["task_id"],
        detail_a.task.task_id
    );
    let blocked_evidence = no_data
        .iter()
        .find(|anomaly| anomaly["dimensions"]["target"] == "http://blocked.test/quality")
        .unwrap();
    assert_eq!(
        blocked_evidence["evidence"][0]["task_id"],
        detail_c.task.task_id
    );
    server.stop().await;
}

#[tokio::test]
async fn overview_previous_period_and_value_shift() {
    let server = TestServer::start(None).await;
    let user = server.user("overview-compare").await;
    seed_website_task(
        &server,
        &user.id,
        at("2026-01-01T12:00:00.000Z"),
        "http://compare.test/",
        &[("website.lcp_ms", SampleStatus::Observed, Some(100.0))],
    )
    .await;
    let current = seed_website_task(
        &server,
        &user.id,
        at("2026-01-02T12:00:00.000Z"),
        "http://compare.test/",
        &[("website.lcp_ms", SampleStatus::Observed, Some(200.0))],
    )
    .await;
    let mut body = overview_body(
        "2026-01-02T00:00:00.000Z",
        "2026-01-03T00:00:00.000Z",
        "UTC",
        Granularity::Total,
        vec![],
        vec![("website.lcp_ms", "mean")],
    );
    body["comparison"] = json!("previous_period");
    body["anomaly_rule"] = json!({"minimum_denominator": 1, "relative_change_threshold": 0.2});
    let (status, response) = server
        .post("/api/v2/overview", Some(&user.token), Some(body))
        .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(
        response["data"]["series"][0]["aggregates"][0]["value"],
        200.0
    );
    let comparison = &response["data"]["comparison"];
    assert_eq!(comparison["from"], "2026-01-01T00:00:00.000Z");
    assert_eq!(comparison["to"], "2026-01-02T00:00:00.000Z");
    assert_eq!(comparison["series"][0]["aggregates"][0]["value"], 100.0);
    let shift = response["data"]["anomalies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|anomaly| anomaly["kind"] == "value_shift")
        .expect("value_shift anomaly");
    assert_eq!(shift["metric_id"], "website.lcp_ms");
    assert_eq!(shift["baseline"], 100.0);
    assert_eq!(shift["current"], 200.0);
    assert_eq!(shift["evidence"][0]["task_id"], current.task.task_id);

    let mut body = overview_body(
        "2026-01-02T00:00:00.000Z",
        "2026-01-03T00:00:00.000Z",
        "UTC",
        Granularity::Total,
        vec![],
        vec![("website.lcp_ms", "mean")],
    );
    body["comparison"] = json!("none");
    let (status, response) = server
        .post("/api/v2/overview", Some(&user.token), Some(body))
        .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    assert!(response["data"]["comparison"].is_null());
    server.stop().await;
}

fn drain_calls(receiver: &mut mpsc::UnboundedReceiver<ExecutorCall>) -> Vec<ExecutorCall> {
    let mut calls = Vec::new();
    while let Ok(call) = receiver.try_recv() {
        calls.push(call);
    }
    calls
}

#[tokio::test]
async fn retry_is_unavailable_without_executor_and_keeps_state() {
    let server = TestServer::start(None).await;
    let user = server.user("retry-offline").await;
    let created = api_task(
        &server,
        &user.token,
        json!({
            "task_type": "video",
            "mode": "quick",
            "targets": ["https://video.example.test/watch/42"],
            "repeat_count": 2,
            "max_attempts": 2,
        }),
    )
    .await;
    let task_id = created["task"]["task_id"].as_str().unwrap().to_string();
    let (status, body) = server
        .post(
            &format!("/api/v2/tasks/{task_id}/retry"),
            Some(&user.token),
            Some(json!({"item_ids": []})),
        )
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_error(&body, "internal");
    assert_eq!(body["error"]["retryable"], true);
    let (status, body) = server
        .get(&format!("/api/v2/tasks/{task_id}"), Some(&user.token))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["task"]["status"], "queued");
    for item in body["data"]["items"].as_array().unwrap() {
        assert!(item["attempt_ids"].as_array().unwrap().is_empty());
        assert!(item["latest_attempt_id"].is_null());
    }
    server.stop().await;
}

#[tokio::test]
async fn retry_validates_latest_attempt_limits_and_repeat_isolation() {
    let (sender, mut receiver) = mpsc::unbounded_channel();
    let executor = Arc::new(ChannelExecutor { sender });
    let server = TestServer::start(Some(executor)).await;
    let user = server.user("retry-online").await;
    let created = api_task(
        &server,
        &user.token,
        json!({
            "task_type": "video",
            "mode": "quick",
            "targets": ["https://video.example.test/watch/42"],
            "repeat_count": 2,
            "max_attempts": 2,
        }),
    )
    .await;
    let task_id = created["task"]["task_id"].as_str().unwrap().to_string();
    let item_zero = created["items"][0]["item_id"].as_str().unwrap().to_string();
    let item_one = created["items"][1]["item_id"].as_str().unwrap().to_string();
    let calls = drain_calls(&mut receiver);
    assert_eq!(calls, vec![ExecutorCall::Submit(task_id.clone())]);

    let detail = read_task_detail(&server.pool, &task_id).await.unwrap();
    let finished = at("2026-04-01T10:05:00.000Z");
    let started = finished - ChronoDuration::minutes(5);
    let initial_zero = terminal_attempt(
        &detail.task,
        1,
        None,
        &stamp(started),
        &stamp(finished),
        AttemptStatus::Failed,
        &[],
    );
    let initial_one = terminal_attempt(
        &detail.task,
        1,
        None,
        &stamp(started),
        &stamp(finished),
        AttemptStatus::Completed,
        &[],
    );
    set_task_status(&server.pool, &task_id, TaskStatus::Running, &stamp(started))
        .await
        .unwrap();
    save_attempt(&server.pool, &task_id, &item_zero, &initial_zero)
        .await
        .unwrap();
    save_attempt(&server.pool, &task_id, &item_one, &initial_one)
        .await
        .unwrap();
    set_task_status(
        &server.pool,
        &task_id,
        TaskStatus::Completed,
        &stamp(finished),
    )
    .await
    .unwrap();

    let (status, body) = server
        .post(
            &format!("/api/v2/tasks/{task_id}/retry"),
            Some(&user.token),
            Some(json!({"item_ids": []})),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["data"]["task"]["status"], "running");
    let items = body["data"]["items"].as_array().unwrap();
    let zero = items
        .iter()
        .find(|item| item["item_id"] == item_zero)
        .unwrap();
    let one = items
        .iter()
        .find(|item| item["item_id"] == item_one)
        .unwrap();
    assert_eq!(zero["attempt_ids"].as_array().unwrap().len(), 2);
    assert_eq!(one["attempt_ids"].as_array().unwrap().len(), 1);
    let retry_id = zero["latest_attempt_id"].as_str().unwrap().to_string();
    let calls = drain_calls(&mut receiver);
    assert_eq!(
        calls,
        vec![ExecutorCall::Retry {
            task_id: task_id.clone(),
            item_ids: vec![item_zero.clone()],
        }]
    );
    let (status, results) = server
        .get(
            &format!("/api/v2/tasks/{task_id}/results"),
            Some(&user.token),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{results}");
    let result_items = results["data"]["tasks"][0]["items"].as_array().unwrap();
    let retried = result_items
        .iter()
        .find(|item| item["item_id"] == item_zero)
        .unwrap();
    let retry_attempt = retried["attempts"].as_array().unwrap().last().unwrap();
    assert_eq!(retry_attempt["attempt_id"], retry_id);
    assert_eq!(retry_attempt["sequence"], 2);
    assert_eq!(retry_attempt["kind"], "retry");
    assert_eq!(
        retry_attempt["retry_of_attempt_id"],
        initial_zero.attempt_id
    );
    assert_eq!(retry_attempt["status"], "running");
    assert_eq!(retry_attempt["playback"]["state"], "not_started");

    let (status, body) = server
        .post(
            &format!("/api/v2/tasks/{task_id}/retry"),
            Some(&user.token),
            Some(json!({"item_ids": []})),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_error(&body, "conflict");
    assert!(drain_calls(&mut receiver).is_empty());

    let (status, body) = server
        .post(
            &format!("/api/v2/tasks/{task_id}/retry"),
            Some(&user.token),
            Some(json!({"item_ids": [item_one]})),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let one = body["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["item_id"] == item_one)
        .unwrap();
    assert_eq!(one["attempt_ids"].as_array().unwrap().len(), 2);
    assert_eq!(
        drain_calls(&mut receiver),
        vec![ExecutorCall::Retry {
            task_id: task_id.clone(),
            item_ids: vec![item_one.clone()],
        }]
    );

    let created_two = api_task(
        &server,
        &user.token,
        json!({
            "task_type": "video",
            "mode": "quick",
            "targets": ["https://video.example.test/watch/99"],
            "max_attempts": 1,
        }),
    )
    .await;
    let task_two = created_two["task"]["task_id"].as_str().unwrap().to_string();
    let item_two = created_two["items"][0]["item_id"]
        .as_str()
        .unwrap()
        .to_string();
    let _ = drain_calls(&mut receiver);
    let detail_two = read_task_detail(&server.pool, &task_two).await.unwrap();
    let initial_two = terminal_attempt(
        &detail_two.task,
        1,
        None,
        &stamp(started),
        &stamp(finished),
        AttemptStatus::Failed,
        &[],
    );
    set_task_status(
        &server.pool,
        &task_two,
        TaskStatus::Running,
        &stamp(started),
    )
    .await
    .unwrap();
    save_attempt(&server.pool, &task_two, &item_two, &initial_two)
        .await
        .unwrap();
    set_task_status(
        &server.pool,
        &task_two,
        TaskStatus::Failed,
        &stamp(finished),
    )
    .await
    .unwrap();
    let (status, body) = server
        .post(
            &format!("/api/v2/tasks/{task_two}/retry"),
            Some(&user.token),
            Some(json!({"item_ids": []})),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_error(&body, "conflict");
    let (status, body) = server
        .get(&format!("/api/v2/tasks/{task_two}"), Some(&user.token))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["task"]["status"], "failed");
    assert_eq!(
        body["data"]["items"][0]["attempt_ids"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let (status, body) = server
        .post(
            &format!("/api/v2/tasks/{task_two}/retry"),
            Some(&user.token),
            Some(json!({"item_ids": [item_zero]})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_error(&body, "invalid_request");
    let (status, body) = server
        .post(
            &format!("/api/v2/tasks/{task_two}/cancel"),
            Some(&user.token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_error(&body, "conflict");

    let created_three = api_task(
        &server,
        &user.token,
        json!({
            "task_type": "video",
            "mode": "quick",
            "targets": ["https://video.example.test/watch/7"],
        }),
    )
    .await;
    let task_three = created_three["task"]["task_id"]
        .as_str()
        .unwrap()
        .to_string();
    let item_three = created_three["items"][0]["item_id"]
        .as_str()
        .unwrap()
        .to_string();
    let _ = drain_calls(&mut receiver);
    let detail_three = read_task_detail(&server.pool, &task_three).await.unwrap();
    let running = running_attempt(&detail_three.task, 1, None, &stamp(started));
    set_task_status(
        &server.pool,
        &task_three,
        TaskStatus::Running,
        &stamp(started),
    )
    .await
    .unwrap();
    save_attempt(&server.pool, &task_three, &item_three, &running)
        .await
        .unwrap();
    let (status, body) = server
        .post(
            &format!("/api/v2/tasks/{task_three}/cancel"),
            Some(&user.token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["data"]["task"]["status"], "cancelled");
    assert_eq!(
        drain_calls(&mut receiver),
        vec![ExecutorCall::Cancel(task_three.clone())]
    );

    let (status, headers, bytes) = server
        .raw_get(
            &format!("/api/v2/tasks/{task_two}/export?format=csv"),
            Some(&user.token),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("text/csv; charset=utf-8")
    );
    assert!(headers
        .get(reqwest::header::CONTENT_DISPOSITION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("attachment; filename=")));
    assert!(!bytes.is_empty());
    let (status, headers, bytes) = server
        .raw_get(
            &format!("/api/v2/tasks/{task_two}/export"),
            Some(&user.token),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet")
    );
    assert!(!bytes.is_empty());
    server.stop().await;
}

#[tokio::test]
async fn events_paginate_and_bind_cursors_to_filters() {
    let server = TestServer::start(None).await;
    let alice = server.user("events-alice").await;
    let bob = server.user("events-bob").await;
    let mut alice_tasks = Vec::new();
    for index in 0..3 {
        let created = api_task(
            &server,
            &alice.token,
            json!({
                "task_type": "ping",
                "mode": "quick",
                "targets": [format!("event{index}.example.test")],
            }),
        )
        .await;
        alice_tasks.push(created["task"]["task_id"].as_str().unwrap().to_string());
    }
    let bob_created = api_task(
        &server,
        &bob.token,
        json!({
            "task_type": "ping",
            "mode": "quick",
            "targets": ["bob-event.example.test"],
        }),
    )
    .await;
    let bob_task = bob_created["task"]["task_id"].as_str().unwrap().to_string();

    let (status, page_one) = server
        .get("/api/v2/events?limit=2", Some(&alice.token))
        .await;
    assert_eq!(status, StatusCode::OK, "{page_one}");
    assert_eq!(page_one["data"]["events"].as_array().unwrap().len(), 2);
    assert_eq!(page_one["data"]["has_more"], true);
    let cursor = page_one["data"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(cursor.starts_with("cur_"));
    let (status, page_two) = server
        .get(
            &format!("/api/v2/events?limit=2&after={cursor}"),
            Some(&alice.token),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{page_two}");
    assert_eq!(page_two["data"]["events"].as_array().unwrap().len(), 1);
    assert_eq!(page_two["data"]["has_more"], false);
    let mut sequences = Vec::new();
    let mut seen_tasks = HashSet::new();
    for page in [page_one, page_two] {
        let page_cursor = page["data"]["next_cursor"].as_str().unwrap();
        assert!(!page_cursor.is_empty());
        for event in page["data"]["events"].as_array().unwrap() {
            let sequence = event["sequence"].as_i64().unwrap();
            sequences.push(sequence);
            let task_id = event["task_id"].as_str().unwrap();
            assert_ne!(task_id, bob_task);
            seen_tasks.insert(task_id.to_string());
            assert_eq!(event["type"], "task.created");
            assert_eq!(event["payload"]["status"], "queued");
            assert!(event["payload"]["error_code"].is_null());
        }
    }
    assert!(sequences.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(seen_tasks, alice_tasks.iter().cloned().collect());

    let (status, filtered) = server
        .get(
            &format!("/api/v2/events?limit=10&task_id={}", alice_tasks[0]),
            Some(&alice.token),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{filtered}");
    assert_eq!(filtered["data"]["events"].as_array().unwrap().len(), 1);
    let filtered_cursor = filtered["data"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_string();
    let (status, body) = server
        .get(
            &format!(
                "/api/v2/events?limit=10&task_id={}&after={filtered_cursor}",
                alice_tasks[0]
            ),
            Some(&alice.token),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["data"]["events"].as_array().unwrap().is_empty());
    let (status, body) = server
        .get(
            &format!(
                "/api/v2/events?limit=10&task_id={}&after={filtered_cursor}",
                alice_tasks[1]
            ),
            Some(&alice.token),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_error(&body, "cursor_invalid");
    server.stop().await;
}

#[tokio::test]
async fn legacy_tasks_are_read_only_and_owner_scoped() {
    let server = TestServer::start(None).await;
    let alice = server.user("legacy-alice").await;
    let bob = server.user("legacy-bob").await;
    for (task_id, user_id, config) in [
        (
            "legacy-alice-task",
            alice.id.as_str(),
            r#"{"repeat_count":3}"#,
        ),
        ("legacy-bob-task", bob.id.as_str(), r#"{"repeat_count":2}"#),
        ("legacy-invalid-task", alice.id.as_str(), "not-json"),
    ] {
        sqlx::query(
            "INSERT INTO test_task (id, user_id, task_type, status, config, created_at, started_at, finished_at) VALUES (?, ?, 'website', 'completed', ?, '2025-01-01T00:00:00Z', '2025-01-01T00:00:01Z', '2025-01-01T00:00:02Z')",
        )
        .bind(task_id)
        .bind(user_id)
        .bind(config)
        .execute(&server.pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO website_result (id, task_id, url, test_count, created_at) VALUES ('legacy-row', 'legacy-alice-task', 'https://legacy.example.test', 3, '2025-01-01T00:00:02Z')",
    )
    .execute(&server.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO task_log (id, task_id, level, message, created_at) VALUES ('legacy-log', 'legacy-alice-task', 'info', 'old run finished', '2025-01-01T00:00:02Z')",
    )
    .execute(&server.pool)
    .await
    .unwrap();
    crate::measurement::repository::import_legacy(&server.pool)
        .await
        .unwrap();
    let (status, body) = server
        .get("/api/v2/legacy/tasks/legacy-alice-task", Some(&alice.token))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let legacy = &body["data"];
    assert_eq!(legacy["legacy_task_id"], "legacy-alice-task");
    assert_eq!(legacy["task_type"], "website");
    assert_eq!(legacy["status"], "completed");
    assert_eq!(legacy["config"]["repeat_count"], 3);
    assert_eq!(legacy["result"]["kind"], "website_result");
    assert_eq!(
        legacy["result"]["rows"][0]["url"],
        "https://legacy.example.test"
    );
    assert_eq!(legacy["logs"][0]["message"], "old run finished");
    assert_eq!(legacy["read_only"], true);
    assert_eq!(legacy["semantics"]["aggregation"], "legacy_preaggregated");
    assert_eq!(legacy["semantics"]["repeat_count"], 3);
    assert_eq!(legacy["semantics"]["retry_visible"], false);

    let (status, body) = server
        .get("/api/v2/legacy/tasks/legacy-bob-task", Some(&alice.token))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_error(&body, "not_found");
    let (status, body) = server
        .get(
            "/api/v2/legacy/tasks/legacy-invalid-task",
            Some(&alice.token),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["config"], json!({"raw": "not-json"}));
    assert!(body["data"]["semantics"]["repeat_count"].is_null());

    sqlx::query(
        "UPDATE test_task SET config = '{\"repeat_count\":9}' WHERE id = 'legacy-alice-task'",
    )
    .execute(&server.pool)
    .await
    .unwrap();
    let (status, body) = server
        .get("/api/v2/legacy/tasks/legacy-alice-task", Some(&alice.token))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["config"]["repeat_count"], 3);
    assert_eq!(body["data"]["semantics"]["repeat_count"], 3);

    sqlx::query("DELETE FROM test_task WHERE id = 'legacy-invalid-task'")
        .execute(&server.pool)
        .await
        .unwrap();
    let (status, body) = server
        .get(
            "/api/v2/legacy/tasks/legacy-invalid-task",
            Some(&alice.token),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_error(&body, "not_found");
    server.stop().await;
}

#[tokio::test]
async fn retry_default_selects_collection_failure() {
    let (sender, mut receiver) = mpsc::unbounded_channel();
    let executor = Arc::new(ChannelExecutor { sender });
    let server = TestServer::start(Some(executor)).await;
    let user = server.user("retry-business").await;
    let created = api_task(
        &server,
        &user.token,
        json!({
            "task_type": "website",
            "mode": "quick",
            "targets": ["http://retry.example.test/"],
            "max_attempts": 2,
        }),
    )
    .await;
    let task_id = created["task"]["task_id"].as_str().unwrap().to_string();
    let item_id = created["items"][0]["item_id"].as_str().unwrap().to_string();
    let _ = drain_calls(&mut receiver);
    let detail = read_task_detail(&server.pool, &task_id).await.unwrap();
    let finished = at("2026-05-01T10:05:00.000Z");
    let started = finished - ChronoDuration::minutes(5);
    let initial = terminal_attempt(
        &detail.task,
        1,
        None,
        &stamp(started),
        &stamp(finished),
        AttemptStatus::Completed,
        &[("website.fcp_ms", SampleStatus::CollectionFailed, None)],
    );
    set_task_status(&server.pool, &task_id, TaskStatus::Running, &stamp(started))
        .await
        .unwrap();
    save_attempt(&server.pool, &task_id, &item_id, &initial)
        .await
        .unwrap();
    set_task_status(
        &server.pool,
        &task_id,
        TaskStatus::Completed,
        &stamp(finished),
    )
    .await
    .unwrap();
    let (status, body) = server
        .post(
            &format!("/api/v2/tasks/{task_id}/retry"),
            Some(&user.token),
            Some(json!({"item_ids": []})),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(
        drain_calls(&mut receiver),
        vec![ExecutorCall::Retry {
            task_id: task_id.clone(),
            item_ids: vec![item_id],
        }]
    );
    server.stop().await;
}

#[tokio::test]
async fn overview_excludes_invalid_attempts_from_quality_and_playback() {
    let server = TestServer::start(None).await;
    let user = server.user("overview-invalid").await;
    let finished = at("2026-06-01T10:05:00.000Z");
    let started = finished - ChronoDuration::minutes(5);
    let detail = create_seeded_task(
        &server.pool,
        &user.id,
        TaskType::Video,
        Mode::Quick,
        &["https://invalid.example.test/watch/1"],
        1,
        1,
        &stamp(started - ChronoDuration::minutes(1)),
    )
    .await;
    let mut attempt = terminal_attempt(
        &detail.task,
        1,
        None,
        &stamp(started),
        &stamp(finished),
        AttemptStatus::Completed,
        &[("video.startup_ms", SampleStatus::Observed, Some(512.0))],
    );
    attempt.validity = Validity::Invalid;
    attempt.invalid_reasons = vec![InvalidReason::DocumentHidden];
    set_task_status(
        &server.pool,
        &detail.task.task_id,
        TaskStatus::Running,
        &stamp(started),
    )
    .await
    .unwrap();
    save_attempt(
        &server.pool,
        &detail.task.task_id,
        &detail.items[0].item_id,
        &attempt,
    )
    .await
    .unwrap();
    set_task_status(
        &server.pool,
        &detail.task.task_id,
        TaskStatus::Completed,
        &stamp(finished),
    )
    .await
    .unwrap();
    let body = overview_body(
        "2026-06-01T10:00:00.000Z",
        "2026-06-01T11:00:00.000Z",
        "UTC",
        Granularity::Total,
        vec![],
        vec![("video.startup_ms", "mean")],
    );
    let (status, response) = server
        .post("/api/v2/overview", Some(&user.token), Some(body))
        .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    let series = &response["data"]["series"][0];
    assert_eq!(series["execution"]["completed"], 1);
    assert_eq!(series["completeness"]["numerator"], 0);
    assert_eq!(series["completeness"]["denominator"], 1);
    assert_eq!(series["playback"]["played"], 0);
    assert_eq!(series["playback"]["denominator"], 0);
    assert!(series["playback"]["rate"].is_null());
    let aggregate = &series["aggregates"][0];
    assert!(aggregate["value"].is_null());
    assert_eq!(aggregate["denominator"], 0);
    assert_eq!(aggregate["counts"]["observed"], 0);
    server.stop().await;
}

#[tokio::test]
async fn delete_finished_task_removes_history_and_keeps_active_tasks() {
    let (sender, mut receiver) = mpsc::unbounded_channel();
    let executor = Arc::new(ChannelExecutor { sender });
    let server = TestServer::start(Some(executor)).await;
    let alice = server.user("delete-owner").await;
    let bob = server.user("delete-other").await;
    let created = api_task(
        &server,
        &alice.token,
        json!({
            "task_type": "video",
            "mode": "quick",
            "targets": ["https://video.example.test/watch/delete"],
            "max_attempts": 2,
        }),
    )
    .await;
    let task_id = created["task"]["task_id"].as_str().unwrap().to_string();
    drain_calls(&mut receiver);
    let detail = read_task_detail(&server.pool, &task_id).await.unwrap();
    let item_id = detail.items[0].item_id.clone();
    let first = at("2026-07-01T10:00:00.000Z");
    let second = at("2026-07-01T10:00:03.000Z");
    let initial = terminal_attempt(
        &detail.task,
        1,
        None,
        &stamp(first),
        &stamp(second),
        AttemptStatus::Failed,
        &[],
    );
    finish_single_attempt_task(
        &server.pool,
        &detail,
        0,
        &initial,
        TaskStatus::Completed,
        &stamp(second),
    )
    .await;
    let (status, body) = server
        .post(
            &format!("/api/v2/tasks/{task_id}/retry"),
            Some(&alice.token),
            Some(json!({ "item_ids": [item_id] })),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    drain_calls(&mut receiver);
    let detail = read_task_detail(&server.pool, &task_id).await.unwrap();
    let retry_id = detail.items[0]
        .latest_attempt_id
        .clone()
        .expect("running retry");
    let retry_started: String =
        sqlx::query_scalar("SELECT started_at FROM v2_attempt WHERE id = ?")
            .bind(&retry_id)
            .fetch_one(&server.pool)
            .await
            .unwrap();
    let retried_at = DateTime::parse_from_rfc3339(&retry_started)
        .expect("retry start timestamp")
        .with_timezone(&Utc)
        + ChronoDuration::seconds(3);
    let retry = Attempt {
        attempt_id: retry_id.clone(),
        ..terminal_attempt(
            &detail.task,
            2,
            Some(initial.attempt_id.clone()),
            &retry_started,
            &stamp(retried_at),
            AttemptStatus::Completed,
            &[],
        )
    };
    crate::measurement::repository::save_attempt(&server.pool, &task_id, &item_id, &retry)
        .await
        .unwrap();
    set_task_status(
        &server.pool,
        &task_id,
        TaskStatus::Completed,
        &stamp(retried_at),
    )
    .await
    .unwrap();
    let samples_before: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM v2_sample s JOIN v2_attempt a ON a.id = s.attempt_id JOIN v2_item i ON i.id = a.item_id WHERE i.task_id = ?",
    )
    .bind(&task_id)
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert!(samples_before > 0);
    let (status, export_headers, legacy) = server
        .raw_get(
            &format!("/api/v2/tasks/{task_id}/export?format=xlsx-legacy"),
            Some(&alice.token),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(export_headers
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains("spreadsheetml")));
    assert!(legacy.starts_with(b"PK"));

    let (status, body) = server
        .request(
            reqwest::Method::DELETE,
            &format!("/api/v2/tasks/{task_id}"),
            Some(&bob.token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_error(&body, "not_found");
    assert_eq!(
        read_task_detail(&server.pool, &task_id)
            .await
            .unwrap()
            .task
            .task_id,
        task_id
    );

    let active = api_task(
        &server,
        &alice.token,
        json!({
            "task_type": "website",
            "mode": "quick",
            "targets": ["http://example.test/active"],
        }),
    )
    .await;
    let active_id = active["task"]["task_id"].as_str().unwrap().to_string();
    drain_calls(&mut receiver);
    let (status, body) = server
        .request(
            reqwest::Method::DELETE,
            &format!("/api/v2/tasks/{active_id}"),
            Some(&alice.token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_error(&body, "conflict");

    let (status, body) = server
        .request(
            reqwest::Method::DELETE,
            &format!("/api/v2/tasks/{task_id}"),
            Some(&alice.token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["deleted"], true);
    assert_eq!(body["data"]["task_id"], task_id);
    let (status, body) = server
        .get(&format!("/api/v2/tasks/{task_id}"), Some(&alice.token))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, page) = server
        .get("/api/v2/tasks?page=1&page_size=20", Some(&alice.token))
        .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["data"]["total"], 1);
    assert_eq!(page["data"]["items"][0]["task_id"], active_id);
    for table in ["v2_attempt", "v2_sample", "v2_artifact"] {
        let count: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one(&server.pool)
            .await
            .unwrap();
        assert_eq!(count, 0, "{table}");
    }
    let deleted_items: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM v2_item WHERE task_id = ?")
        .bind(&task_id)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(deleted_items, 0);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM v2_event WHERE task_id = ?")
            .bind(&task_id)
            .fetch_one(&server.pool)
            .await
            .unwrap(),
        0
    );
    server.stop().await;
}

#[tokio::test]
async fn bulk_delete_removes_finished_tasks_and_reports_failures() {
    let (sender, mut receiver) = mpsc::unbounded_channel();
    let executor = Arc::new(ChannelExecutor { sender });
    let server = TestServer::start(Some(executor)).await;
    let alice = server.user("bulk-delete-alice").await;
    let bob = server.user("bulk-delete-bob").await;
    let first = api_task(
        &server,
        &alice.token,
        json!({
            "task_type": "website",
            "mode": "quick",
            "targets": ["http://example.test/bulk-1"],
            "max_attempts": 1,
        }),
    )
    .await;
    let second = api_task(
        &server,
        &alice.token,
        json!({
            "task_type": "website",
            "mode": "quick",
            "targets": ["http://example.test/bulk-2"],
            "max_attempts": 1,
        }),
    )
    .await;
    let active = api_task(
        &server,
        &alice.token,
        json!({
            "task_type": "website",
            "mode": "quick",
            "targets": ["http://example.test/bulk-active"],
            "max_attempts": 1,
        }),
    )
    .await;
    drain_calls(&mut receiver);
    let first_id = first["task"]["task_id"].as_str().unwrap().to_string();
    let second_id = second["task"]["task_id"].as_str().unwrap().to_string();
    let active_id = active["task"]["task_id"].as_str().unwrap().to_string();
    let finished = stamp(at("2026-07-01T10:05:00.000Z"));
    for task_id in [&first_id, &second_id] {
        set_task_status(&server.pool, task_id, TaskStatus::Failed, &finished)
            .await
            .unwrap();
    }

    let (status, body) = server
        .post(
            "/api/v2/tasks/bulk-delete",
            Some(&bob.token),
            Some(json!({"task_ids": [&first_id]})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["data"]["deleted_task_ids"].as_array().unwrap().len(),
        0
    );
    assert_eq!(body["data"]["failed"][0]["code"], "not_found");
    let (status, _) = server
        .get(&format!("/api/v2/tasks/{first_id}"), Some(&alice.token))
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = server
        .post(
            "/api/v2/tasks/bulk-delete",
            Some(&alice.token),
            Some(json!({
                "task_ids": [&first_id, &second_id, &active_id, &first_id, "tsk_missing"]
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let deleted: Vec<&str> = body["data"]["deleted_task_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect();
    assert_eq!(deleted, vec![first_id.as_str(), second_id.as_str()]);
    let failed = body["data"]["failed"].as_array().unwrap();
    assert_eq!(failed.len(), 2);
    assert_eq!(failed[0]["task_id"].as_str(), Some(active_id.as_str()));
    assert_eq!(failed[0]["code"], "conflict");
    assert_eq!(failed[1]["task_id"], "tsk_missing");
    assert_eq!(failed[1]["code"], "not_found");

    let (status, page) = server
        .get("/api/v2/tasks?page=1&page_size=20", Some(&alice.token))
        .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["data"]["total"], 1);
    assert_eq!(
        page["data"]["items"][0]["task_id"].as_str(),
        Some(active_id.as_str())
    );
    let items: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM v2_item WHERE task_id IN (?, ?)")
        .bind(&first_id)
        .bind(&second_id)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(items, 0);
    let events: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM v2_event WHERE task_id IN (?, ?)")
        .bind(&first_id)
        .bind(&second_id)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(events, 0);

    let (status, body) = server
        .post(
            "/api/v2/tasks/bulk-delete",
            Some(&alice.token),
            Some(json!({"task_ids": []})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_error(&body, "invalid_request");
    server.stop().await;
}
