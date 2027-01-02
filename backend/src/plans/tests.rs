use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sqlx::SqlitePool;
use tokio::io::AsyncReadExt;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::capture::video::VideoCaptureConfig;
use crate::config::{
    AppConfig, BrowserConfig, DatabaseConfig, JwtConfig, LoggingConfig, ServerConfig,
    StorageConfig, TaskConfig, VideoBrowserConfig,
};
use crate::executor::config::{
    BrowserLaunchSpec, ExecutorConfig, PingSpec, VideoPoolSpec, WebsitePoolSpec,
};
use crate::executor::Executor;
use crate::measurement::model::{Mode, Schedule, TaskType};
use crate::plans::cron::PlanSchedule;
use crate::plans::{format_utc, scheduler};
use crate::utils::ratelimit::RateLimiter;
use crate::utils::response::AppState;
use crate::v2::executor::TaskExecutor;

const PASSWORD: &str = "PlanTest1234";

enum ExecutorMode {
    None,
    Unstarted,
    Started,
}

struct TestServer {
    base: String,
    client: reqwest::Client,
    pool: SqlitePool,
    path: PathBuf,
    handle: JoinHandle<()>,
    executor: Option<Arc<Executor>>,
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
            path: "/bin/true".to_string(),
            headless: true,
        },
        task: TaskConfig {
            concurrency: 2,
            timeout_seconds: 20,
            allow_private_targets: true,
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
            path: "/bin/true".to_string(),
            headless: true,
            user_data_dir: None,
        },
    }
}

fn executor_config() -> ExecutorConfig {
    let launch = BrowserLaunchSpec {
        executable: PathBuf::from("/bin/true"),
        headless: true,
        extra_args: Vec::new(),
        launch_timeout: Duration::from_secs(2),
        shutdown_timeout: Duration::from_secs(2),
    };
    ExecutorConfig {
        task_concurrency: 2,
        light_concurrency: 2,
        browser_concurrency: 1,
        queued_task_limit: 16,
        item_timeout: Duration::from_secs(20),
        cancel_grace: Duration::from_secs(1),
        shutdown_timeout: Duration::from_secs(2),
        allow_private_targets: true,
        http_connect_timeout: Duration::from_secs(2),
        website: WebsitePoolSpec {
            hosts: 1,
            launch: launch.clone(),
        },
        video: VideoPoolSpec {
            hosts: 1,
            launch,
            user_data_dir: None,
            login_profile_root: None,
            capture: VideoCaptureConfig::new(),
        },
        video_platforms: Vec::new(),
        ping: PingSpec {
            executable: PathBuf::from("/usr/bin/ping"),
            probe_interval: Duration::from_millis(20),
            reply_timeout: Duration::from_millis(200),
        },
    }
}

impl TestServer {
    async fn start(mode: ExecutorMode) -> Self {
        let path = std::env::temp_dir().join(format!(
            "netpulse-plans-{}-{}.sqlite",
            std::process::id(),
            Uuid::new_v4().simple()
        ));
        let path_text = path.to_string_lossy().to_string();
        let pool = crate::database::init_db(&path_text)
            .await
            .expect("temporary database initializes");
        let executor = match mode {
            ExecutorMode::None => None,
            ExecutorMode::Unstarted => Some(Arc::new(
                Executor::new(pool.clone(), executor_config()).expect("executor builds"),
            )),
            ExecutorMode::Started => {
                let executor = Arc::new(
                    Executor::new(pool.clone(), executor_config()).expect("executor builds"),
                );
                executor.start().await.expect("executor starts");
                Some(executor)
            }
        };
        let task_executor: Option<Arc<dyn TaskExecutor>> = executor.as_ref().map(|executor| {
            let executor: Arc<dyn TaskExecutor> = executor.clone();
            executor
        });
        let config = test_config(&path_text);
        let state = AppState {
            db: pool.clone(),
            config,
            rate_limiter: Arc::new(RateLimiter::new(100_000, 60)),
            task_executor,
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
            .timeout(Duration::from_secs(20))
            .build()
            .expect("http client");
        Self {
            base: format!("http://{address}"),
            client,
            pool,
            path,
            handle,
            executor,
        }
    }

    async fn stop(self) {
        self.handle.abort();
        if let Some(executor) = &self.executor {
            let _ = executor.shutdown().await;
        }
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

    async fn patch(
        &self,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        self.request(reqwest::Method::PATCH, path, token, body)
            .await
    }

    async fn delete(&self, path: &str, token: Option<&str>) -> (StatusCode, Value) {
        self.request(reqwest::Method::DELETE, path, token, None)
            .await
    }

    async fn raw_get(&self, path: &str, token: Option<&str>) -> (StatusCode, String) {
        let response = self
            .client
            .get(format!("{}{}", self.base, path))
            .bearer_auth(token.unwrap_or(""))
            .send()
            .await
            .expect("http request");
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        (status, text)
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

struct TestUser {
    id: String,
    token: String,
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

fn stamp(value: DateTime<Utc>) -> String {
    format_utc(value)
}

fn at(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .expect("valid timestamp")
        .with_timezone(&Utc)
}

fn plan_body(name: &str, cron: &str, timezone: &str, items: Value) -> Value {
    json!({
        "name": name,
        "schedule": {"cron": cron, "timezone": timezone},
        "items": items,
    })
}

fn default_metrics(task_type: TaskType, mode: Mode) -> Vec<String> {
    crate::measurement::catalog::mode_policy(task_type, mode)
        .metric_ids
        .clone()
}

async fn run_status(pool: &SqlitePool, run_id: &str) -> String {
    sqlx::query_scalar("SELECT status FROM v2_plan_run WHERE id = ?")
        .bind(run_id)
        .fetch_one(pool)
        .await
        .expect("load run status")
}

async fn run_count(pool: &SqlitePool, plan_id: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM v2_plan_run WHERE plan_id = ?")
        .bind(plan_id)
        .fetch_one(pool)
        .await
        .expect("count runs")
}

async fn task_count(pool: &SqlitePool, run_id: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM v2_task WHERE plan_run_id = ?")
        .bind(run_id)
        .fetch_one(pool)
        .await
        .expect("count tasks")
}

#[test]
fn cron_resolves_iana_timezone_and_dst_policy() {
    let shanghai = PlanSchedule::parse(&Schedule {
        cron: "0 8 * * *".to_string(),
        timezone: "Asia/Shanghai".to_string(),
    })
    .expect("parse shanghai schedule");
    assert_eq!(
        shanghai.next_after(at("2025-12-31T23:59:59Z")),
        Some(at("2026-01-01T00:00:00Z"))
    );
    assert_eq!(
        shanghai.next_after(at("2026-01-01T00:00:00Z")),
        Some(at("2026-01-02T00:00:00Z"))
    );

    let new_york = PlanSchedule::parse(&Schedule {
        cron: "30 1 * * *".to_string(),
        timezone: "America/New_York".to_string(),
    })
    .expect("parse new york schedule");
    assert_eq!(
        new_york.next_after(at("2026-11-01T05:00:00Z")),
        Some(at("2026-11-01T05:30:00Z"))
    );
    assert_eq!(
        new_york.next_after(at("2026-11-01T05:45:00Z")),
        Some(at("2026-11-02T06:30:00Z"))
    );
    assert_eq!(
        new_york.latest_at_or_before(at("2026-11-01T06:45:00Z")),
        Some(at("2026-11-01T05:30:00Z"))
    );
    assert_eq!(
        new_york.latest_at_or_before(at("2026-11-02T00:00:00Z")),
        Some(at("2026-11-01T05:30:00Z"))
    );

    let spring = PlanSchedule::parse(&Schedule {
        cron: "30 2 * * *".to_string(),
        timezone: "America/New_York".to_string(),
    })
    .expect("parse spring schedule");
    assert_eq!(
        spring.next_after(at("2026-03-07T12:00:00Z")),
        Some(at("2026-03-09T06:30:00Z"))
    );
    assert_eq!(
        spring.latest_at_or_before(at("2026-03-08T12:00:00Z")),
        Some(at("2026-03-07T07:30:00Z"))
    );

    assert!(PlanSchedule::parse(&Schedule {
        cron: "not a cron".to_string(),
        timezone: "UTC".to_string(),
    })
    .is_err());
    assert!(PlanSchedule::parse(&Schedule {
        cron: "0 8 * * *".to_string(),
        timezone: "UTC+8".to_string(),
    })
    .is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plan_crud_isolates_users_and_validates_requests() {
    let server = TestServer::start(ExecutorMode::None).await;
    let alice = server.user("plan-alice").await;
    let bob = server.user("plan-bob").await;

    let items = json!([
        {"task_type": "website", "mode": "quick", "target": "https://example.test/one", "repeat_count": 2, "max_attempts": 3},
        {"task_type": "ping", "mode": "quick", "target": "127.0.0.1"}
    ]);
    let (status, body) = server
        .post(
            "/api/v2/plans",
            Some(&alice.token),
            Some(plan_body("每日巡检", "0 8 * * *", "Asia/Shanghai", items)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");
    let plan_id = body["data"]["plan"]["plan_id"]
        .as_str()
        .expect("plan id")
        .to_string();
    assert!(plan_id.starts_with("pln_"));
    assert_eq!(body["data"]["plan"]["name"], "每日巡检");
    assert_eq!(body["data"]["plan"]["enabled"], true);
    assert_eq!(body["data"]["plan"]["schedule"]["cron"], "0 8 * * *");
    assert_eq!(
        body["data"]["plan"]["schedule"]["timezone"],
        "Asia/Shanghai"
    );
    assert_eq!(body["data"]["items"].as_array().unwrap().len(), 2);
    assert!(body["data"]["items"][0]["plan_item_id"]
        .as_str()
        .unwrap()
        .starts_with("pit_"));
    assert_eq!(body["data"]["items"][0]["repeat_count"], 2);
    assert_eq!(body["data"]["items"][0]["max_attempts"], 3);
    assert_eq!(
        body["data"]["items"][0]["metric_ids"],
        json!(default_metrics(TaskType::Website, Mode::Quick))
    );
    assert_eq!(
        body["data"]["items"][1]["metric_ids"],
        json!(default_metrics(TaskType::Ping, Mode::Quick))
    );
    assert_eq!(body["data"]["items"][0]["order_index"], 0);
    assert_eq!(body["data"]["items"][1]["order_index"], 1);

    let (status, body) = server
        .get(&format!("/api/v2/plans/{plan_id}"), Some(&alice.token))
        .await;
    assert_eq!(status, StatusCode::OK, "get failed: {body}");
    assert_eq!(body["data"]["plan"]["plan_id"], plan_id);

    let (status, body) = server
        .get(&format!("/api/v2/plans/{plan_id}"), Some(&bob.token))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_error(&body, "not_found");
    let (status, body) = server.get("/api/v2/plans", Some(&bob.token)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["total"], 0);
    let (status, body) = server
        .patch(
            &format!("/api/v2/plans/{plan_id}"),
            Some(&bob.token),
            Some(json!({"name": "hijack"})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_error(&body, "not_found");
    let (status, _) = server
        .delete(&format!("/api/v2/plans/{plan_id}"), Some(&bob.token))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = server
        .post(
            &format!("/api/v2/plans/{plan_id}/disable"),
            Some(&bob.token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = server
        .post(
            &format!("/api/v2/plans/{plan_id}/runs"),
            Some(&bob.token),
            Some(json!({"trigger": "manual"})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = server.get("/api/v2/plans", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = server
        .patch(
            &format!("/api/v2/plans/{plan_id}"),
            Some(&alice.token),
            Some(json!({
                "name": "改名后的计划",
                "schedule": null,
                "items": [
                    {"task_type": "download", "mode": "quick", "target": "http://example.test/file.bin", "repeat_count": 1, "max_attempts": 1}
                ]
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "update failed: {body}");
    assert_eq!(body["data"]["plan"]["name"], "改名后的计划");
    assert!(body["data"]["plan"]["schedule"].is_null());
    assert_eq!(body["data"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(body["data"]["items"][0]["task_type"], "download");
    assert_eq!(
        body["data"]["items"][0]["metric_ids"],
        json!(default_metrics(TaskType::Download, Mode::Quick))
    );
    assert_eq!(body["data"]["items"][0]["repeat_count"], 1);
    assert_eq!(body["data"]["items"][0]["max_attempts"], 1);
    assert_eq!(body["data"]["plan"]["plan_id"], plan_id);

    for invalid in [
        json!({"name": "空项", "items": []}),
        json!({"name": "   ", "items": [{"task_type": "ping", "mode": "quick", "target": "127.0.0.1"}]}),
        json!({"name": "坏指标", "items": [{"task_type": "ping", "mode": "quick", "target": "127.0.0.1", "metric_ids": ["video.startup_ms"]}]}),
        json!({"name": "坏目标", "items": [{"task_type": "website", "mode": "quick", "target": "ftp://example.test/"}]}),
        json!({"name": "坏调度", "schedule": {"cron": "0 8 * * *", "timezone": "UTC+8"}, "items": [{"task_type": "ping", "mode": "quick", "target": "127.0.0.1"}]}),
        json!({"name": "未知字段", "unknown": true, "items": [{"task_type": "ping", "mode": "quick", "target": "127.0.0.1"}]}),
    ] {
        let (status, body) = server
            .post("/api/v2/plans", Some(&alice.token), Some(invalid))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "unexpected: {body}");
        assert_error(&body, "invalid_request");
    }
    let (status, body) = server
        .patch(
            &format!("/api/v2/plans/{plan_id}"),
            Some(&alice.token),
            Some(json!({"schedule": {"cron": "bad cron", "timezone": "UTC"}})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_error(&body, "invalid_request");

    let (status, body) = server
        .post(
            &format!("/api/v2/plans/{plan_id}/disable"),
            Some(&alice.token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["plan"]["enabled"], false);
    let disabled_at = body["data"]["plan"]["updated_at"].clone();
    let (status, body) = server
        .post(
            &format!("/api/v2/plans/{plan_id}/disable"),
            Some(&alice.token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["plan"]["updated_at"], disabled_at);
    let (status, body) = server
        .post(
            &format!("/api/v2/plans/{plan_id}/enable"),
            Some(&alice.token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["plan"]["enabled"], true);

    let (status, body) = server
        .post(
            &format!("/api/v2/plans/{plan_id}/runs"),
            Some(&alice.token),
            Some(json!({"trigger": "manual"})),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "unexpected: {body}"
    );
    assert_error(&body, "internal");
    let runs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM v2_plan_run WHERE plan_id = ?")
        .bind(&plan_id)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    let tasks: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM v2_task WHERE plan_id = ?")
        .bind(&plan_id)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!((runs, tasks), (0, 0));

    let (status, body) = server
        .delete(&format!("/api/v2/plans/{plan_id}"), Some(&alice.token))
        .await;
    assert_eq!(status, StatusCode::OK, "delete failed: {body}");
    assert_eq!(body["data"]["plan"]["plan_id"], plan_id);
    let (status, _) = server
        .get(&format!("/api/v2/plans/{plan_id}"), Some(&alice.token))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = server.get("/api/v2/plans", Some(&alice.token)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["total"], 0);
    assert_eq!(server.pool.is_closed(), false);
    assert!(!alice.id.is_empty());
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_run_freezes_snapshot_and_records_dispatch_failure() {
    let server = TestServer::start(ExecutorMode::Unstarted).await;
    let alice = server.user("plan-run-alice").await;
    let items = json!([
        {"task_type": "video", "mode": "quick", "target": "https://video.example.test/watch/42", "repeat_count": 2, "max_attempts": 2},
        {"task_type": "ping", "mode": "quick", "target": "127.0.0.1"}
    ]);
    let (status, body) = server
        .post(
            "/api/v2/plans",
            Some(&alice.token),
            Some(plan_body("视频巡检", "0 8 * * *", "UTC", items)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");
    let plan_id = body["data"]["plan"]["plan_id"]
        .as_str()
        .unwrap()
        .to_string();

    let (status, body) = server
        .post(
            &format!("/api/v2/plans/{plan_id}/runs"),
            Some(&alice.token),
            Some(json!({"trigger": "manual"})),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "run failed: {body}");
    let run = &body["data"]["run"];
    let run_id = run["plan_run_id"].as_str().expect("run id").to_string();
    assert!(run_id.starts_with("run_"));
    assert_eq!(run["plan_id"], plan_id);
    assert_eq!(run["trigger"], "manual");
    assert_eq!(run["status"], "failed");
    assert!(run["scheduled_at"].is_null());
    assert!(run["started_at"].is_string());
    assert!(run["finished_at"].is_string());
    let task_ids: Vec<String> = run["task_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_string())
        .collect();
    assert_eq!(task_ids.len(), 2);

    let rows = sqlx::query(
        "SELECT id, user_id, plan_id, plan_run_id, task_type, mode, target_count, repeat_count, max_attempts, status FROM v2_task WHERE plan_run_id = ? ORDER BY rowid",
    )
    .bind(&run_id)
    .fetch_all(&server.pool)
    .await
    .unwrap();
    use sqlx::Row;
    assert_eq!(rows.len(), 2);
    let video = &rows[0];
    assert_eq!(video.try_get::<String, _>("user_id").unwrap(), alice.id);
    assert_eq!(video.try_get::<String, _>("plan_id").unwrap(), plan_id);
    assert_eq!(video.try_get::<String, _>("task_type").unwrap(), "video");
    assert_eq!(video.try_get::<i64, _>("repeat_count").unwrap(), 2);
    assert_eq!(video.try_get::<i64, _>("max_attempts").unwrap(), 2);
    assert_eq!(video.try_get::<String, _>("status").unwrap(), "failed");
    let ping = &rows[1];
    assert_eq!(ping.try_get::<String, _>("task_type").unwrap(), "ping");
    assert_eq!(ping.try_get::<i64, _>("repeat_count").unwrap(), 1);
    assert_eq!(ping.try_get::<i64, _>("max_attempts").unwrap(), 1);
    assert_eq!(ping.try_get::<String, _>("status").unwrap(), "failed");

    let video_items: Vec<(String, i64, Option<String>)> = sqlx::query_as(
        "SELECT target, repeat_index, platform_key FROM v2_item WHERE task_id = ? ORDER BY repeat_index",
    )
    .bind(&task_ids[0])
    .fetch_all(&server.pool)
    .await
    .unwrap();
    assert_eq!(video_items.len(), 2);
    assert_eq!(video_items[0].0, "https://video.example.test/watch/42");
    assert_eq!(video_items[0].1, 1);
    assert_eq!(video_items[1].1, 2);
    assert_eq!(video_items[0].2.as_deref(), Some("unknown"));
    let attempts: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM v2_attempt a JOIN v2_item i ON i.id = a.item_id WHERE i.task_id = ?",
    )
    .bind(&task_ids[0])
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert_eq!(attempts, 0, "dispatch failure must not fabricate attempts");

    let events: Vec<(String, String)> = sqlx::query_as(
        "SELECT event_type, payload_json FROM v2_event WHERE plan_run_id = ? ORDER BY sequence",
    )
    .bind(&run_id)
    .fetch_all(&server.pool)
    .await
    .unwrap();
    let types: Vec<&str> = events.iter().map(|entry| entry.0.as_str()).collect();
    assert!(types.contains(&"plan.run.started"));
    assert!(types.contains(&"plan.run.finished"));
    let finished = events
        .iter()
        .find(|entry| entry.0 == "plan.run.finished")
        .expect("finished event");
    let payload: Value = serde_json::from_str(&finished.1).unwrap();
    assert_eq!(payload["status"], "failed");
    assert_eq!(payload["error_code"], "dispatch_failed");
    let task_created: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM v2_event WHERE plan_run_id = ? AND event_type = 'task.created' AND plan_id = ? AND task_id IS NOT NULL",
    )
    .bind(&run_id)
    .bind(&plan_id)
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert_eq!(task_created, 2);

    let (status, results) = server
        .get(
            &format!("/api/v2/runs/{run_id}/results"),
            Some(&alice.token),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "results failed: {results}");
    assert_eq!(results["data"]["scope"], "run");
    assert_eq!(results["data"]["scope_id"], run_id);
    assert_eq!(results["data"]["tasks"].as_array().unwrap().len(), 2);
    let result_tasks = results["data"]["tasks"].as_array().unwrap();
    let video_result = result_tasks
        .iter()
        .find(|entry| entry["task"]["task_type"] == "video")
        .expect("video task result");
    let first_task = &video_result["task"];
    assert_eq!(first_task["plan_id"], plan_id);
    assert_eq!(first_task["plan_run_id"], run_id);
    assert_eq!(first_task["task_type"], "video");
    assert_eq!(first_task["repeat_count"], 2);
    assert_eq!(first_task["max_attempts"], 2);
    assert_eq!(first_task["status"], "failed");
    assert_eq!(results["data"]["summary"]["completeness"]["denominator"], 3);

    let (status, export_text) = server
        .raw_get(
            &format!("/api/v2/runs/{run_id}/export?format=json"),
            Some(&alice.token),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(!export_text.trim().is_empty());
    let exported: Value = serde_json::from_str(&export_text).expect("json export body");
    assert_eq!(exported["scope"], "run");
    assert_eq!(exported["scope_id"], run_id);
    assert_eq!(exported["tasks"].as_array().unwrap().len(), 2);

    let (status, body) = server
        .post(
            &format!("/api/v2/runs/{run_id}/cancel"),
            Some(&alice.token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_error(&body, "conflict");

    let (status, body) = server
        .patch(
            &format!("/api/v2/plans/{plan_id}"),
            Some(&alice.token),
            Some(json!({
                "items": [
                    {"task_type": "ping", "mode": "full", "target": "192.0.2.99"}
                ]
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "update failed: {body}");
    let (status, results) = server
        .get(
            &format!("/api/v2/runs/{run_id}/results"),
            Some(&alice.token),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let snapshot_entries = results["data"]["tasks"].as_array().unwrap();
    let snapshot_entry = snapshot_entries
        .iter()
        .find(|entry| entry["task"]["task_type"] == "video")
        .expect("video snapshot result");
    let snapshot_task = &snapshot_entry["task"];
    assert_eq!(snapshot_task["task_type"], "video");
    assert_eq!(snapshot_task["mode"], "quick");
    assert_eq!(snapshot_task["repeat_count"], 2);
    assert_eq!(snapshot_task["max_attempts"], 2);
    assert_eq!(
        snapshot_entry["items"][0]["target"],
        "https://video.example.test/watch/42"
    );
    let mut snapshot_ids: Vec<String> = snapshot_entries
        .iter()
        .map(|entry| entry["task"]["task_id"].as_str().unwrap().to_string())
        .collect();
    snapshot_ids.sort();
    let mut expected_ids = task_ids.clone();
    expected_ids.sort();
    assert_eq!(snapshot_ids, expected_ids);

    let (status, body) = server
        .post(
            &format!("/api/v2/plans/{plan_id}/runs"),
            Some(&alice.token),
            Some(json!({"trigger": "manual"})),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "second run failed: {body}");
    let second_run_id = body["data"]["run"]["plan_run_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(second_run_id, run_id);
    let second_task_ids = &body["data"]["run"]["task_ids"];
    assert_eq!(second_task_ids.as_array().unwrap().len(), 1);
    let second_task_id = second_task_ids[0].as_str().unwrap();
    let second_target: String = sqlx::query_scalar("SELECT target FROM v2_item WHERE task_id = ?")
        .bind(second_task_id)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(second_target, "192.0.2.99");
    let second_mode: String = sqlx::query_scalar("SELECT mode FROM v2_task WHERE id = ?")
        .bind(second_task_id)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(second_mode, "full");

    let (status, body) = server
        .get(
            &format!("/api/v2/plans/{plan_id}/runs?page=1&page_size=20"),
            Some(&alice.token),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "run page failed: {body}");
    assert_eq!(body["data"]["total"], 2);
    let listed: Vec<String> = body["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["plan_run_id"].as_str().unwrap().to_string())
        .collect();
    assert!(listed.contains(&run_id));
    assert!(listed.contains(&second_run_id));

    let (status, body) = server
        .post(
            &format!("/api/v2/plans/{plan_id}/runs"),
            Some(&alice.token),
            Some(json!({"trigger": "scheduled"})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_error(&body, "invalid_request");
    let (status, body) = server
        .post(
            &format!("/api/v2/plans/{plan_id}/runs"),
            Some(&alice.token),
            Some(json!({"trigger": "manual", "extra": 1})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_error(&body, "invalid_request");

    let (status, body) = server
        .delete(&format!("/api/v2/plans/{plan_id}"), Some(&alice.token))
        .await;
    assert_eq!(status, StatusCode::OK, "delete failed: {body}");
    assert_eq!(body["data"]["plan"]["plan_id"], plan_id);
    let (status, _) = server
        .get(&format!("/api/v2/plans/{plan_id}"), Some(&alice.token))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    for table in ["v2_plan_run", "v2_task", "v2_plan_item"] {
        let count: i64 =
            sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table} WHERE plan_id = ?"))
                .bind(&plan_id)
                .fetch_one(&server.pool)
                .await
                .unwrap();
        assert_eq!(count, 0, "{table}");
    }
    let items: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM v2_item")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(items, 0);
    let events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM v2_event WHERE plan_id = ? OR plan_run_id IN (?, ?)",
    )
    .bind(&plan_id)
    .bind(&run_id)
    .bind(&second_run_id)
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert_eq!(events, 0);
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scheduled_runs_catch_up_latest_slot_once_and_dedupe() {
    let server = TestServer::start(ExecutorMode::Unstarted).await;
    let alice = server.user("plan-sched-alice").await;
    let items = json!([{"task_type": "ping", "mode": "quick", "target": "127.0.0.1"}]);
    let (status, body) = server
        .post(
            "/api/v2/plans",
            Some(&alice.token),
            Some(plan_body("定时巡检", "*/5 * * * *", "UTC", items)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");
    let plan_id = body["data"]["plan"]["plan_id"]
        .as_str()
        .unwrap()
        .to_string();
    let anchor = at(body["data"]["plan"]["updated_at"].as_str().unwrap());
    let schedule = PlanSchedule::parse(&Schedule {
        cron: "*/5 * * * *".to_string(),
        timezone: "UTC".to_string(),
    })
    .unwrap();
    let first_slot = schedule.next_after(anchor).expect("next slot");
    let executor = server.executor.clone().expect("executor exists");
    let executor: Arc<dyn TaskExecutor> = executor;

    let outcome = scheduler::tick(&server.pool, Some(&executor), first_slot)
        .await
        .expect("tick succeeds");
    assert_eq!(outcome.started, 1);
    assert_eq!(outcome.busy_skipped, 0);
    assert_eq!(
        outcome.next_wake,
        Some(first_slot + chrono::Duration::minutes(5))
    );
    assert_eq!(run_count(&server.pool, &plan_id).await, 1);
    let (trigger, status, scheduled_at): (String, String, Option<String>) = sqlx::query_as(
        "SELECT trigger_kind, status, scheduled_at FROM v2_plan_run WHERE plan_id = ?",
    )
    .bind(&plan_id)
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert_eq!(trigger, "scheduled");
    assert_eq!(status, "failed");
    assert_eq!(scheduled_at.as_deref(), Some(stamp(first_slot).as_str()));
    let run_id: String = sqlx::query_scalar("SELECT id FROM v2_plan_run WHERE plan_id = ?")
        .bind(&plan_id)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(task_count(&server.pool, &run_id).await, 1);

    let outcome = scheduler::tick(&server.pool, Some(&executor), first_slot)
        .await
        .expect("tick succeeds");
    assert_eq!(outcome.started, 0);
    assert_eq!(run_count(&server.pool, &plan_id).await, 1);
    let outcome = scheduler::tick(
        &server.pool,
        Some(&executor),
        first_slot + chrono::Duration::seconds(1),
    )
    .await
    .expect("tick succeeds");
    assert_eq!(outcome.started, 0);
    assert_eq!(run_count(&server.pool, &plan_id).await, 1);

    let late = first_slot + chrono::Duration::minutes(12);
    let outcome = scheduler::tick(&server.pool, Some(&executor), late)
        .await
        .expect("tick succeeds");
    assert_eq!(outcome.started, 1, "coalesced catch-up runs once");
    assert_eq!(run_count(&server.pool, &plan_id).await, 2);
    let latest_slot = first_slot + chrono::Duration::minutes(10);
    let latest_scheduled: Option<String> = sqlx::query_scalar(
        "SELECT scheduled_at FROM v2_plan_run WHERE plan_id = ? ORDER BY created_at DESC, rowid DESC LIMIT 1",
    )
    .bind(&plan_id)
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert_eq!(
        latest_scheduled.as_deref(),
        Some(stamp(latest_slot).as_str())
    );
    assert_eq!(
        outcome.next_wake,
        Some(first_slot + chrono::Duration::minutes(15))
    );

    sqlx::query("UPDATE v2_plan SET enabled = 0 WHERE id = ?")
        .bind(&plan_id)
        .execute(&server.pool)
        .await
        .unwrap();
    let outcome = scheduler::tick(
        &server.pool,
        Some(&executor),
        first_slot + chrono::Duration::minutes(30),
    )
    .await
    .expect("tick succeeds");
    assert_eq!(outcome.started, 0);
    assert_eq!(outcome.next_wake, None);
    assert_eq!(run_count(&server.pool, &plan_id).await, 2);
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scheduler_dst_fall_back_fires_once() {
    let server = TestServer::start(ExecutorMode::Unstarted).await;
    let alice = server.user("plan-dst-fall").await;
    let items = json!([{"task_type": "ping", "mode": "quick", "target": "127.0.0.1"}]);
    let (status, body) = server
        .post(
            "/api/v2/plans",
            Some(&alice.token),
            Some(plan_body(
                "回拨日计划",
                "30 1 * * *",
                "America/New_York",
                items,
            )),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");
    let plan_id = body["data"]["plan"]["plan_id"]
        .as_str()
        .unwrap()
        .to_string();
    sqlx::query("UPDATE v2_plan SET created_at = ?, updated_at = ? WHERE id = ?")
        .bind("2026-11-01T04:00:00.000Z")
        .bind("2026-11-01T04:00:00.000Z")
        .bind(&plan_id)
        .execute(&server.pool)
        .await
        .unwrap();
    let executor = server.executor.clone().expect("executor exists");
    let executor: Arc<dyn TaskExecutor> = executor;

    let outcome = scheduler::tick(&server.pool, Some(&executor), at("2026-11-01T05:45:00Z"))
        .await
        .expect("tick succeeds");
    assert_eq!(outcome.started, 1);
    assert_eq!(run_count(&server.pool, &plan_id).await, 1);
    let scheduled_at: Option<String> = sqlx::query_scalar(
        "SELECT scheduled_at FROM v2_plan_run WHERE plan_id = ? ORDER BY rowid DESC LIMIT 1",
    )
    .bind(&plan_id)
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert_eq!(scheduled_at.as_deref(), Some("2026-11-01T05:30:00.000Z"));
    assert_eq!(
        outcome.next_wake,
        Some(at("2026-11-02T06:30:00Z")),
        "next wake must target the next local 01:30, not the repeated hour"
    );

    let outcome = scheduler::tick(&server.pool, Some(&executor), at("2026-11-01T06:45:00Z"))
        .await
        .expect("tick succeeds");
    assert_eq!(
        outcome.started, 0,
        "duplicated local hour must not fire twice"
    );
    assert_eq!(run_count(&server.pool, &plan_id).await, 1);
    assert_eq!(outcome.next_wake, Some(at("2026-11-02T06:30:00Z")));
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scheduler_dst_spring_forward_skips_gap() {
    let server = TestServer::start(ExecutorMode::Unstarted).await;
    let alice = server.user("plan-dst-spring").await;
    let items = json!([{"task_type": "ping", "mode": "quick", "target": "127.0.0.1"}]);
    let (status, body) = server
        .post(
            "/api/v2/plans",
            Some(&alice.token),
            Some(plan_body(
                "跳变日计划",
                "30 2 * * *",
                "America/New_York",
                items,
            )),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");
    let plan_id = body["data"]["plan"]["plan_id"]
        .as_str()
        .unwrap()
        .to_string();
    sqlx::query("UPDATE v2_plan SET created_at = ?, updated_at = ? WHERE id = ?")
        .bind("2026-03-07T12:00:00.000Z")
        .bind("2026-03-07T12:00:00.000Z")
        .bind(&plan_id)
        .execute(&server.pool)
        .await
        .unwrap();
    let executor = server.executor.clone().expect("executor exists");
    let executor: Arc<dyn TaskExecutor> = executor;

    let outcome = scheduler::tick(&server.pool, Some(&executor), at("2026-03-08T12:00:00Z"))
        .await
        .expect("tick succeeds");
    assert_eq!(outcome.started, 0, "nonexistent 02:30 must not run");
    assert_eq!(run_count(&server.pool, &plan_id).await, 0);
    assert_eq!(outcome.next_wake, Some(at("2026-03-09T06:30:00Z")));

    let outcome = scheduler::tick(&server.pool, Some(&executor), at("2026-03-09T06:30:00Z"))
        .await
        .expect("tick succeeds");
    assert_eq!(outcome.started, 1);
    let scheduled_at: Option<String> = sqlx::query_scalar(
        "SELECT scheduled_at FROM v2_plan_run WHERE plan_id = ? ORDER BY rowid DESC LIMIT 1",
    )
    .bind(&plan_id)
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert_eq!(scheduled_at.as_deref(), Some("2026-03-09T06:30:00.000Z"));
    server.stop().await;
}

struct SlowServer {
    url: String,
    handle: JoinHandle<()>,
}

async fn spawn_slow_server() -> SlowServer {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind slow server");
    let address = listener.local_addr().expect("slow server address");
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buffer = [0u8; 1024];
                let _ = stream.read(&mut buffer).await;
                tokio::time::sleep(Duration::from_secs(120)).await;
            });
        }
    });
    SlowServer {
        url: format!("http://{address}/slow.bin"),
        handle,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn busy_slot_is_skipped_and_run_cancellation_records_real_state() {
    let server = TestServer::start(ExecutorMode::Started).await;
    let slow = spawn_slow_server().await;
    let alice = server.user("plan-busy-alice").await;
    let items = json!([{
        "task_type": "download",
        "mode": "quick",
        "target": slow.url,
    }]);
    let (status, body) = server
        .post(
            "/api/v2/plans",
            Some(&alice.token),
            Some(json!({"name": "慢下载计划", "items": items})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");
    let plan_id = body["data"]["plan"]["plan_id"]
        .as_str()
        .unwrap()
        .to_string();

    let (status, body) = server
        .post(
            &format!("/api/v2/plans/{plan_id}/runs"),
            Some(&alice.token),
            Some(json!({"trigger": "manual"})),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "manual run failed: {body}");
    let manual_run_id = body["data"]["run"]["plan_run_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(body["data"]["run"]["status"], "running");
    let manual_task_id = body["data"]["run"]["task_ids"][0]
        .as_str()
        .unwrap()
        .to_string();

    let (status, body) = server
        .post(
            &format!("/api/v2/plans/{plan_id}/runs"),
            Some(&alice.token),
            Some(json!({"trigger": "manual"})),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "active run must block manual run: {body}"
    );
    assert_error(&body, "conflict");

    let (status, body) = server
        .delete(&format!("/api/v2/plans/{plan_id}"), Some(&alice.token))
        .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "active run must block plan deletion: {body}"
    );
    assert_error(&body, "conflict");
    assert_eq!(run_count(&server.pool, &plan_id).await, 1);

    let (status, body) = server
        .patch(
            &format!("/api/v2/plans/{plan_id}"),
            Some(&alice.token),
            Some(json!({"schedule": {"cron": "*/5 * * * *", "timezone": "UTC"}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "schedule update failed: {body}");
    let anchor = at(body["data"]["plan"]["updated_at"].as_str().unwrap());
    let schedule = PlanSchedule::parse(&Schedule {
        cron: "*/5 * * * *".to_string(),
        timezone: "UTC".to_string(),
    })
    .unwrap();
    let slot = schedule.next_after(anchor).expect("next slot");
    let executor = server.executor.clone().expect("executor exists");
    let executor: Arc<dyn TaskExecutor> = executor;

    let outcome = scheduler::tick(&server.pool, Some(&executor), slot)
        .await
        .expect("tick succeeds");
    assert_eq!(outcome.started, 0);
    assert_eq!(outcome.busy_skipped, 1);
    assert_eq!(run_count(&server.pool, &plan_id).await, 2);
    let skip_row: (String, Option<String>, i64) = sqlx::query_as(
        "SELECT status, scheduled_at, (SELECT COUNT(*) FROM v2_task t WHERE t.plan_run_id = v2_plan_run.id) FROM v2_plan_run WHERE plan_id = ? AND scheduled_at = ?",
    )
    .bind(&plan_id)
    .bind(stamp(slot))
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert_eq!(skip_row.0, "cancelled");
    assert_eq!(skip_row.1.as_deref(), Some(stamp(slot).as_str()));
    assert_eq!(skip_row.2, 0, "busy skip must not create tasks");
    let skip_event: Option<String> = sqlx::query_scalar(
        "SELECT payload_json FROM v2_event e JOIN v2_plan_run r ON r.id = e.plan_run_id WHERE r.plan_id = ? AND r.scheduled_at = ? AND e.event_type = 'plan.run.finished'",
    )
    .bind(&plan_id)
    .bind(stamp(slot))
    .fetch_optional(&server.pool)
    .await
    .unwrap();
    let skip_payload: Value = serde_json::from_str(&skip_event.expect("skip event")).unwrap();
    assert_eq!(skip_payload["status"], "cancelled");
    assert_eq!(skip_payload["error_code"], "plan_busy");

    let outcome = scheduler::tick(&server.pool, Some(&executor), slot)
        .await
        .expect("tick succeeds");
    assert_eq!(outcome.busy_skipped, 0);
    assert_eq!(run_count(&server.pool, &plan_id).await, 2);

    let (status, body) = server
        .post(
            &format!("/api/v2/runs/{manual_run_id}/cancel"),
            Some(&alice.token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "cancel failed: {body}");
    assert_eq!(body["data"]["run"]["status"], "cancelled");
    assert!(body["data"]["run"]["finished_at"].is_string());
    let manual_task_status: String = sqlx::query_scalar("SELECT status FROM v2_task WHERE id = ?")
        .bind(&manual_task_id)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(manual_task_status, "cancelled");
    let (status, body) = server
        .post(
            &format!("/api/v2/runs/{manual_run_id}/cancel"),
            Some(&alice.token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(body["data"]["run"]["status"], "cancelled");

    let next_slot = slot + chrono::Duration::minutes(5);
    let outcome = scheduler::tick(&server.pool, Some(&executor), next_slot)
        .await
        .expect("tick succeeds");
    assert_eq!(outcome.started, 1);
    let new_run_id: String =
        sqlx::query_scalar("SELECT id FROM v2_plan_run WHERE plan_id = ? AND scheduled_at = ?")
            .bind(&plan_id)
            .bind(stamp(next_slot))
            .fetch_one(&server.pool)
            .await
            .unwrap();
    let (status, body) = server
        .post(
            &format!("/api/v2/runs/{new_run_id}/cancel"),
            Some(&alice.token),
            None,
        )
        .await;
    assert_eq!(
        status,
        StatusCode::ACCEPTED,
        "cancel scheduled failed: {body}"
    );
    assert_eq!(body["data"]["run"]["status"], "cancelled");

    let runs_path = format!("/api/v2/plans/{plan_id}/runs");
    let first = server.post(
        &runs_path,
        Some(&alice.token),
        Some(json!({"trigger": "manual"})),
    );
    let second = server.post(
        &runs_path,
        Some(&alice.token),
        Some(json!({"trigger": "manual"})),
    );
    let ((first_status, first_body), (second_status, second_body)) = tokio::join!(first, second);
    let mut statuses = [first_status, second_status];
    statuses.sort_by_key(|status| status.as_u16());
    assert_eq!(statuses, [StatusCode::ACCEPTED, StatusCode::CONFLICT]);
    let (accepted_body, conflict_body) = if first_status == StatusCode::ACCEPTED {
        (first_body, second_body)
    } else {
        (second_body, first_body)
    };
    assert_eq!(accepted_body["data"]["run"]["status"], "running");
    assert_error(&conflict_body, "conflict");
    let accepted_run_id = accepted_body["data"]["run"]["plan_run_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (status, _) = server
        .post(
            &format!("/api/v2/runs/{accepted_run_id}/cancel"),
            Some(&alice.token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);

    slow.handle.abort();
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plan_run_completes_with_real_executor_and_events_are_isolated() {
    let server = TestServer::start(ExecutorMode::Started).await;
    let alice = server.user("plan-e2e-alice").await;
    let bob = server.user("plan-e2e-bob").await;
    let items = json!([{"task_type": "ping", "mode": "quick", "target": "127.0.0.1"}]);
    let (status, body) = server
        .post(
            "/api/v2/plans",
            Some(&alice.token),
            Some(plan_body("端到端计划", "0 0 1 1 *", "UTC", items)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");
    let plan_id = body["data"]["plan"]["plan_id"]
        .as_str()
        .unwrap()
        .to_string();
    let executor = server.executor.clone().expect("executor exists");
    let executor: Arc<dyn TaskExecutor> = executor;

    let (status, body) = server
        .post(
            &format!("/api/v2/plans/{plan_id}/runs"),
            Some(&alice.token),
            Some(json!({"trigger": "manual"})),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "manual run failed: {body}");
    let manual_run_id = body["data"]["run"]["plan_run_id"]
        .as_str()
        .unwrap()
        .to_string();
    let manual_task_id = body["data"]["run"]["task_ids"][0]
        .as_str()
        .unwrap()
        .to_string();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut status_text = String::from("running");
    loop {
        scheduler::tick(&server.pool, Some(&executor), Utc::now())
            .await
            .expect("tick succeeds");
        status_text = run_status(&server.pool, &manual_run_id).await;
        if matches!(status_text.as_str(), "completed" | "failed" | "cancelled") {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "manual run did not finish: {status_text}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(status_text, "completed");
    let task_status: String = sqlx::query_scalar("SELECT status FROM v2_task WHERE id = ?")
        .bind(&manual_task_id)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(task_status, "completed");

    let (status, results) = server
        .get(
            &format!("/api/v2/runs/{manual_run_id}/results"),
            Some(&alice.token),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "results failed: {results}");
    assert_eq!(results["data"]["scope"], "run");
    assert_eq!(results["data"]["tasks"][0]["task"]["status"], "completed");
    assert_eq!(
        results["data"]["tasks"][0]["task"]["plan_run_id"],
        manual_run_id
    );
    assert!(!results["data"]["definitions"]
        .as_array()
        .unwrap()
        .is_empty());

    let (status, body) = server
        .get(
            &format!("/api/v2/events?plan_run_id={manual_run_id}&limit=200"),
            Some(&alice.token),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "events failed: {body}");
    let event_types: Vec<String> = body["data"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["type"].as_str().unwrap().to_string())
        .collect();
    assert!(event_types.contains(&"plan.run.started".to_string()));
    assert!(event_types.contains(&"plan.run.finished".to_string()));
    assert!(event_types.contains(&"task.created".to_string()));
    assert!(event_types.contains(&"task.finished".to_string()));
    let (status, bob_events) = server
        .get(
            &format!("/api/v2/events?plan_run_id={manual_run_id}&limit=200"),
            Some(&bob.token),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bob_events["data"]["events"].as_array().unwrap().len(), 0);

    let (status, _) = server
        .get(
            &format!("/api/v2/runs/{manual_run_id}/results"),
            Some(&bob.token),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = server
        .get(
            &format!("/api/v2/runs/{manual_run_id}/export?format=json"),
            Some(&bob.token),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = server
        .get(&format!("/api/v2/plans/{plan_id}/runs"), Some(&bob.token))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = server
        .post(
            &format!("/api/v2/runs/{manual_run_id}/cancel"),
            Some(&bob.token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, body) = server
        .patch(
            &format!("/api/v2/plans/{plan_id}"),
            Some(&alice.token),
            Some(json!({"schedule": {"cron": "*/5 * * * *", "timezone": "UTC"}})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "schedule update failed: {body}");
    let now = Utc::now();
    let slot_seconds = now.timestamp() - now.timestamp().rem_euclid(300);
    let slot = DateTime::from_timestamp(slot_seconds, 0).expect("slot timestamp");
    sqlx::query("UPDATE v2_plan SET created_at = ?, updated_at = ? WHERE id = ?")
        .bind(stamp(slot - chrono::Duration::minutes(10)))
        .bind(stamp(slot - chrono::Duration::minutes(10)))
        .bind(&plan_id)
        .execute(&server.pool)
        .await
        .unwrap();
    let outcome = scheduler::tick(&server.pool, Some(&executor), slot)
        .await
        .expect("tick succeeds");
    assert_eq!(outcome.started, 1, "scheduled run must start at due slot");
    let scheduled_run_id: String = sqlx::query_scalar(
        "SELECT id FROM v2_plan_run WHERE plan_id = ? AND trigger_kind = 'scheduled'",
    )
    .bind(&plan_id)
    .fetch_one(&server.pool)
    .await
    .unwrap();
    let scheduled_at: Option<String> =
        sqlx::query_scalar("SELECT scheduled_at FROM v2_plan_run WHERE id = ?")
            .bind(&scheduled_run_id)
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert_eq!(scheduled_at.as_deref(), Some(stamp(slot).as_str()));

    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut scheduled_status = String::from("running");
    loop {
        scheduler::tick(&server.pool, Some(&executor), Utc::now())
            .await
            .expect("tick succeeds");
        scheduled_status = run_status(&server.pool, &scheduled_run_id).await;
        if matches!(
            scheduled_status.as_str(),
            "completed" | "failed" | "cancelled"
        ) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "scheduled run did not finish: {scheduled_status}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(scheduled_status, "completed");
    let outcome = scheduler::tick(&server.pool, Some(&executor), slot)
        .await
        .expect("tick succeeds");
    assert_eq!(outcome.started, 0, "completed slot must not rerun");
    assert_eq!(run_count(&server.pool, &plan_id).await, 2);
    server.stop().await;
}

async fn legacy_pool() -> (PathBuf, SqlitePool) {
    let path = std::env::temp_dir().join(format!(
        "plans-legacy-{}-{}.sqlite",
        std::process::id(),
        Uuid::new_v4().simple()
    ));
    let pool = crate::database::init_db(&path.to_string_lossy())
        .await
        .expect("legacy database initializes");
    sqlx::raw_sql(r#"
        CREATE TABLE IF NOT EXISTS task_plans (
            id TEXT PRIMARY KEY,
            user_id TEXT NOT NULL,
            name TEXT NOT NULL,
            description TEXT,
            cron_expression TEXT,
            enabled INTEGER DEFAULT 1,
            last_run_at TEXT,
            next_run_at TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            FOREIGN KEY (user_id) REFERENCES users(id)
        );
        CREATE TABLE IF NOT EXISTS task_plan_items (
            id TEXT PRIMARY KEY,
            plan_id TEXT NOT NULL,
            task_type TEXT NOT NULL,
            urls TEXT NOT NULL,
            options TEXT,
            repeat_count INTEGER DEFAULT 1,
            engine TEXT DEFAULT 'headless_chrome',
            order_index INTEGER DEFAULT 0,
            created_at TEXT NOT NULL,
            FOREIGN KEY (plan_id) REFERENCES task_plans(id) ON DELETE CASCADE
        );
    "#).execute(&pool).await.unwrap();
    (path, pool)
}

async fn close_pool(path: PathBuf, pool: SqlitePool) {
    pool.close().await;
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(PathBuf::from(format!("{}-wal", path.display())));
    let _ = std::fs::remove_file(PathBuf::from(format!("{}-shm", path.display())));
}

async fn insert_legacy_user(pool: &SqlitePool, id: &str, username: &str) {
    sqlx::query(
        "INSERT INTO users (id, username, password_hash, role, created_at, updated_at) VALUES (?, ?, 'hash', 'user', '2025-01-01T00:00:00.000Z', '2025-01-01T00:00:00.000Z')",
    )
    .bind(id)
    .bind(username)
    .execute(pool)
    .await
    .expect("insert legacy user");
}

#[allow(clippy::too_many_arguments)]
async fn insert_legacy_plan(
    pool: &SqlitePool,
    id: &str,
    user_id: &str,
    name: &str,
    description: Option<&str>,
    cron: Option<&str>,
    enabled: i64,
    last_run_at: Option<&str>,
    created_at: &str,
    updated_at: &str,
) {
    sqlx::query(
        "INSERT INTO task_plans (id, user_id, name, description, cron_expression, enabled, last_run_at, next_run_at, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, NULL, ?, ?)",
    )
    .bind(id)
    .bind(user_id)
    .bind(name)
    .bind(description)
    .bind(cron)
    .bind(enabled)
    .bind(last_run_at)
    .bind(created_at)
    .bind(updated_at)
    .execute(pool)
    .await
    .expect("insert legacy plan");
}

async fn insert_legacy_item(
    pool: &SqlitePool,
    id: &str,
    plan_id: &str,
    task_type: &str,
    urls: Value,
    options: Option<Value>,
    repeat_count: i64,
    order_index: i64,
) {
    let options = options.map(|value| value.to_string());
    sqlx::query(
        "INSERT INTO task_plan_items (id, plan_id, task_type, urls, options, repeat_count, engine, order_index, created_at) VALUES (?, ?, ?, ?, ?, ?, 'headless_chrome', ?, '2025-12-01T00:00:00.000Z')",
    )
    .bind(id)
    .bind(plan_id)
    .bind(task_type)
    .bind(urls.to_string())
    .bind(options)
    .bind(repeat_count)
    .bind(order_index)
    .execute(pool)
    .await
    .expect("insert legacy item");
}

fn issue_codes(report: &crate::plans::LegacyPlanImportReport) -> Vec<&str> {
    report
        .issues
        .iter()
        .map(|issue| issue.code.as_str())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_plan_import_migrates_multi_url_and_is_idempotent() {
    let (path, pool) = legacy_pool().await;
    insert_legacy_user(&pool, "legacy-user", "legacy-user").await;
    insert_legacy_plan(
        &pool,
        "a1",
        "legacy-user",
        "旧定时网页",
        Some("旧描述"),
        Some("0 8 * * *"),
        1,
        Some("2026-01-01T06:00:00+00:00"),
        "2025-12-01T00:00:00+00:00",
        "2026-01-01T05:00:00+00:00",
    )
    .await;
    insert_legacy_item(
        &pool,
        "i1",
        "a1",
        "website",
        json!(["https://a.example.test/", "https://b.example.test/"]),
        Some(json!({"metrics": ["dns_time", "http_status", "html_size"]})),
        2,
        0,
    )
    .await;
    insert_legacy_plan(
        &pool,
        "b2",
        "legacy-user",
        "坏 cron",
        None,
        Some("not a cron"),
        1,
        None,
        "2025-12-01T00:00:00+00:00",
        "2025-12-01T00:00:00+00:00",
    )
    .await;
    insert_legacy_item(&pool, "i2", "b2", "ping", json!(["127.0.0.1"]), None, 1, 0).await;
    insert_legacy_plan(
        &pool,
        "c3",
        "legacy-user",
        "旧手动计划",
        None,
        None,
        1,
        None,
        "2025-12-01T00:00:00+00:00",
        "2025-12-01T00:00:00+00:00",
    )
    .await;
    insert_legacy_item(
        &pool,
        "i3",
        "c3",
        "ping",
        json!(["127.0.0.1"]),
        Some(json!({"ping_count": 50})),
        1,
        0,
    )
    .await;
    insert_legacy_item(
        &pool,
        "i4",
        "c3",
        "download",
        json!(["http://ok.example.test/file", "not-a-url"]),
        Some(json!({"metrics": ["dns_time"], "timeout_ms": 5})),
        3,
        1,
    )
    .await;
    insert_legacy_item(
        &pool,
        "i5",
        "c3",
        "download",
        json!(["http://skip.example.test/"]),
        None,
        150,
        2,
    )
    .await;
    insert_legacy_plan(
        &pool,
        "d4",
        "legacy-user",
        "无有效项",
        None,
        None,
        1,
        None,
        "2025-12-01T00:00:00+00:00",
        "2025-12-01T00:00:00+00:00",
    )
    .await;
    insert_legacy_item(&pool, "i6", "d4", "unknown", json!(["x"]), None, 1, 0).await;
    insert_legacy_plan(
        &pool,
        "e5",
        "legacy-user",
        "已迁移",
        None,
        None,
        1,
        None,
        "2025-12-01T00:00:00+00:00",
        "2025-12-01T00:00:00+00:00",
    )
    .await;
    sqlx::query(
        "INSERT INTO v2_plan (id, user_id, name, enabled, cron_expression, cron_timezone, created_at, updated_at) VALUES ('pln_e5', 'legacy-user', '已迁移', 1, NULL, NULL, '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z')",
    )
    .execute(&pool)
    .await
    .unwrap();

    let report = crate::plans::import_legacy_plans_at(&pool, at("2026-02-01T00:00:00Z"))
        .await
        .expect("import succeeds");
    assert_eq!(report.imported_plans, 2, "{report:?}");
    assert_eq!(report.imported_items, 4, "{report:?}");
    assert_eq!(report.skipped_plans, 2, "{report:?}");
    assert_eq!(report.already_imported_plans, 1, "{report:?}");
    assert_eq!(report.skipped_source_items, 2, "{report:?}");
    let codes = issue_codes(&report);
    for expected in [
        "plan_invalid_cron",
        "plan_description_dropped",
        "plan_no_valid_items",
        "item_unsupported_metric",
        "item_unsupported_option",
        "item_invalid_target",
        "item_invalid_repeat_count",
        "item_invalid_task_type",
    ] {
        assert!(
            codes.contains(&expected),
            "missing issue {expected}: {codes:?}"
        );
    }

    let plan: (String, i64, Option<String>, Option<String>, String, String) = sqlx::query_as(
        "SELECT user_id, enabled, cron_expression, cron_timezone, created_at, updated_at FROM v2_plan WHERE id = 'pln_a1'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(plan.0, "legacy-user");
    assert_eq!(plan.1, 1);
    assert_eq!(plan.2.as_deref(), Some("0 8 * * *"));
    assert_eq!(plan.3.as_deref(), Some("UTC"));
    assert_eq!(plan.4, "2025-12-01T00:00:00.000Z");
    assert_eq!(plan.5, "2026-01-01T06:00:00.000Z");

    let items: Vec<(String, String, String, String, i64, i64, String, i64)> = sqlx::query_as(
        "SELECT id, task_type, mode, target, repeat_count, max_attempts, metric_ids_json, order_index FROM v2_plan_item WHERE plan_id = 'pln_a1' ORDER BY order_index",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].0, "pit_i1_0");
    assert_eq!(items[0].1, "website");
    assert_eq!(items[0].2, "quick");
    assert_eq!(items[0].3, "https://a.example.test/");
    assert_eq!(items[0].4, 2);
    assert_eq!(items[0].5, 1);
    assert_eq!(
        serde_json::from_str::<Vec<String>>(&items[0].6).unwrap(),
        vec![
            "website.dns_ms".to_string(),
            "website.response_status".to_string()
        ]
    );
    assert_eq!(items[0].7, 0);
    assert_eq!(items[1].0, "pit_i1_1");
    assert_eq!(items[1].3, "https://b.example.test/");
    assert_eq!(items[1].7, 1);

    let c3_plan: (Option<String>, Option<String>) =
        sqlx::query_as("SELECT cron_expression, cron_timezone FROM v2_plan WHERE id = 'pln_c3'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(c3_plan, (None, None));
    let c3_items: Vec<(String, String, String, String, i64, String, i64)> = sqlx::query_as(
        "SELECT id, task_type, mode, target, repeat_count, metric_ids_json, order_index FROM v2_plan_item WHERE plan_id = 'pln_c3' ORDER BY order_index",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(c3_items.len(), 2);
    assert_eq!(c3_items[0].0, "pit_i3_0");
    assert_eq!(c3_items[0].1, "ping");
    assert_eq!(c3_items[0].2, "full");
    assert_eq!(
        serde_json::from_str::<Vec<String>>(&c3_items[0].5).unwrap(),
        default_metrics(TaskType::Ping, Mode::Full)
    );
    assert_eq!(c3_items[1].0, "pit_i4_0");
    assert_eq!(c3_items[1].1, "download");
    assert_eq!(c3_items[1].2, "quick");
    assert_eq!(c3_items[1].3, "http://ok.example.test/file");
    assert_eq!(c3_items[1].4, 3);
    assert_eq!(
        serde_json::from_str::<Vec<String>>(&c3_items[1].5).unwrap(),
        vec!["download.dns_ms".to_string()]
    );

    let skipped: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM v2_plan WHERE id IN ('pln_b2', 'pln_d4')")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(skipped, 0);

    let second = crate::plans::import_legacy_plans_at(&pool, at("2026-02-01T00:00:00Z"))
        .await
        .expect("second import succeeds");
    assert_eq!(second.imported_plans, 0, "{second:?}");
    assert_eq!(second.imported_items, 0, "{second:?}");
    assert_eq!(second.already_imported_plans, 3, "{second:?}");
    assert_eq!(second.skipped_plans, 2, "{second:?}");
    let plan_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM v2_plan")
        .fetch_one(&pool)
        .await
        .unwrap();
    let item_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM v2_plan_item")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!((plan_count, item_count), (3, 4));
    close_pool(path, pool).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_plan_import_is_concurrent_safe() {
    let (path, pool) = legacy_pool().await;
    insert_legacy_user(&pool, "legacy-user", "legacy-concurrent").await;
    for index in 0..3 {
        let plan_id = format!("p{index}");
        insert_legacy_plan(
            &pool,
            &plan_id,
            "legacy-user",
            &format!("并发旧计划 {index}"),
            None,
            None,
            1,
            None,
            "2025-12-01T00:00:00+00:00",
            "2025-12-01T00:00:00+00:00",
        )
        .await;
        insert_legacy_item(
            &pool,
            &format!("i{index}"),
            &plan_id,
            "ping",
            json!(["127.0.0.1"]),
            None,
            1,
            0,
        )
        .await;
    }
    let (first, second) = tokio::join!(
        crate::plans::import_legacy_plans_at(&pool, at("2026-02-01T00:00:00Z")),
        crate::plans::import_legacy_plans_at(&pool, at("2026-02-01T00:00:00Z"))
    );
    let first = first.expect("first import");
    let second = second.expect("second import");
    assert_eq!(
        first.imported_plans + second.imported_plans,
        3,
        "{first:?} {second:?}"
    );
    assert_eq!(first.imported_items + second.imported_items, 3);
    assert_eq!(
        first.already_imported_plans + second.already_imported_plans,
        3
    );
    let plan_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM v2_plan")
        .fetch_one(&pool)
        .await
        .unwrap();
    let item_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM v2_plan_item")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!((plan_count, item_count), (3, 3));
    close_pool(path, pool).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_plan_import_schedules_in_utc_across_dst_fall_back() {
    let (path, pool) = legacy_pool().await;
    insert_legacy_user(&pool, "legacy-user", "legacy-dst-fall").await;
    insert_legacy_plan(
        &pool,
        "dst1",
        "legacy-user",
        "旧 UTC 计划",
        None,
        Some("30 1 * * *"),
        1,
        None,
        "2026-10-01T00:00:00+00:00",
        "2026-10-31T00:00:00+00:00",
    )
    .await;
    insert_legacy_item(
        &pool,
        "i1",
        "dst1",
        "ping",
        json!(["127.0.0.1"]),
        None,
        1,
        0,
    )
    .await;
    let report = crate::plans::import_legacy_plans_at(&pool, at("2026-10-31T00:00:00Z"))
        .await
        .expect("import succeeds");
    assert_eq!(report.imported_plans, 1);
    let timezone: Option<String> =
        sqlx::query_scalar("SELECT cron_timezone FROM v2_plan WHERE id = 'pln_dst1'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(timezone.as_deref(), Some("UTC"));
    let executor = server_executor(&pool);
    let outcome = scheduler::tick(&pool, Some(&executor), at("2026-11-01T06:45:00Z"))
        .await
        .expect("tick succeeds");
    assert_eq!(outcome.started, 1);
    let scheduled_at: Option<String> = sqlx::query_scalar(
        "SELECT scheduled_at FROM v2_plan_run WHERE plan_id = 'pln_dst1' ORDER BY rowid DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(scheduled_at.as_deref(), Some("2026-11-01T01:30:00.000Z"));
    assert_eq!(outcome.next_wake, Some(at("2026-11-02T01:30:00Z")));
    close_pool(path, pool).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_plan_import_schedules_in_utc_across_dst_spring_forward() {
    let (path, pool) = legacy_pool().await;
    insert_legacy_user(&pool, "legacy-user", "legacy-dst-spring").await;
    insert_legacy_plan(
        &pool,
        "dst2",
        "legacy-user",
        "旧 UTC 春季计划",
        None,
        Some("30 2 * * *"),
        1,
        None,
        "2026-03-01T00:00:00+00:00",
        "2026-03-07T12:00:00+00:00",
    )
    .await;
    insert_legacy_item(
        &pool,
        "i1",
        "dst2",
        "ping",
        json!(["127.0.0.1"]),
        None,
        1,
        0,
    )
    .await;
    crate::plans::import_legacy_plans_at(&pool, at("2026-03-07T12:00:00Z"))
        .await
        .expect("import succeeds");
    let executor = server_executor(&pool);
    let outcome = scheduler::tick(&pool, Some(&executor), at("2026-03-08T02:30:00Z"))
        .await
        .expect("tick succeeds");
    assert_eq!(outcome.started, 1);
    let scheduled_at: Option<String> = sqlx::query_scalar(
        "SELECT scheduled_at FROM v2_plan_run WHERE plan_id = 'pln_dst2' ORDER BY rowid DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        scheduled_at.as_deref(),
        Some("2026-03-08T02:30:00.000Z"),
        "legacy cron keeps UTC semantics and must not skip a US DST gap"
    );
    close_pool(path, pool).await;
}

fn server_executor(pool: &SqlitePool) -> Arc<dyn TaskExecutor> {
    let executor =
        Arc::new(Executor::new(pool.clone(), executor_config()).expect("executor builds"));
    let executor: Arc<dyn TaskExecutor> = executor;
    executor
}
