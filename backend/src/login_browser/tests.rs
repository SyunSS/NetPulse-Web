use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use reqwest::StatusCode;
use serde_json::{json, Value};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::process::Command;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use uuid::Uuid;

use crate::capture::browser::{BrowserHost, BrowserOptions};
use crate::capture::video::VideoCaptureConfig;
use crate::config::{
    AppConfig, BrowserConfig, DatabaseConfig, JwtConfig, LoggingConfig, ServerConfig,
    StorageConfig, TaskConfig, VideoBrowserConfig, VideoPlatformConfig,
};
use crate::executor::config::{BrowserLaunchSpec, PingSpec, VideoPoolSpec, WebsitePoolSpec};
use crate::executor::{Executor, ExecutorConfig};
use crate::login_browser::profile;
use crate::login_browser::{
    LoginBrowserConfig, LoginBrowserError, LoginBrowserManager, SessionSnapshot,
};
use crate::measurement::model::{CreateTaskRequest, Mode, TaskStatus, TaskType};
use crate::measurement::repository::{
    create_task as create_measurement_task, ensure_schema, read_task_detail, read_task_results,
};
use crate::utils::ratelimit::RateLimiter;
use crate::utils::response::{AppState, ProgressMessage, TaskJob};
use crate::v2::executor::TaskExecutor;

static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const FLOW_WAIT: Duration = Duration::from_secs(45);
const NEGOTIATION_WAIT: Duration = Duration::from_secs(15);

fn chrome_path() -> PathBuf {
    std::env::var("NETPULSE_CHROME_PATH")
        .or_else(|_| std::env::var("CHROME_PATH"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/home/fjgt/.local/bin/google-chrome"))
}

fn repo_root() -> PathBuf {
    let mut candidates = vec![std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))];
    candidates.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")));
    for mut candidate in candidates {
        loop {
            if candidate.join("tests/fixtures/server.mjs").exists() {
                return candidate;
            }
            if !candidate.pop() {
                break;
            }
        }
    }
    panic!("未找到 tests/fixtures/server.mjs");
}

async fn ensure_fixture_media() -> PathBuf {
    let root = repo_root();
    let media = root.join("tests/fixtures/.generated/media/ad.mp4");
    if media.exists() {
        return media;
    }
    let script = format!(
        "import {{ ensureMedia }} from 'file://{}/tests/fixtures/media.mjs'; await ensureMedia('{}/tests/fixtures/.generated/media');",
        root.display(),
        root.display()
    );
    let status = Command::new("node")
        .current_dir(&root)
        .arg("--input-type=module")
        .arg("-e")
        .arg(script)
        .status()
        .await
        .expect("启动 fixture 媒体生成失败");
    assert!(status.success(), "fixture 媒体生成失败");
    media
}

fn temp_secure_dir() -> PathBuf {
    std::env::temp_dir().join(format!(
        "netpulse-login-browser-{}-{}",
        std::process::id(),
        Uuid::new_v4().simple()
    ))
}

fn platform_config() -> Vec<VideoPlatformConfig> {
    vec![VideoPlatformConfig {
        name: "fixturevideo".to_string(),
        url_keywords: vec!["127.0.0.1".to_string()],
        detect_only: None,
    }]
}

fn manager_config(
    secure_dir: &Path,
    idle_timeout: Duration,
    allow_private_targets: bool,
    explicit_user_data_dir: Option<PathBuf>,
) -> LoginBrowserConfig {
    let capture = VideoCaptureConfig::new();
    let mut extra_args = capture.extra_args.clone();
    extra_args.push("--no-proxy-server".to_string());
    LoginBrowserConfig {
        secure_dir: secure_dir.to_path_buf(),
        executable: chrome_path(),
        headless: true,
        extra_args,
        explicit_user_data_dir,
        platforms: platform_config(),
        idle_timeout,
        launch_timeout: Duration::from_secs(30),
        shutdown_timeout: Duration::from_secs(10),
        allow_private_targets,
        viewport: (1280, 800),
    }
}

fn test_app_config(database_path: &str, secure_dir: &Path) -> AppConfig {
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
            path: chrome_path().to_string_lossy().to_string(),
            headless: true,
        },
        task: TaskConfig {
            concurrency: 2,
            timeout_seconds: 120,
            allow_private_targets: true,
        },
        storage: StorageConfig {
            screenshot_dir: "./storage/screenshots".to_string(),
            excel_dir: "./storage/excel".to_string(),
            secure_dir: secure_dir.to_string_lossy().to_string(),
        },
        jwt: JwtConfig {
            secret: "7d2e1b6f0a4c9e8d3f5a1b7c2e9d4f6a8b0c3e5d7f1a9b2c4e6d8f0a1b3c5e7d".to_string(),
            expiration_hours: 24,
        },
        video_platforms: platform_config(),
        video_browser: VideoBrowserConfig {
            path: chrome_path().to_string_lossy().to_string(),
            headless: true,
            user_data_dir: None,
        },
    }
}

struct TestServer {
    base: String,
    ws_base: String,
    client: reqwest::Client,
    pool: SqlitePool,
    database_path: PathBuf,
    handle: JoinHandle<()>,
    manager: Arc<LoginBrowserManager>,
    secure_dir: PathBuf,
}

impl TestServer {
    async fn start(idle_timeout: Duration, allow_private_targets: bool) -> Self {
        let secure_dir = temp_secure_dir();
        let database_path = std::env::temp_dir().join(format!(
            "netpulse-login-browser-{}-{}.sqlite",
            std::process::id(),
            Uuid::new_v4().simple()
        ));
        let database_text = database_path.to_string_lossy().to_string();
        let pool = crate::database::init_db(&database_text)
            .await
            .expect("临时数据库初始化失败");
        let config = test_app_config(&database_text, &secure_dir);
        let manager = Arc::new(LoginBrowserManager::new(manager_config(
            &secure_dir,
            idle_timeout,
            allow_private_targets,
            None,
        )));
        let (task_tx, _task_rx) = mpsc::channel::<TaskJob>(4);
        let (progress_tx, _) = broadcast::channel::<ProgressMessage>(8);
        let (cancel_tx, _) = broadcast::channel::<String>(8);
        let state = AppState {
            db: pool.clone(),
            config,
            task_tx,
            progress_tx,
            cancel_tx,
            rate_limiter: Arc::new(RateLimiter::new(100_000, 60)),
            task_executor: None,
        };
        let app = crate::api::build_router_with_login_browser(state, manager.clone());
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("绑定测试监听失败");
        let address = listener.local_addr().expect("测试监听地址");
        let handle = tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await;
        });
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .expect("HTTP 客户端构造失败");
        Self {
            base: format!("http://{address}"),
            ws_base: format!("ws://{address}"),
            client,
            pool,
            database_path,
            handle,
            manager,
            secure_dir,
        }
    }

    async fn stop(self) {
        self.handle.abort();
        self.manager.shutdown().await;
        self.pool.close().await;
        let _ = std::fs::remove_file(&self.database_path);
        let _ = std::fs::remove_file(format!("{}-wal", self.database_path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", self.database_path.display()));
        let _ = std::fs::remove_dir_all(&self.secure_dir);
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
        let response = builder.send().await.expect("HTTP 请求失败");
        let status = response.status();
        let value = response.json::<Value>().await.unwrap_or(Value::Null);
        (status, value)
    }

    async fn login_user(&self, username: &str) -> (String, String) {
        let credentials = json!({
            "username": username,
            "password": "Passw0rd9"
        });
        let (status, body) = self
            .request(
                reqwest::Method::POST,
                "/api/auth/register",
                None,
                Some(credentials.clone()),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body.get("code").and_then(Value::as_i64),
            Some(0),
            "注册失败: {body}"
        );
        let (status, body) = self
            .request(
                reqwest::Method::POST,
                "/api/auth/login",
                None,
                Some(credentials),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        let token = body["data"]["token"]
            .as_str()
            .unwrap_or_else(|| panic!("登录缺少 token: {body}"))
            .to_string();
        let user_id = body["data"]["user"]["id"]
            .as_str()
            .unwrap_or_else(|| panic!("登录缺少 user id: {body}"))
            .to_string();
        (token, user_id)
    }
}

struct LoginServer {
    base: String,
    task: JoinHandle<()>,
}

impl LoginServer {
    async fn start(media_path: PathBuf) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("绑定登录页服务失败");
        let port = listener.local_addr().unwrap().port();
        let media =
            std::fs::read(media_path).unwrap_or_else(|error| panic!("读取媒体失败: {error}"));
        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let media = media.clone();
                tokio::spawn(async move {
                    let mut buffer = [0u8; 8192];
                    let read = stream.read(&mut buffer).await.unwrap_or(0);
                    let request = String::from_utf8_lossy(&buffer[..read]);
                    let target = request
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let (path, query) = target.split_once('?').unwrap_or((target, ""));
                    let cookie = cookie_user(&request);
                    match path {
                        "/login" => {
                            respond_html(&mut stream, login_page()).await;
                        }
                        "/login-submit" => {
                            let user = query
                                .split('&')
                                .find_map(|pair| pair.strip_prefix("user="))
                                .unwrap_or("guest");
                            let header = format!(
                                "HTTP/1.1 302 Found\r\nLocation: /home?user={user}\r\nSet-Cookie: np_session={user}; Max-Age=3600; Path=/; HttpOnly\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            );
                            let _ = stream.write_all(header.as_bytes()).await;
                            let _ = stream.shutdown().await;
                        }
                        "/home" => {
                            respond_html(&mut stream, home_page(cookie.as_deref())).await;
                        }
                        "/scroll" => {
                            respond_html(&mut stream, scroll_page()).await;
                        }
                        "/video-auth.html" => {
                            respond_html(&mut stream, video_auth_page(cookie.as_deref())).await;
                        }
                        "/media/ad.mp4" => {
                            let header = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                                media.len()
                            );
                            let _ = stream.write_all(header.as_bytes()).await;
                            let _ = stream.write_all(&media).await;
                            let _ = stream.shutdown().await;
                        }
                        _ => {
                            let response = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                            let _ = stream.write_all(response.as_bytes()).await;
                            let _ = stream.shutdown().await;
                        }
                    }
                });
            }
        });
        Self {
            base: format!("http://127.0.0.1:{port}"),
            task,
        }
    }
}

impl Drop for LoginServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn respond_html(stream: &mut tokio::net::TcpStream, body: String) {
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

fn login_page() -> String {
    "<!doctype html><html><head><meta charset=\"utf-8\"><title>login</title><style>html,body{margin:0}#user{position:absolute;left:0;top:0;width:200px;height:40px;font-size:20px}#submit{position:absolute;left:0;top:60px;width:120px;height:40px;font-size:20px}</style></head><body><form id=\"form\" method=\"GET\" action=\"/login-submit\"><input id=\"user\" name=\"user\" autocomplete=\"off\"><button id=\"submit\" type=\"submit\">登录</button></form></body></html>".to_string()
}

fn cookie_user(request: &str) -> Option<String> {
    for line in request.lines().skip(1) {
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case("cookie") {
            continue;
        }
        for pair in value.split(';') {
            if let Some(user) = pair.trim().strip_prefix("np_session=") {
                if !user.is_empty() {
                    return Some(user.to_string());
                }
            }
        }
    }
    None
}

fn safe_user(user: Option<&str>) -> String {
    let text: String = user
        .unwrap_or("guest")
        .chars()
        .filter(|character| {
            character.is_ascii_alphanumeric() || *character == '_' || *character == '-'
        })
        .take(32)
        .collect();
    if text.is_empty() {
        "guest".to_string()
    } else {
        text
    }
}

fn home_page(user: Option<&str>) -> String {
    let user = safe_user(user);
    format!("<!doctype html><html><head><meta charset=\"utf-8\"><title>home-{user}</title></head><body><div id=\"state\">logged-in:{user}</div></body></html>")
}

fn scroll_page() -> String {
    "<!doctype html><html><head><meta charset=\"utf-8\"><title>scroll</title></head><body style=\"margin:0;height:3000px\"><div style=\"height:3000px\">scroll</div><script>window.addEventListener('wheel', function (event) { document.title = 'wheel-' + Math.round(event.deltaY); });</script></body></html>".to_string()
}

fn video_auth_page(user: Option<&str>) -> String {
    if safe_user(user) == "alice" {
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>video-auth</title></head><body><main><video id=\"player\" src=\"/media/ad.mp4\" muted autoplay playsinline preload=\"auto\" width=\"640\" height=\"360\" controls></video></main><script>document.getElementById('player').play().catch(function () {});</script></body></html>".to_string()
    } else {
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>login-required</title></head><body><main>login-required</main></body></html>".to_string()
    }
}

struct WsClient {
    stream: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    pending: VecDeque<Value>,
}

impl WsClient {
    async fn connect(url: &str) -> Result<Self, String> {
        let (stream, _) = tokio_tungstenite::connect_async(url)
            .await
            .map_err(|error| error.to_string())?;
        Ok(Self {
            stream,
            pending: VecDeque::new(),
        })
    }

    async fn send(&mut self, value: Value) {
        self.stream
            .send(WsMessage::Text(value.to_string().into()))
            .await
            .expect("发送 WS 消息失败");
    }

    async fn recv_json(&mut self, timeout: Duration) -> Option<Value> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return None;
            }
            match tokio::time::timeout(remaining, self.stream.next()).await {
                Ok(Some(Ok(WsMessage::Text(text)))) => {
                    return serde_json::from_str(text.as_str()).ok();
                }
                Ok(Some(Ok(WsMessage::Ping(payload)))) => {
                    let _ = self.stream.send(WsMessage::Pong(payload)).await;
                }
                Ok(Some(Ok(WsMessage::Close(_)))) | Ok(None) => return None,
                Ok(Some(Ok(_))) => continue,
                Ok(Some(Err(_))) => return None,
                Err(_) => return None,
            }
        }
    }

    async fn wait<F>(&mut self, timeout: Duration, predicate: F) -> Value
    where
        F: Fn(&Value) -> bool,
    {
        if let Some(index) = self.pending.iter().position(|value| predicate(value)) {
            return self.pending.remove(index).expect("匹配的缓存消息存在");
        }
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(!remaining.is_zero(), "等待 WebSocket 消息超时");
            let value = match self.recv_json(remaining).await {
                Some(value) => value,
                None if tokio::time::Instant::now() >= deadline => {
                    panic!("等待 WebSocket 消息超时")
                }
                None => panic!("WebSocket 在等待目标消息前关闭"),
            };
            if value.get("type").and_then(Value::as_str) == Some("error") {
                panic!("服务端返回错误: {value}");
            }
            if predicate(&value) {
                return value;
            }
            if self.pending.len() >= 4 {
                self.pending.pop_front();
            }
            self.pending.push_back(value);
        }
    }

    async fn wait_frame(&mut self, timeout: Duration) -> Value {
        self.wait(timeout, |value| {
            value.get("type").and_then(Value::as_str) == Some("frame")
        })
        .await
    }

    async fn wait_state_contains(&mut self, timeout: Duration, needle: &str) -> Value {
        let needle = needle.to_string();
        self.wait(timeout, move |value| {
            value.get("type").and_then(Value::as_str) == Some("state")
                && value
                    .get("url")
                    .and_then(Value::as_str)
                    .is_some_and(|url| url.contains(&needle))
        })
        .await
    }

    async fn wait_state_title(&mut self, timeout: Duration, expected: &str) -> Value {
        let expected = expected.to_string();
        self.wait(timeout, move |value| {
            value.get("type").and_then(Value::as_str) == Some("state")
                && value.get("title").and_then(Value::as_str) == Some(expected.as_str())
        })
        .await
    }
}

fn create_body(target_url: &str, platform: Option<&str>) -> Value {
    match platform {
        Some(platform) => json!({ "target_url": target_url, "platform": platform }),
        None => json!({ "target_url": target_url }),
    }
}

async fn open_session(
    server: &TestServer,
    token: &str,
    target_url: &str,
    platform: Option<&str>,
) -> SessionSnapshot {
    let (status, body) = server
        .request(
            reqwest::Method::POST,
            "/api/v2/browser-sessions",
            Some(token),
            Some(create_body(target_url, platform)),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "创建会话失败: {body}");
    serde_json::from_value::<SessionSnapshot>(body["data"].clone()).expect("会话响应结构不正确")
}

fn ws_url(server: &TestServer, snapshot: &SessionSnapshot, token: &str) -> String {
    format!(
        "{}{}?token={}",
        server.ws_base, snapshot.websocket_path, token
    )
}

async fn pointer_click(ws: &mut WsClient, x: f64, y: f64, frame_width: u32, frame_height: u32) {
    let scaled_x = x * frame_width as f64 / 1280.0;
    let scaled_y = y * frame_height as f64 / 800.0;
    ws.send(json!({ "type": "pointer", "action": "down", "x": scaled_x, "y": scaled_y, "button": "left" }))
        .await;
    ws.send(json!({ "type": "pointer", "action": "up", "x": scaled_x, "y": scaled_y, "button": "left" }))
        .await;
}

async fn press_key(ws: &mut WsClient, key: &str) {
    ws.send(json!({ "type": "key", "action": "press", "key": key }))
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browser_session_login_flow_persists_cookie_across_hosts() {
    let _guard = TEST_LOCK.lock().await;
    let media = ensure_fixture_media().await;
    let login_server = LoginServer::start(media).await;
    let server = TestServer::start(Duration::from_secs(60), true).await;
    let (token, user_id) = server.login_user("alice").await;
    let target = format!("{}/login", login_server.base);
    let snapshot = open_session(&server, &token, &target, None).await;
    assert_eq!(snapshot.state, "active");
    assert_eq!(snapshot.profile_platform, "fixturevideo");
    assert_eq!(snapshot.current_url, target);
    assert!(!snapshot.session_id.is_empty());
    assert_eq!(
        snapshot.websocket_path,
        format!("/api/v2/browser-sessions/{}/stream", snapshot.session_id)
    );

    let mut ws = WsClient::connect(&ws_url(&server, &snapshot, &token))
        .await
        .expect("连接会话 WebSocket 失败");
    ws.wait_state_title(FLOW_WAIT, "login").await;
    let frame = ws.wait_frame(FLOW_WAIT).await;
    let frame_width = frame["width"].as_u64().expect("frame 缺少 width") as u32;
    let frame_height = frame["height"].as_u64().expect("frame 缺少 height") as u32;
    let image = frame["image"].as_str().expect("frame 缺少 image");
    assert!(frame_width > 0 && frame_height > 0);
    assert!(image.starts_with("/9j/"), "frame 不是 JPEG base64");
    assert!(frame["sequence"].as_u64().unwrap_or(0) >= 1);

    pointer_click(&mut ws, 100.0, 20.0, frame_width, frame_height).await;
    ws.send(json!({ "type": "key", "action": "text", "text": "alicx" }))
        .await;
    press_key(&mut ws, "Backspace").await;
    press_key(&mut ws, "e").await;
    press_key(&mut ws, "Enter").await;
    ws.wait_state_contains(FLOW_WAIT, "/home?user=alice").await;
    ws.wait_state_title(FLOW_WAIT, "home-alice").await;

    let (status, body) = server
        .request(
            reqwest::Method::GET,
            &format!("/api/v2/browser-sessions/{}", snapshot.session_id),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["state"], "active");
    assert_eq!(body["data"]["title"], "home-alice");
    assert!(body["data"]["current_url"]
        .as_str()
        .unwrap_or_default()
        .contains("/home?user=alice"));

    ws.send(json!({ "type": "navigate", "url": format!("{}/login", login_server.base) }))
        .await;
    ws.wait_state_contains(FLOW_WAIT, "/login").await;
    ws.wait_state_title(FLOW_WAIT, "login").await;
    pointer_click(&mut ws, 100.0, 20.0, frame_width, frame_height).await;
    ws.send(json!({ "type": "key", "action": "text", "text": "bob" }))
        .await;
    let click_x = 60.0 * frame_width as f64 / 1280.0;
    let click_y = 80.0 * frame_height as f64 / 800.0;
    ws.send(json!({ "type": "pointer", "action": "click", "x": click_x, "y": click_y, "button": "left" }))
        .await;
    ws.wait_state_contains(FLOW_WAIT, "/home?user=bob").await;
    ws.wait_state_title(FLOW_WAIT, "home-bob").await;

    ws.send(json!({ "type": "navigate", "url": format!("{}/scroll", login_server.base) }))
        .await;
    ws.wait_state_contains(Duration::from_secs(15), "/scroll")
        .await;
    ws.wait_state_title(Duration::from_secs(15), "scroll").await;
    ws.send(json!({
        "type": "pointer",
        "action": "wheel",
        "x": 100.0 * frame_width as f64 / 1280.0,
        "y": 100.0 * frame_height as f64 / 800.0,
        "delta_x": 0,
        "delta_y": 120
    }))
    .await;
    ws.wait_state_title(Duration::from_secs(10), "wheel-120")
        .await;

    ws.send(json!({ "type": "reload" })).await;
    ws.send(json!({ "type": "back" })).await;
    ws.wait_state_contains(Duration::from_secs(15), "/home?user=bob")
        .await;
    ws.send(json!({ "type": "forward" })).await;
    ws.wait_state_contains(Duration::from_secs(15), "/scroll")
        .await;

    ws.send(json!({ "type": "close" })).await;
    let mut closed = false;
    for _ in 0..20 {
        match ws.recv_json(Duration::from_secs(10)).await {
            None => {
                closed = true;
                break;
            }
            Some(message) if message.get("type").and_then(Value::as_str) == Some("error") => {
                closed = true;
                break;
            }
            Some(_) => continue,
        }
    }
    assert!(closed, "close 命令后 WebSocket 未关闭");

    let (status, _) = server
        .request(
            reqwest::Method::GET,
            &format!("/api/v2/browser-sessions/{}", snapshot.session_id),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, list) = server
        .request(
            reqwest::Method::GET,
            "/api/v2/browser-sessions",
            Some(&token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["data"]["total"], 0);

    let profile_dir = profile::profile_dir(&server.secure_dir, &user_id, "fixturevideo");
    assert!(profile_dir.is_dir(), "登录资料目录未保留");
    let host = BrowserHost::launch(
        BrowserOptions::new(chrome_path())
            .with_extra_arg("--no-proxy-server")
            .with_user_data_dir(profile_dir.clone()),
    )
    .await
    .expect("使用同一 profile 重启 Chrome 失败");
    let context = host.default_context();
    let page = context.create_page().await.expect("默认上下文创建页面失败");
    page.navigate(&format!("{}/home", login_server.base))
        .await
        .expect("导航到登录态页面失败");
    let mut title = String::new();
    for _ in 0..100 {
        let value = page.evaluate("document.title").await.unwrap_or(Value::Null);
        title = value.as_str().unwrap_or_default().to_string();
        if title == "home-bob" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(title, "home-bob", "重启后未读取到持久登录态");
    let _ = page.close().await;
    let _ = host.shutdown().await;
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_routes_enforce_jwt_owner_isolation() {
    let _guard = TEST_LOCK.lock().await;
    let media = ensure_fixture_media().await;
    let login_server = LoginServer::start(media).await;
    let server = TestServer::start(Duration::from_secs(60), true).await;
    let (alice, alice_id) = server.login_user("alice").await;
    let (bob, bob_id) = server.login_user("bob").await;
    let target = format!("{}/login", login_server.base);

    let (status, _) = server
        .request(
            reqwest::Method::POST,
            "/api/v2/browser-sessions",
            None,
            Some(create_body(&target, None)),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let snapshot = open_session(&server, &alice, &target, None).await;
    let (status, _) = server
        .request(
            reqwest::Method::POST,
            "/api/v2/browser-sessions",
            Some(&alice),
            Some(create_body(&target, None)),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "同 profile 不应允许第二个会话"
    );

    let bob_snapshot = open_session(&server, &bob, &target, None).await;
    assert_ne!(bob_snapshot.session_id, snapshot.session_id);
    let alice_profile = profile::profile_dir(&server.secure_dir, &alice_id, "fixturevideo");
    let bob_profile = profile::profile_dir(&server.secure_dir, &bob_id, "fixturevideo");
    assert_ne!(alice_profile, bob_profile);
    assert!(alice_profile.is_dir() && bob_profile.is_dir());

    let (status, list) = server
        .request(
            reqwest::Method::GET,
            "/api/v2/browser-sessions",
            Some(&bob),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["data"]["total"], 1);
    assert_eq!(
        list["data"]["items"][0]["session_id"],
        bob_snapshot.session_id
    );
    let list_text = list.to_string();
    assert!(!list_text.contains("cookie"));
    assert!(!list_text.contains(&server.secure_dir.to_string_lossy().to_string()));

    let (status, body) = server
        .request(
            reqwest::Method::GET,
            &format!("/api/v2/browser-sessions/{}", snapshot.session_id),
            Some(&bob),
            None,
        )
        .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "其他用户不应读取会话: {body}"
    );
    let (status, _) = server
        .request(
            reqwest::Method::DELETE,
            &format!("/api/v2/browser-sessions/{}", snapshot.session_id),
            Some(&bob),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "其他用户不应关闭会话");

    let unauthorized_url = format!(
        "{}/api/v2/browser-sessions/{}/stream",
        server.ws_base, snapshot.session_id
    );
    assert!(WsClient::connect(&unauthorized_url).await.is_err());
    let bob_url = format!("{}?token={}", unauthorized_url, bob);
    assert!(WsClient::connect(&bob_url).await.is_err());

    let mut ws = WsClient::connect(&ws_url(&server, &snapshot, &alice))
        .await
        .expect("所属用户连接 WebSocket 失败");
    let initial = ws
        .recv_json(Duration::from_secs(5))
        .await
        .expect("缺少初始 state");
    assert_eq!(initial["type"], "state");
    assert!(initial["url"].is_string());
    assert!(initial["title"].is_string());
    drop(ws);

    tokio::time::sleep(Duration::from_millis(300)).await;
    let (status, _) = server
        .request(
            reqwest::Method::GET,
            &format!("/api/v2/browser-sessions/{}", snapshot.session_id),
            Some(&alice),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "WebSocket 断开后会话应保持活动");
    let mut ws = WsClient::connect(&ws_url(&server, &snapshot, &alice))
        .await
        .expect("重新连接 WebSocket 失败");
    let initial = ws
        .recv_json(Duration::from_secs(5))
        .await
        .expect("缺少重连 state");
    assert_eq!(initial["type"], "state");

    let (status, closed) = server
        .request(
            reqwest::Method::DELETE,
            &format!("/api/v2/browser-sessions/{}", snapshot.session_id),
            Some(&alice),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(closed["data"]["closed"], true);
    let (status, _) = server
        .request(
            reqwest::Method::GET,
            &format!("/api/v2/browser-sessions/{}", snapshot.session_id),
            Some(&alice),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = server
        .request(
            reqwest::Method::DELETE,
            &format!("/api/v2/browser-sessions/{}", bob_snapshot.session_id),
            Some(&bob),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_idle_timeout_expires_and_activity_extends() {
    let _guard = TEST_LOCK.lock().await;
    let media = ensure_fixture_media().await;
    let login_server = LoginServer::start(media).await;
    let server = TestServer::start(Duration::from_millis(3000), true).await;
    let (token, user_id) = server.login_user("alice").await;
    let target = format!("{}/login", login_server.base);
    let snapshot = open_session(&server, &token, &target, None).await;
    let mut ws = WsClient::connect(&ws_url(&server, &snapshot, &token))
        .await
        .expect("连接会话 WebSocket 失败");
    let _ = ws
        .recv_json(Duration::from_secs(10))
        .await
        .expect("缺少初始 state");

    tokio::time::sleep(Duration::from_millis(1200)).await;
    ws.send(json!({ "type": "pointer", "action": "move", "x": 10, "y": 10 }))
        .await;
    tokio::time::sleep(Duration::from_millis(1800)).await;
    let (status, _) = server
        .request(
            reqwest::Method::GET,
            &format!("/api/v2/browser-sessions/{}", snapshot.session_id),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "活动应刷新空闲计时");

    let mut error = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match ws.recv_json(remaining).await {
            Some(value) if value.get("type").and_then(Value::as_str) == Some("error") => {
                error = Some(value);
                break;
            }
            Some(_) => continue,
            None => break,
        }
    }
    let error = error.expect("空闲超时未收到 error 消息");
    assert!(error["message"]
        .as_str()
        .unwrap_or_default()
        .contains("空闲"));
    let closed = ws.recv_json(Duration::from_secs(5)).await;
    assert!(closed.is_none(), "过期后 WebSocket 应关闭");

    let (status, _) = server
        .request(
            reqwest::Method::GET,
            &format!("/api/v2/browser-sessions/{}", snapshot.session_id),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let profile_dir = profile::profile_dir(&server.secure_dir, &user_id, "fixturevideo");
    assert!(profile_dir.is_dir(), "过期关闭后登录资料目录应保留");
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn profile_paths_are_safe_and_platform_validation_rejects_injection() {
    let _guard = TEST_LOCK.lock().await;
    let secure_dir = temp_secure_dir();
    let root = secure_dir.join(profile::PROFILE_ROOT_DIR);
    for user in ["alice", "../../escape", "../../../etc", "user/with/slash"] {
        for platform in ["fixturevideo", "../bilibili", "a b c", "unknown"] {
            let dir = profile::profile_dir(&secure_dir, user, platform);
            assert!(dir.starts_with(&root), "目录越界: {}", dir.display());
            let relative = dir.strip_prefix(&root).unwrap();
            assert!(relative.components().all(|component| match component {
                std::path::Component::Normal(part) => {
                    let text = part.to_string_lossy();
                    !text.is_empty() && text != ".." && !text.contains('/')
                }
                _ => false,
            }));
            assert_ne!(dir, secure_dir);
        }
    }
    assert_ne!(
        profile::profile_dir(&secure_dir, "alice", "fixturevideo"),
        profile::profile_dir(&secure_dir, "bob", "fixturevideo")
    );
    assert_eq!(
        profile::profile_dir(&secure_dir, "alice", "FixtureVideo"),
        profile::profile_dir(&secure_dir, "alice", "fixturevideo")
    );

    let manager = Arc::new(LoginBrowserManager::new(manager_config(
        &secure_dir,
        Duration::from_secs(60),
        true,
        None,
    )));
    for platform in ["../escape", "a/b", "not-configured"] {
        let result = manager
            .create_session("alice", "http://127.0.0.1:9/login", Some(platform))
            .await;
        assert!(
            matches!(result, Err(LoginBrowserError::InvalidRequest(_))),
            "platform {platform} 应被拒绝: {result:?}"
        );
    }
    let denied = Arc::new(LoginBrowserManager::new(manager_config(
        &secure_dir,
        Duration::from_secs(60),
        false,
        None,
    )));
    let result = denied
        .create_session("alice", "http://127.0.0.1:9/login", None)
        .await;
    assert!(
        matches!(result, Err(LoginBrowserError::InvalidRequest(_))),
        "未允许私网目标时应拒绝回环地址: {result:?}"
    );
    let _ = std::fs::remove_dir_all(&secure_dir);
}

fn video_executor_config(
    secure_dir: &Path,
    explicit_user_data_dir: Option<PathBuf>,
) -> ExecutorConfig {
    let mut capture = VideoCaptureConfig::new();
    capture.media_wait = Duration::from_millis(500);
    capture.first_frame_timeout = Duration::from_secs(2);
    capture.quick_ceiling = Duration::from_secs(8);
    capture.poll_interval = Duration::from_millis(100);
    let launch = BrowserLaunchSpec {
        executable: chrome_path(),
        headless: true,
        extra_args: vec!["--no-proxy-server".to_string()],
        launch_timeout: Duration::from_secs(30),
        shutdown_timeout: Duration::from_secs(10),
    };
    ExecutorConfig {
        task_concurrency: 1,
        light_concurrency: 1,
        browser_concurrency: 1,
        queued_task_limit: 4,
        item_timeout: Duration::from_secs(60),
        cancel_grace: Duration::from_secs(2),
        shutdown_timeout: Duration::from_secs(8),
        allow_private_targets: true,
        http_connect_timeout: Duration::from_secs(3),
        website: WebsitePoolSpec {
            hosts: 1,
            launch: launch.clone(),
        },
        video: VideoPoolSpec {
            hosts: 1,
            launch,
            user_data_dir: explicit_user_data_dir,
            login_profile_root: Some(secure_dir.to_path_buf()),
            capture,
        },
        video_platforms: platform_config(),
        ping: PingSpec {
            executable: PathBuf::from("/usr/bin/ping"),
            probe_interval: Duration::from_millis(50),
            reply_timeout: Duration::from_millis(500),
        },
    }
}

async fn temporary_video_pool() -> (PathBuf, SqlitePool) {
    let path = std::env::temp_dir().join(format!(
        "netpulse-login-video-{}-{}.sqlite",
        std::process::id(),
        Uuid::new_v4().simple()
    ));
    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await
        .expect("临时 SQLite 初始化失败");
    sqlx::query("PRAGMA journal_mode=WAL;")
        .execute(&pool)
        .await
        .expect("WAL 初始化失败");
    ensure_schema(&pool).await.expect("v2 schema 初始化失败");
    (path, pool)
}

async fn create_video_task(pool: &SqlitePool, user_id: &str, target: &str) -> String {
    let detail = create_measurement_task(
        pool,
        user_id,
        &CreateTaskRequest {
            task_type: Some(TaskType::Video),
            mode: Some(Mode::Quick),
            targets: Some(vec![target.to_string()]),
            repeat_count: Some(1),
            max_attempts: Some(1),
            metric_ids: None,
        },
        &crate::v2::now_utc(),
    )
    .await
    .expect("创建视频任务失败");
    detail.task.task_id
}

async fn wait_task_status(pool: &SqlitePool, task_id: &str, expected: TaskStatus) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        if read_task_detail(pool, task_id)
            .await
            .ok()
            .is_some_and(|detail| detail.task.status == expected)
        {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn run_video_task(
    executor: &Arc<Executor>,
    pool: &SqlitePool,
    user_id: &str,
    target: &str,
) -> f64 {
    let task_id = create_video_task(pool, user_id, target).await;
    executor.submit_task(&task_id).await.expect("提交任务失败");
    assert!(
        wait_task_status(pool, &task_id, TaskStatus::Completed).await,
        "视频任务未在期限内完成"
    );
    let results = read_task_results(pool, &task_id, &crate::v2::now_utc())
        .await
        .expect("读取任务结果失败");
    let attempt = results.tasks[0].items[0]
        .attempts
        .last()
        .expect("任务缺少 Attempt");
    attempt
        .samples
        .iter()
        .find(|sample| sample.metric_id == "video.media_payload_bytes")
        .and_then(|sample| sample.value)
        .unwrap_or(0.0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn video_executor_reuses_profile_and_isolates_users() {
    let _guard = TEST_LOCK.lock().await;
    let media = ensure_fixture_media().await;
    let login_server = LoginServer::start(media).await;
    let secure_dir = temp_secure_dir();
    let manager = Arc::new(LoginBrowserManager::new(manager_config(
        &secure_dir,
        Duration::from_secs(60),
        true,
        None,
    )));
    let login_url = format!("{}/login", login_server.base);
    let session = manager
        .create_session("alice", &login_url, None)
        .await
        .expect("打开 alice 登录会话失败");
    assert_eq!(session.profile_platform, "fixturevideo");
    let duplicate = manager.create_session("alice", &login_url, None).await;
    assert!(
        matches!(duplicate, Err(LoginBrowserError::Conflict(_))),
        "同 profile 活动会话应返回冲突: {duplicate:?}"
    );

    let (database_path, pool) = temporary_video_pool().await;
    let video_target = format!("{}/video-auth.html", login_server.base);
    let executor = Arc::new(
        Executor::new(pool.clone(), video_executor_config(&secure_dir, None))
            .expect("构造执行器失败"),
    );
    executor.start().await.expect("启动执行器失败");

    let busy_media = run_video_task(&executor, &pool, "alice", &video_target).await;
    assert_eq!(busy_media, 0.0, "登录资料被占用时应回退匿名隔离上下文");

    let login_session = manager
        .session_for_user("alice", &session.session_id)
        .await
        .expect("读取登录会话失败");
    login_session
        .page()
        .navigate(&format!("{}/login-submit?user=alice", login_server.base))
        .await
        .expect("设置登录 Cookie 失败");
    login_session
        .page()
        .navigate(&format!("{}/home", login_server.base))
        .await
        .expect("打开登录态验证页面失败");
    let mut title = String::new();
    for _ in 0..100 {
        title = login_session
            .page()
            .evaluate("document.title")
            .await
            .ok()
            .and_then(|value| value.as_str().map(str::to_string))
            .unwrap_or_default();
        if title == "home-alice" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(title, "home-alice", "登录会话未写入 Cookie");
    manager
        .close_session("alice", &session.session_id)
        .await
        .expect("关闭登录会话失败");
    let alice_profile = profile::profile_dir(&secure_dir, "alice", "fixturevideo");
    assert!(alice_profile.is_dir());
    let holder = BrowserHost::launch(
        BrowserOptions::new(chrome_path())
            .with_extra_arg("--no-proxy-server")
            .with_user_data_dir(alice_profile.clone()),
    )
    .await
    .expect("占用登录资料失败");
    let blocked = manager.create_session("alice", &login_url, None).await;
    assert!(
        matches!(blocked, Err(LoginBrowserError::Conflict(_))),
        "登录资料被任务占用时应返回冲突: {blocked:?}"
    );
    let _ = holder.shutdown().await;

    let alice_media = run_video_task(&executor, &pool, "alice", &video_target).await;
    assert!(
        alice_media > 0.0,
        "关闭登录窗口后任务应读取同一 Cookie 并加载视频"
    );
    let bob_media = run_video_task(&executor, &pool, "bob", &video_target).await;
    assert_eq!(bob_media, 0.0, "不同用户不应共享登录资料");

    executor.shutdown().await.expect("关闭执行器失败");
    let explicit_executor = Arc::new(
        Executor::new(
            pool.clone(),
            video_executor_config(&secure_dir, Some(alice_profile.clone())),
        )
        .expect("构造显式 profile 执行器失败"),
    );
    explicit_executor
        .start()
        .await
        .expect("启动显式 profile 执行器失败");
    let shared_media = run_video_task(&explicit_executor, &pool, "carol", &video_target).await;
    assert!(
        shared_media > 0.0,
        "显式配置 video_browser.user_data_dir 应按配置共享持久 profile"
    );
    explicit_executor
        .shutdown()
        .await
        .expect("关闭显式 profile 执行器失败");

    pool.close().await;
    let _ = std::fs::remove_file(&database_path);
    let _ = std::fs::remove_file(format!("{}-wal", database_path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", database_path.display()));
    let _ = std::fs::remove_dir_all(&secure_dir);
}
