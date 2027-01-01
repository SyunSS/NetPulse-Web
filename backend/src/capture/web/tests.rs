use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::process::{Child, Command};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::collector::{render_barrier, BarrierResult};
use super::WebCapture;
use crate::capture::browser::{BrowserHost, BrowserOptions};
use crate::capture::outcome::CaptureOutcome;
use crate::measurement::catalog::mode_policy;
use crate::measurement::model::{
    Attempt, AttemptStatus, Coverage, ExecutionSummary, Item, Mode, ModePolicy, ReasonCode, Sample,
    SampleStatus, Task, TaskStatus, TaskType, Validity,
};
use crate::measurement::rules::validate_item;

static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn chrome_path() -> PathBuf {
    std::env::var("NETPULSE_CHROME_PATH")
        .or_else(|_| std::env::var("CHROME_PATH"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/home/fjgt/.local/bin/google-chrome"))
}

fn policy(mode: Mode) -> ModePolicy {
    mode_policy(TaskType::Website, mode).clone()
}

async fn launch_host() -> BrowserHost {
    let executable = chrome_path();
    assert!(
        executable.exists(),
        "Chrome 可执行文件不存在: {}",
        executable.display()
    );
    BrowserHost::launch(BrowserOptions::new(executable).with_extra_arg("--no-proxy-server"))
        .await
        .expect("启动真实 Chrome 失败")
}

struct FixtureServer {
    child: Child,
    url: String,
}

impl FixtureServer {
    async fn start() -> Self {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/server.mjs");
        let mut child = Command::new("node")
            .arg(&script)
            .arg("--port")
            .arg("0")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("启动 fixture 服务失败");
        let stdout = child.stdout.take().expect("fixture stdout 不可用");
        let mut lines = BufReader::new(stdout).lines();
        let mut url = None;
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(rest) = line.split("fixture server listening url=").nth(1) {
                url = rest.split_whitespace().next().map(str::to_string);
                break;
            }
        }
        let url = url.expect("fixture 服务未输出监听地址");
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(_)) = lines.next_line().await {}
            });
        }
        tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
        Self { child, url }
    }

    async fn stop(mut self) {
        let _ = self.child.kill().await;
        let _ = self.child.wait().await;
    }
}

impl Drop for FixtureServer {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

fn capture_runner() -> WebCapture {
    WebCapture::new(chrome_path()).with_extra_arg("--no-proxy-server")
}

fn sample<'a>(outcome: &'a CaptureOutcome, metric_id: &str) -> &'a Sample {
    outcome
        .samples
        .iter()
        .find(|sample| sample.metric_id == metric_id)
        .unwrap_or_else(|| panic!("missing sample {metric_id}"))
}

fn observed(outcome: &CaptureOutcome, metric_id: &str) -> f64 {
    let sample = sample(outcome, metric_id);
    assert_eq!(sample.status, SampleStatus::Observed, "{metric_id}");
    sample
        .value
        .unwrap_or_else(|| panic!("missing value {metric_id}"))
}

fn assert_unavailable(
    outcome: &CaptureOutcome,
    metric_id: &str,
    status: SampleStatus,
    code: ReasonCode,
) {
    let sample = sample(outcome, metric_id);
    assert_eq!(sample.status, status, "{metric_id}");
    assert_eq!(sample.value, None, "{metric_id}");
    assert_eq!(
        sample.reason.as_ref().map(|reason| reason.code),
        Some(code),
        "{metric_id}"
    );
}

fn validate_outcome(outcome: &CaptureOutcome, policy: &ModePolicy, mode: Mode) {
    let started_at = outcome.samples[0].observed_window.started_at.clone();
    let finished_at = outcome.samples[0].observed_window.ended_at.clone();
    let status = if outcome.validity == Validity::Invalid {
        AttemptStatus::Cancelled
    } else if outcome.error.is_some() {
        AttemptStatus::Failed
    } else {
        AttemptStatus::Completed
    };
    let attempt = Attempt {
        attempt_id: "att_web_contract".into(),
        sequence: 1,
        kind: "initial".into(),
        retry_of_attempt_id: None,
        status,
        validity: outcome.validity,
        invalid_reasons: outcome.invalid_reasons.clone(),
        playback: None,
        started_at: started_at.clone(),
        finished_at: Some(finished_at.clone()),
        error: outcome.error.clone(),
        samples: outcome.samples.clone(),
        artifacts: outcome.artifacts.clone(),
        events: outcome.events.clone(),
    };
    let item = Item {
        item_id: "itm_web_contract".into(),
        target: "fixture".into(),
        platform: None,
        repeat_index: 1,
        latest_attempt_id: Some(attempt.attempt_id.clone()),
        attempts: vec![attempt],
    };
    let task = Task {
        task_id: "tsk_web_contract".into(),
        task_type: TaskType::Website,
        mode,
        target_count: 1,
        repeat_count: 1,
        max_attempts: 1,
        metric_ids: policy.metric_ids.clone(),
        status: TaskStatus::Completed,
        created_at: started_at.clone(),
        started_at: Some(started_at),
        finished_at: Some(finished_at),
        plan_id: None,
        plan_run_id: None,
        execution: ExecutionSummary {
            planned: 1,
            not_started: 0,
            running: 0,
            completed: 1,
            failed: 0,
            cancelled: 0,
        },
        completeness: Coverage {
            numerator: 0,
            denominator: 0,
            rate: None,
        },
        playback: None,
    };
    validate_item(&task, &item).expect("网页采集结果应满足 measurement 契约");
}

struct OriginServer {
    port: u16,
    task: JoinHandle<()>,
}

impl OriginServer {
    async fn start(host: &'static str, routes: Vec<(String, &'static str, String)>) -> Self {
        let listener = TcpListener::bind((host, 0)).await.expect("绑定测试源失败");
        let port = listener.local_addr().expect("读取测试源端口失败").port();
        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let routes = routes.clone();
                tokio::spawn(async move {
                    let mut buffer = vec![0u8; 4096];
                    let read = stream.read(&mut buffer).await.unwrap_or(0);
                    if read == 0 {
                        return;
                    }
                    let request = String::from_utf8_lossy(&buffer[..read]);
                    let path = request
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let path = path.split('?').next().unwrap_or("/");
                    let found = routes.iter().find(|(route, _, _)| route == path);
                    let (status, content_type, body) = match found {
                        Some((_, content_type, body)) => ("200 OK", *content_type, body.clone()),
                        None => ("404 Not Found", "text/plain", "not found".to_string()),
                    };
                    let response = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                });
            }
        });
        Self { port, task }
    }
}

impl Drop for OriginServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn fixture_requests(fixture: &FixtureServer, query: &str) -> Value {
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("构建本地 HTTP 客户端失败");
    client
        .get(format!("{}/__control/requests?{}", fixture.url, query))
        .send()
        .await
        .expect("查询 fixture 请求记录失败")
        .json::<Value>()
        .await
        .expect("解析 fixture 请求记录失败")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quick_standard_page_and_full_long_tasks_use_real_chrome() {
    let _guard = TEST_LOCK.lock().await;
    let fixture = FixtureServer::start().await;
    let host = launch_host().await;
    let capture = capture_runner();

    let quick_policy = policy(Mode::Quick);
    let quick = capture
        .capture_in_host(
            &host,
            &format!("{}/site/standard.html", fixture.url),
            &quick_policy,
            CancellationToken::new(),
        )
        .await;
    assert!(quick.error.is_none(), "quick error: {:?}", quick.error);
    assert_eq!(quick.validity, Validity::Valid);
    assert_eq!(observed(&quick, "website.response_status"), 200.0);
    assert!(observed(&quick, "website.transfer_bytes") > 0.0);
    assert!(observed(&quick, "website.dom_content_loaded_ms") > 0.0);
    assert!(observed(&quick, "website.load_ms") > 0.0);
    assert!(observed(&quick, "website.fcp_ms") > 0.0);
    assert!(observed(&quick, "website.lcp_ms") > 0.0);
    assert_eq!(observed(&quick, "website.cls"), 0.0);
    assert!(quick.artifacts.iter().any(|artifact| {
        artifact.kind == crate::measurement::model::ArtifactKind::RequestSummary
    }));
    validate_outcome(&quick, &quick_policy, Mode::Quick);

    let full_policy = policy(Mode::Full);
    let full = capture
        .capture_in_host(
            &host,
            &format!("{}/site/long-tasks.html", fixture.url),
            &full_policy,
            CancellationToken::new(),
        )
        .await;
    assert!(full.error.is_none(), "full error: {:?}", full.error);
    assert_eq!(full.validity, Validity::Valid);
    assert!(observed(&full, "website.long_task_count") >= 2.0);
    assert!(observed(&full, "website.long_task_total_ms") >= 500.0);
    assert!(observed(&full, "website.resource_count") >= 0.0);
    assert_eq!(observed(&full, "website.failed_resource_count"), 0.0);
    validate_outcome(&full, &full_policy, Mode::Full);

    let _ = host.shutdown().await;
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn redirect_iframes_and_failures_are_attributed() {
    let _guard = TEST_LOCK.lock().await;
    let fixture = FixtureServer::start().await;
    let host = launch_host().await;
    let capture = capture_runner();
    let quick_policy = policy(Mode::Quick);
    let full_policy = policy(Mode::Full);

    let redirect = capture
        .capture_in_host(
            &host,
            &format!("{}/site/redirect/start", fixture.url),
            &quick_policy,
            CancellationToken::new(),
        )
        .await;
    assert!(
        redirect.error.is_none(),
        "redirect error: {:?}",
        redirect.error
    );
    assert_eq!(observed(&redirect, "website.response_status"), 200.0);
    assert!(observed(&redirect, "website.load_ms") > 0.0);
    validate_outcome(&redirect, &quick_policy, Mode::Quick);
    let redirect_records = fixture_requests(&fixture, "pathPrefix=/site/redirect").await;
    let statuses: Vec<u64> = redirect_records["requests"]
        .as_array()
        .expect("redirect requests")
        .iter()
        .filter_map(|row| row.get("status").and_then(Value::as_u64))
        .collect();
    assert!(statuses.contains(&302));
    assert!(statuses.contains(&200));
    let paths: Vec<&str> = redirect_records["requests"]
        .as_array()
        .expect("redirect requests")
        .iter()
        .filter_map(|row| row.get("path").and_then(Value::as_str))
        .collect();
    assert!(paths.contains(&"/site/redirect/final.html"));

    let iframes = capture
        .capture_in_host(
            &host,
            &format!("{}/site/iframes.html", fixture.url),
            &full_policy,
            CancellationToken::new(),
        )
        .await;
    assert!(
        iframes.error.is_none(),
        "iframes error: {:?}",
        iframes.error
    );
    assert!(observed(&iframes, "website.resource_count") >= 4.0);
    assert_eq!(observed(&iframes, "website.failed_resource_count"), 0.0);
    validate_outcome(&iframes, &full_policy, Mode::Full);
    let frame_records = fixture_requests(&fixture, "pathPrefix=/site/frame-").await;
    let frame_paths: Vec<&str> = frame_records["requests"]
        .as_array()
        .expect("frame requests")
        .iter()
        .filter_map(|row| row.get("path").and_then(Value::as_str))
        .collect();
    assert!(frame_paths.contains(&"/site/frame-parent.html"));
    assert!(frame_paths.contains(&"/site/frame-child.html"));

    let failures = capture
        .capture_in_host(
            &host,
            &format!("{}/site/failures.html", fixture.url),
            &full_policy,
            CancellationToken::new(),
        )
        .await;
    assert!(
        failures.error.is_none(),
        "failures error: {:?}",
        failures.error
    );
    assert_eq!(observed(&failures, "website.response_status"), 200.0);
    assert!(observed(&failures, "website.resource_count") >= 5.0);
    assert!(observed(&failures, "website.failed_resource_count") >= 5.0);
    validate_outcome(&failures, &full_policy, Mode::Full);

    let _ = host.shutdown().await;
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancellation_and_timeout_keep_contract_statuses() {
    let _guard = TEST_LOCK.lock().await;
    let fixture = FixtureServer::start().await;
    let host = launch_host().await;
    let capture = capture_runner();
    let quick_policy = policy(Mode::Quick);

    let cancel = CancellationToken::new();
    let cancel_for_task = cancel.clone();
    let host_for_task = host.clone();
    let capture_for_task = capture.clone();
    let url = format!("{}/site/slow.html", fixture.url);
    let policy_for_task = quick_policy.clone();
    let task = tokio::spawn(async move {
        capture_for_task
            .capture_in_host(&host_for_task, &url, &policy_for_task, cancel_for_task)
            .await
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    cancel.cancel();
    let canceled = task.await.expect("取消采集任务不应崩溃");
    assert_eq!(canceled.validity, Validity::Invalid);
    assert_eq!(
        canceled.invalid_reasons,
        vec![crate::measurement::model::InvalidReason::CanceledPartial]
    );
    assert_eq!(
        canceled.error.as_ref().map(|error| error.code.as_str()),
        Some("canceled_by_user")
    );
    assert!(canceled
        .events
        .iter()
        .any(|event| event.kind == crate::measurement::model::TimelineEventKind::Canceled));
    for metric_id in &quick_policy.metric_ids {
        assert_unavailable(
            &canceled,
            metric_id,
            SampleStatus::NotCollected,
            ReasonCode::CanceledPartial,
        );
    }
    validate_outcome(&canceled, &quick_policy, Mode::Quick);

    let mut timeout_policy = quick_policy.clone();
    timeout_policy.window.max_wall_ms = Some(500);
    let timed_out = capture
        .capture_in_host(
            &host,
            &format!("{}/site/slow.html", fixture.url),
            &timeout_policy,
            CancellationToken::new(),
        )
        .await;
    assert_eq!(timed_out.validity, Validity::Valid);
    assert_eq!(
        timed_out.error.as_ref().map(|error| error.code.as_str()),
        Some("timeout")
    );
    assert!(timed_out
        .events
        .iter()
        .any(|event| event.kind == crate::measurement::model::TimelineEventKind::CollectTimeout));
    assert_eq!(observed(&timed_out, "website.response_status"), 200.0);
    let mut window_closed = 0;
    for metric_id in &timeout_policy.metric_ids {
        let sample = sample(&timed_out, metric_id);
        if sample.status == SampleStatus::NotCollected {
            assert_eq!(
                sample.reason.as_ref().map(|reason| reason.code),
                Some(ReasonCode::WindowClosed),
                "{metric_id}"
            );
            window_closed += 1;
        }
    }
    assert!(window_closed > 0, "超时结果应保留 window_closed 证据");
    validate_outcome(&timed_out, &timeout_policy, Mode::Quick);

    let _ = host.shutdown().await;
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parallel_slow_pages_observe_fcp_and_lcp() {
    let _guard = TEST_LOCK.lock().await;
    let fixture = FixtureServer::start().await;
    let host = launch_host().await;
    let capture = capture_runner();
    let quick_policy = policy(Mode::Quick);
    let url = format!("{}/site/slow.html", fixture.url);
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(4));
    let mut tasks = Vec::new();
    for _ in 0..4 {
        let capture = capture.clone();
        let host = host.clone();
        let url = url.clone();
        let policy = quick_policy.clone();
        let barrier = barrier.clone();
        tasks.push(tokio::spawn(async move {
            barrier.wait().await;
            capture
                .capture_in_host(&host, &url, &policy, CancellationToken::new())
                .await
        }));
    }
    for (index, task) in tasks.into_iter().enumerate() {
        let outcome = task.await.expect("并行采集任务不应崩溃");
        assert!(
            outcome.error.is_none(),
            "index={index} error={:?}",
            outcome.error
        );
        let fcp = sample(&outcome, "website.fcp_ms");
        let lcp = sample(&outcome, "website.lcp_ms");
        assert_eq!(fcp.status, SampleStatus::Observed, "index={index}");
        assert_eq!(lcp.status, SampleStatus::Observed, "index={index}");
        assert!(
            observed(&outcome, "website.fcp_ms") >= 1000.0,
            "index={index}"
        );
        validate_outcome(&outcome, &quick_policy, Mode::Quick);
    }
    let _ = host.shutdown().await;
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parallel_quick_pages_observe_fcp_and_lcp() {
    let _guard = TEST_LOCK.lock().await;
    let fixture = FixtureServer::start().await;
    let host = launch_host().await;
    let capture = capture_runner();
    let quick_policy = policy(Mode::Quick);
    let url = format!("{}/site/standard.html", fixture.url);
    let media = host.create_context().await.unwrap();
    let video = media.create_page().await.unwrap();
    video
        .navigate(&format!("{}/video/landing.html", fixture.url))
        .await
        .unwrap();
    for round in 0..3 {
        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(4));
        let mut tasks = Vec::new();
        for _ in 0..4 {
            let capture = capture.clone();
            let host = host.clone();
            let url = url.clone();
            let policy = quick_policy.clone();
            let barrier = barrier.clone();
            tasks.push(tokio::spawn(async move {
                barrier.wait().await;
                capture
                    .capture_in_host(&host, &url, &policy, CancellationToken::new())
                    .await
            }));
        }
        for (index, task) in tasks.into_iter().enumerate() {
            let outcome = task.await.expect("并行采集任务不应崩溃");
            let fcp = sample(&outcome, "website.fcp_ms");
            let lcp = sample(&outcome, "website.lcp_ms");
            assert_eq!(outcome.validity, Validity::Valid);
            assert!(
                outcome.error.is_none(),
                "round={round} index={index} error={:?}",
                outcome.error
            );
            assert_eq!(
                fcp.status,
                SampleStatus::Observed,
                "round={round} index={index}"
            );
            assert_eq!(
                lcp.status,
                SampleStatus::Observed,
                "round={round} index={index}"
            );
            validate_outcome(&outcome, &quick_policy, Mode::Quick);
        }
        assert_eq!(video.visibility_state().await.unwrap(), "visible");
    }
    assert!(
        video
            .evaluate("document.querySelector('video').currentTime")
            .await
            .unwrap()
            .as_f64()
            .unwrap()
            > 0.0
    );
    media.dispose().await.unwrap();
    let _ = host.shutdown().await;
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quick_waits_for_first_contentful_paint_beyond_load() {
    let _guard = TEST_LOCK.lock().await;
    let server = OriginServer::start(
        "127.0.0.1",
        vec![(
            "/delayed".into(),
            "text/html; charset=utf-8",
            "<!doctype html><html><head><link rel=\"icon\" href=\"data:,\"></head><body><script>setTimeout(function(){var h=document.createElement('h1');h.textContent='delayed paint';document.body.appendChild(h);},600);</script></body></html>".into(),
        )],
    )
    .await;
    let host = launch_host().await;
    let capture = capture_runner();
    let quick_policy = policy(Mode::Quick);
    let started = std::time::Instant::now();
    let outcome = capture
        .capture_in_host(
            &host,
            &format!("http://127.0.0.1:{}/delayed", server.port),
            &quick_policy,
            CancellationToken::new(),
        )
        .await;
    let elapsed = started.elapsed();
    assert!(
        outcome.error.is_none(),
        "delayed paint error: {:?}",
        outcome.error
    );
    let fcp = observed(&outcome, "website.fcp_ms");
    assert!(fcp >= 400.0, "fcp={fcp}");
    assert!(observed(&outcome, "website.lcp_ms") >= 400.0);
    assert!(elapsed >= Duration::from_millis(500), "elapsed={elapsed:?}");
    validate_outcome(&outcome, &quick_policy, Mode::Quick);

    let mut short_window = quick_policy.clone();
    short_window.window.max_wall_ms = Some(300);
    let timeout = capture
        .capture_in_host(
            &host,
            &format!("http://127.0.0.1:{}/delayed", server.port),
            &short_window,
            CancellationToken::new(),
        )
        .await;
    assert_eq!(timeout.error.as_ref().unwrap().code, "timeout");
    assert!(observed(&timeout, "website.load_ms") > 0.0);
    for id in ["website.fcp_ms", "website.lcp_ms"] {
        assert_unavailable(
            &timeout,
            id,
            SampleStatus::NotCollected,
            ReasonCode::WindowClosed,
        );
    }
    validate_outcome(&timeout, &short_window, Mode::Quick);
    let _ = host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn barrier_waits_for_hidden_page_and_missing_probe() {
    let _guard = TEST_LOCK.lock().await;
    let server = OriginServer::start(
        "127.0.0.1",
        vec![(
            "/page".into(),
            "text/html; charset=utf-8",
            "<!doctype html><html><head><link rel=\"icon\" href=\"data:,\"></head><body><h1>barrier</h1></body></html>".into(),
        )],
    )
    .await;
    let host = launch_host().await;
    let context = host.create_context().await.expect("创建上下文失败");
    let other = context.create_page().await.expect("创建窗口页失败");
    let hidden = context.create_page_in_tab().await.expect("创建隐藏页失败");
    hidden
        .add_init_script_in_world(
            "barrier-test",
            &super::probe::render("__npBarrierTest", "__npUnusedBinding"),
        )
        .await
        .expect("注册测试探针失败");
    let context_id = {
        let mut events = host.subscribe_events();
        hidden
            .navigate(&format!("http://127.0.0.1:{}/page", server.port))
            .await
            .expect("导航隐藏页失败");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let event = tokio::time::timeout_at(deadline, events.recv())
                .await
                .expect("等待隔离世界上下文超时")
                .expect("事件通道关闭");
            if event.method == "Runtime.executionContextCreated"
                && event.session_id.as_deref() == Some(hidden.session_id())
                && event.params["context"]["name"].as_str() == Some("barrier-test")
            {
                break event.params["context"]["id"].as_u64().expect("context id");
            }
        }
    };
    if hidden.visibility_state().await.expect("查询可见性失败") != "hidden" {
        let _ = other.call("Page.bringToFront", json!({})).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        hidden.visibility_state().await.expect("查询可见性失败"),
        "hidden"
    );
    let cancel = CancellationToken::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let future = render_barrier(
        &host,
        &hidden,
        "__npBarrierTest",
        Some(context_id),
        true,
        &cancel,
        deadline,
    );
    tokio::pin!(future);
    let early = tokio::time::timeout(Duration::from_millis(150), &mut future).await;
    assert!(early.is_err(), "隐藏页面屏障必须继续等待");
    let _ = hidden.call("Page.bringToFront", json!({})).await;
    let result = tokio::time::timeout(Duration::from_secs(5), future)
        .await
        .expect("屏障应在页面可见后完成");
    assert!(matches!(result, BarrierResult::Completed));
    let missing_deadline = tokio::time::Instant::now() + Duration::from_millis(200);
    let missing = render_barrier(
        &host,
        &hidden,
        "__npBarrierMissing",
        Some(context_id),
        false,
        &cancel,
        missing_deadline,
    )
    .await;
    assert!(matches!(missing, BarrierResult::NotReady));
    let _ = other.close().await;
    let _ = hidden.close().await;
    let _ = context.dispose().await;
    let _ = host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oopif_iframe_document_and_resources_are_counted() {
    let _guard = TEST_LOCK.lock().await;
    let frame = OriginServer::start(
        "127.0.0.2",
        vec![
            (
                "/frame".into(),
                "text/html; charset=utf-8",
                "<!doctype html><html><head><link rel=\"icon\" href=\"data:,\"></head><body><img src=\"/pixel.svg\" width=\"20\" height=\"20\"></body></html>".into(),
            ),
            (
                "/pixel.svg".into(),
                "image/svg+xml",
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"20\" height=\"20\"><rect width=\"20\" height=\"20\" fill=\"#4466aa\"/></svg>".into(),
            ),
        ],
    )
    .await;
    let host = OriginServer::start(
        "127.0.0.1",
        vec![(
            "/host".into(),
            "text/html; charset=utf-8",
            format!(
                "<!doctype html><html><head><link rel=\"icon\" href=\"data:,\"></head><body><h1>oopif host</h1><p>host content</p><iframe src=\"http://127.0.0.2:{}/frame\" width=\"200\" height=\"120\"></iframe></body></html>",
                frame.port
            ),
        )],
    )
    .await;
    let capture = capture_runner();
    let full_policy = policy(Mode::Full);
    let outcome = capture
        .capture(
            &format!("http://127.0.0.1:{}/host", host.port),
            &full_policy,
            CancellationToken::new(),
        )
        .await;
    assert!(outcome.error.is_none(), "oopif error: {:?}", outcome.error);
    assert_eq!(outcome.validity, Validity::Valid);
    assert_eq!(
        observed(&outcome, "website.resource_count"),
        2.0,
        "iframe 文档与子资源各计一次"
    );
    assert_eq!(observed(&outcome, "website.failed_resource_count"), 0.0);
    validate_outcome(&outcome, &full_policy, Mode::Full);
}
