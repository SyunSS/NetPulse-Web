use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::process::{Child, Command};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use url::Url;

use super::{VideoCapture, VideoCaptureConfig, VideoCaptureHints};
use crate::capture::browser::BrowserOptions;
use crate::capture::outcome::CaptureOutcome;
use crate::measurement::catalog::mode_policy;
use crate::measurement::model::{
    ArtifactKind, Attempt, AttemptStatus, Coverage, ExecutionSummary, Item, Mode, PlaybackState,
    ReasonCode, Sample, SampleStatus, StartupEvidence, Task, TaskStatus, TaskType, TimelineEventKind,
    Validity,
};
use crate::measurement::rules::validate_item;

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

fn chrome_path() -> PathBuf {
    std::env::var("NETPULSE_CHROME_PATH")
        .or_else(|_| std::env::var("CHROME_PATH"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/home/fjgt/.local/bin/google-chrome"))
}

struct FixtureServer {
    child: Child,
    url: String,
}

impl FixtureServer {
    async fn start() -> Self {
        let root = repo_root();
        let state_file = std::env::temp_dir().join(format!(
            "np-video-fixture-{}-{:?}.json",
            std::process::id(),
            std::thread::current().id()
        ));
        let mut command = Command::new("node");
        command.current_dir(&root);
        command
            .arg("tests/fixtures/server.mjs")
            .arg("--port")
            .arg("0")
            .arg("--state-file")
            .arg(&state_file);
        command
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        let mut child = command.spawn().expect("启动 fixture 服务失败");
        let stdout = child.stdout.take().expect("fixture 服务缺少 stdout");
        let mut lines = BufReader::new(stdout).lines();
        let url = tokio::time::timeout(Duration::from_secs(180), async {
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(index) = line.find("url=") {
                    let rest = &line[index + 4..];
                    let candidate = rest.split_whitespace().next().unwrap_or_default();
                    if candidate.starts_with("http://") {
                        return candidate.to_string();
                    }
                }
            }
            String::new()
        })
        .await
        .expect("fixture 服务启动超时");
        assert!(!url.is_empty(), "fixture 服务未输出监听地址");
        Self { child, url }
    }

    async fn stop(mut self) {
        let _ = self.child.start_kill();
        let _ = self.child.wait().await;
    }
}

impl Drop for FixtureServer {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

struct ExperimentsServer {
    child: Child,
    url: String,
}

impl ExperimentsServer {
    async fn start() -> Self {
        let root = repo_root();
        let generated = root.join("experiments/video/.generated/mse/init.mp4");
        if !generated.exists() {
            let status = Command::new("node")
                .current_dir(&root)
                .arg("experiments/video/src/generate-media.mjs")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .await
                .expect("生成视频实验媒体失败");
            assert!(status.success(), "生成视频实验媒体失败");
        }
        let script = format!(
            "import {{ startFixtureServer }} from 'file://{}/experiments/video/src/server.mjs'; const server = await startFixtureServer(); console.log('url=' + server.origin);",
            root.display()
        );
        let mut child = Command::new("node")
            .current_dir(&root)
            .arg("--input-type=module")
            .arg("-e")
            .arg(script)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("启动视频实验服务失败");
        let stdout = child.stdout.take().expect("视频实验服务缺少 stdout");
        let mut lines = BufReader::new(stdout).lines();
        let url = tokio::time::timeout(Duration::from_secs(60), async {
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(index) = line.find("url=") {
                    let rest = &line[index + 4..];
                    let candidate = rest.split_whitespace().next().unwrap_or_default();
                    if candidate.starts_with("http://") {
                        return candidate.to_string();
                    }
                }
            }
            String::new()
        })
        .await
        .expect("视频实验服务启动超时");
        assert!(!url.is_empty(), "视频实验服务未输出监听地址");
        Self { child, url }
    }

    async fn stop(mut self) {
        let _ = self.child.start_kill();
        let _ = self.child.wait().await;
    }
}

impl Drop for ExperimentsServer {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

#[test]
fn manifest_declarations_resolve_declared_bitrate_source_and_codec() {
    let hls = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=6000000,AVERAGE-BANDWIDTH=5700000,RESOLUTION=1920x1080,CODECS=\"avc1.640028,mp4a.40.2\"\nhigh.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=3000000,RESOLUTION=1280x720,CODECS=\"avc1.4d401f,mp4a.40.2\"\nlow.m3u8\n";
    let hls_info = super::container::parse_manifest("https://media.example.test/master.m3u8", hls)
        .expect("主清单应解析出变体");
    match super::container::select_variant(
        &hls_info,
        Some(1920),
        Some(1080),
        Some("avc1.640028"),
    ) {
        super::container::VariantMatch::Selected(variant) => {
            assert_eq!(variant.declared_bitrate_bps(), Some(6_000_000));
            assert_eq!(variant.bitrate_source, "manifest_hls_bandwidth");
            assert_eq!(variant.video_codec.as_deref(), Some("avc1.640028"));
            assert_eq!(variant.audio_codec.as_deref(), Some("mp4a.40.2"));
        }
        _ => panic!("应匹配到 1080p 变体"),
    }
    assert!(matches!(
        super::container::select_variant(&hls_info, None, None, None),
        super::container::VariantMatch::Ambiguous
    ));
    let dash = "<MPD><Period><AdaptationSet mimeType=\"video/mp4\" codecs=\"avc1.640028\"><Representation id=\"1\" bandwidth=\"6000000\" width=\"1920\" height=\"1080\"/></AdaptationSet></Period></MPD>";
    let dash_info = super::container::parse_manifest("https://media.example.test/manifest.mpd", dash)
        .expect("DASH 清单应解析出 Representation");
    match super::container::select_variant(
        &dash_info,
        Some(1920),
        Some(1080),
        Some("avc1.640028"),
    ) {
        super::container::VariantMatch::Selected(variant) => {
            assert_eq!(variant.declared_bitrate_bps(), Some(6_000_000));
            assert_eq!(variant.bitrate_source, "manifest_dash_bandwidth");
        }
        _ => panic!("应匹配到 DASH Representation"),
    }
}

fn experiment_scenario(scenario_id: &str) -> Value {
    let root = repo_root();
    let text = std::fs::read_to_string(root.join("experiments/video/results/experiments.json"))
        .expect("读取视频实验记录失败");
    let data: Value = serde_json::from_str(&text).expect("视频实验记录不是 JSON");
    data["scenarios"]
        .as_array()
        .expect("视频实验缺少场景数组")
        .iter()
        .find(|scenario| scenario["id"].as_str() == Some(scenario_id))
        .unwrap_or_else(|| panic!("视频实验缺少场景 {scenario_id}"))
        .clone()
}

async fn http_get(url: &str) -> String {
    let parsed = Url::parse(url).expect("URL 无效");
    let host = parsed.host_str().expect("URL 缺少主机").to_string();
    let port = parsed.port_or_known_default().expect("URL 缺少端口");
    let mut path = parsed.path().to_string();
    if let Some(query) = parsed.query() {
        path.push('?');
        path.push_str(query);
    }
    let mut stream = tokio::net::TcpStream::connect((host.as_str(), port))
        .await
        .expect("连接 fixture 控制接口失败");
    let request = format!("GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("发送控制请求失败");
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .await
        .expect("读取控制响应失败");
    let text = String::from_utf8_lossy(&response);
    text.split("\r\n\r\n")
        .nth(1)
        .unwrap_or_default()
        .to_string()
}

async fn media_bytes(fixture_url: &str, id: &str) -> f64 {
    let body = http_get(&format!("{fixture_url}/__control/media")).await;
    let value: Value = serde_json::from_str(&body).expect("媒体清单不是 JSON");
    value
        .get("clips")
        .or_else(|| value.get("media"))
        .or_else(|| value.get("items"))
        .and_then(Value::as_array)
        .and_then(|items| {
            items
                .iter()
                .find(|item| item.get("id").and_then(Value::as_str) == Some(id))
        })
        .and_then(|item| item.get("bytes").and_then(Value::as_f64))
        .unwrap_or_else(|| panic!("媒体清单缺少 {id}"))
}

struct PageServer {
    url: String,
    task: JoinHandle<()>,
}

impl PageServer {
    async fn start(html: String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("绑定测试页面端口失败");
        let port = listener.local_addr().unwrap().port();
        let media_path = repo_root().join("tests/fixtures/.generated/media/ad.mp4");
        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let html = html.clone();
                let media_path = media_path.clone();
                tokio::spawn(async move {
                    let mut buffer = [0u8; 4096];
                    let read = stream.read(&mut buffer).await.unwrap_or(0);
                    let request = String::from_utf8_lossy(&buffer[..read]);
                    let path = request
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/")
                        .split('?')
                        .next()
                        .unwrap_or("/")
                        .to_string();
                    let (content_type, body): (&str, Vec<u8>) = match path.as_str() {
                        "/" => ("text/html; charset=utf-8", html.into_bytes()),
                        "/manifest.m3u8" => (
                            "application/vnd.apple.mpegurl",
                            b"#EXTM3U\n#EXT-X-VERSION:7\n".to_vec(),
                        ),
                        "/license/widevine" => ("application/octet-stream", b"license".to_vec()),
                        "/media/ad.mp4" => (
                            "video/mp4",
                            std::fs::read(&media_path).unwrap_or_default(),
                        ),
                        _ => ("text/plain", b"not found".to_vec()),
                    };
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.write_all(&body).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        Self {
            url: format!("http://127.0.0.1:{port}/"),
            task,
        }
    }
}

impl Drop for PageServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn blocked_page(media_url: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>video-blocked</title></head><body><video id=\"player\" src=\"{media_url}\" preload=\"auto\" width=\"640\" height=\"360\" controls></video><script>document.getElementById('player').play().catch(function () {{}});</script></body></html>"
    )
}

fn blob_page() -> String {
    r#"<!doctype html><html><head><meta charset="utf-8"><title>video-blob</title></head><body><main><p>blob 播放</p></main><script>
fetch('/manifest.m3u8').catch(function () {});
fetch('/license/widevine').catch(function () {});
fetch('/media/ad.mp4').then(function (response) { return response.arrayBuffer(); }).then(function (buffer) {
  var blob = new Blob([buffer], { type: 'video/mp4' });
  var video = document.createElement('video');
  video.id = 'player';
  video.muted = true;
  video.playsInline = true;
  video.preload = 'auto';
  video.width = 640;
  video.height = 360;
  video.controls = true;
  video.src = URL.createObjectURL(blob);
  document.body.appendChild(video);
  video.play().catch(function () {});
});
</script></body></html>"#
        .to_string()
}

fn login_page() -> String {
    r#"<!doctype html><html><head><meta charset="utf-8"><title>video-login</title></head><body><main><p>请登录后观看完整视频</p></main></body></html>"#
        .to_string()
}

fn late_play_page() -> String {
    r#"<!doctype html><html><head><meta charset="utf-8"><title>video-late-play</title></head><body><main><video id="player" src="/media/ad.mp4?late=1" muted autoplay playsinline preload="auto" width="640" height="360" controls></video></main><script>setTimeout(function () { document.getElementById('player').play().catch(function () {}); }, 300);</script></body></html>"#
        .to_string()
}

fn capture_config(
    autoplay_policy: Option<&str>,
    muted_autoplay_fallback: bool,
    first_frame_timeout: Duration,
    media_wait: Duration,
) -> VideoCaptureConfig {
    let mut config = VideoCaptureConfig::new();
    config.autoplay_policy = autoplay_policy.map(str::to_string);
    config.muted_autoplay_fallback = muted_autoplay_fallback;
    config.first_frame_timeout = first_frame_timeout;
    config.media_wait = media_wait;
    config
}

async fn launch_capture(config: VideoCaptureConfig) -> VideoCapture {
    let executable = chrome_path();
    assert!(executable.exists(), "Chrome 可执行文件不存在: {}", executable.display());
    let options = BrowserOptions::new(executable).with_extra_arg("--no-proxy-server");
    VideoCapture::launch(options, config)
        .await
        .expect("启动视频采集浏览器失败")
}

fn sample<'a>(outcome: &'a CaptureOutcome, metric_id: &str) -> &'a Sample {
    outcome
        .samples
        .iter()
        .find(|sample| sample.metric_id == metric_id)
        .unwrap_or_else(|| panic!("缺少样本 {metric_id}"))
}

fn observed(outcome: &CaptureOutcome, metric_id: &str) -> f64 {
    let sample = sample(outcome, metric_id);
    assert_eq!(sample.status, SampleStatus::Observed, "{metric_id}");
    sample.value.unwrap_or_else(|| panic!("样本缺少值 {metric_id}"))
}

async fn assert_fixture_payload(fixture: &FixtureServer, outcome: &CaptureOutcome, clip: &str) {
    let path = format!("/media/{clip}.mp4");
    let body = http_get(&format!("{}/__control/requests?kind=media", fixture.url)).await;
    let data: Value = serde_json::from_str(&body).unwrap();
    let mut sent: Vec<u64> = data["requests"].as_array().unwrap().iter()
        .filter(|request| request["path"] == path)
        .map(|request| request["bytesSent"].as_u64().unwrap())
        .collect();
    let rows = outcome.artifacts.iter().find_map(|a| a.requests.as_ref()).unwrap();
    let mut received: Vec<u64> = rows.iter()
        .filter(|row| row.resource_type.starts_with("media_payload:primary"))
        .map(|row| row.bytes.unwrap())
        .collect();
    sent.sort_unstable();
    received.sort_unstable();
    let payload = observed(outcome, "video.media_payload_bytes");
    eprintln!("{clip}: 服务端={sent:?} 请求摘要={received:?} 样本={payload}");
    assert!(!sent.is_empty());
    assert_eq!(received, sent);
    assert_eq!(payload, sent.iter().sum::<u64>() as f64);
    assert_eq!(observed(outcome, "video.segment_count"), sent.len() as f64);
}

fn assert_startup(outcome: &CaptureOutcome) -> f64 {
    let event = |kind| outcome.events.iter().find(|event| event.kind == kind).unwrap().at_ms;
    let start = event(TimelineEventKind::PlayerReady);
    let frame = event(TimelineEventKind::FirstFrame);
    let sample = sample(outcome, "video.startup_ms");
    assert_eq!(
        sample.status,
        SampleStatus::Observed,
        "startup reason={:?} start={start} frame={frame}",
        sample.reason
    );
    let startup = sample.value.unwrap();
    eprintln!("起点={start:.3}ms 首帧={frame:.3}ms 起播={startup:.1}ms");
    assert!(startup > 0.0 && startup <= frame && start < frame);
    assert!((frame - start - startup).abs() <= 0.051);
    start
}

fn validate(outcome: &CaptureOutcome, policy: &crate::measurement::model::ModePolicy, mode: Mode) {
    let window = outcome
        .samples
        .first()
        .map(|sample| sample.observed_window.clone())
        .expect("缺少样本");
    let status = if outcome.validity == Validity::Invalid {
        AttemptStatus::Cancelled
    } else if outcome.error.is_some() {
        AttemptStatus::Failed
    } else {
        AttemptStatus::Completed
    };
    let attempt = Attempt {
        attempt_id: "att_video".into(),
        sequence: 1,
        kind: "initial".into(),
        retry_of_attempt_id: None,
        status,
        validity: outcome.validity,
        invalid_reasons: outcome.invalid_reasons.clone(),
        playback: outcome.playback.clone(),
        started_at: window.started_at.clone(),
        finished_at: Some(window.ended_at.clone()),
        error: outcome.error.clone(),
        samples: outcome.samples.clone(),
        artifacts: outcome.artifacts.clone(),
        events: outcome.events.clone(),
    };
    let item = Item {
        item_id: "itm_video".into(),
        target: "video-target".into(),
        platform: Some("local".into()),
        repeat_index: 1,
        latest_attempt_id: Some(attempt.attempt_id.clone()),
        attempts: vec![attempt],
    };
    let task = Task {
        task_id: "tsk_video".into(),
        task_type: TaskType::Video,
        mode,
        target_count: 1,
        repeat_count: 1,
        max_attempts: 1,
        metric_ids: policy.metric_ids.clone(),
        status: TaskStatus::Completed,
        created_at: window.started_at.clone(),
        started_at: Some(window.started_at.clone()),
        finished_at: Some(window.ended_at.clone()),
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
    validate_item(&task, &item).expect("采集结果违反测量契约");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn autoplay_matches_fixture_bytes_and_first_visible_frame() {
    let fixture = FixtureServer::start().await;
    let capture = launch_capture(VideoCaptureConfig::new()).await;
    let policy = mode_policy(TaskType::Video, Mode::Full).clone();
    let outcome = capture.capture(
        &format!("{}/video/landing.html", fixture.url), &policy, CancellationToken::new(),
    ).await;
    validate(&outcome, &policy, Mode::Full);
    assert_fixture_payload(&fixture, &outcome, "landing").await;
    assert_startup(&outcome);
    assert!(outcome.playback.as_ref().unwrap().ended);
    assert_eq!(observed(&outcome, "video.media_payload_bytes"), media_bytes(&fixture.url, "landing").await);
    capture.shutdown().await.unwrap();
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn same_element_ad_replacement_starts_new_content_window() {
    let fixture = FixtureServer::start().await;
    let capture = launch_capture(VideoCaptureConfig::new()).await;
    let policy = mode_policy(TaskType::Video, Mode::Full).clone();
    let outcome = capture.capture(
        &format!("{}/video/replace.html?at=500", fixture.url), &policy, CancellationToken::new(),
    ).await;
    validate(&outcome, &policy, Mode::Full);
    assert_fixture_payload(&fixture, &outcome, "feature").await;
    assert_startup(&outcome);
    assert!(outcome.playback.as_ref().unwrap().ended);
    capture.shutdown().await.unwrap();
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_play_call_does_not_invert_startup_anchor() {
    let fixture = FixtureServer::start().await;
    let page = PageServer::start(late_play_page()).await;
    let capture = launch_capture(VideoCaptureConfig::new()).await;
    let policy = mode_policy(TaskType::Video, Mode::Full).clone();
    let outcome = capture
        .capture(&page.url, &policy, CancellationToken::new())
        .await;
    validate(&outcome, &policy, Mode::Full);
    assert_eq!(outcome.playback.as_ref().unwrap().state, PlaybackState::Played);
    assert_startup(&outcome);
    capture.shutdown().await.unwrap();
    drop(page);
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quick_capture_selects_primary_and_defers_window_metrics() {
    let fixture = FixtureServer::start().await;
    let capture = launch_capture(capture_config(None, true, Duration::from_secs(10), Duration::from_secs(2))).await;
    let policy = mode_policy(TaskType::Video, Mode::Quick).clone();
    let outcome = capture
        .capture(
            &format!("{}/video/feed.html", fixture.url),
            &policy,
            CancellationToken::new(),
        )
        .await;
    validate(&outcome, &policy, Mode::Quick);
    assert_eq!(outcome.validity, Validity::Valid);
    let playback = outcome.playback.as_ref().expect("缺少播放状态");
    assert_eq!(playback.state, PlaybackState::Played);
    assert!(playback.play_success);
    assert_eq!(playback.startup_evidence, Some(StartupEvidence::Rvfc));
    assert_startup(&outcome);
    let media = observed(&outcome, "video.media_payload_bytes");
    assert!(media > 0.0);
    assert_eq!(observed(&outcome, "video.manifest_bytes"), 0.0);
    assert!(observed(&outcome, "video.segment_count") >= 1.0);
    assert_eq!(sample(&outcome, "video.http_status").status, SampleStatus::Observed);
    for metric in [
        "video.rebuffer_count",
        "video.rebuffer_ms",
        "video.active_play_ms",
        "video.rebuffer_ratio",
        "video.observed_fps",
        "video.download_rate_bytes_per_second",
    ] {
        let deferred = sample(&outcome, metric);
        assert_eq!(deferred.status, SampleStatus::NotCollected, "{metric}");
        assert_eq!(
            deferred.reason.as_ref().map(|reason| reason.code),
            Some(ReasonCode::WindowClosed),
            "{metric}"
        );
    }
    let artifact = outcome
        .artifacts
        .iter()
        .find(|artifact| artifact.kind == ArtifactKind::RequestSummary)
        .expect("缺少请求摘要产物");
    let rows = artifact.requests.as_ref().expect("请求摘要缺少记录");
    assert!(rows.iter().any(|row| row.resource_type.starts_with("media_payload:primary")));
    assert!(rows.iter().any(|row| row.resource_type.starts_with("media_payload:ad")), "广告请求应单列");
    let feature_bytes = media_bytes(&fixture.url, "feature").await;
    assert!(rows
        .iter()
        .filter(|row| row.resource_type.starts_with("media_payload:primary"))
        .filter_map(|row| row.bytes)
        .all(|bytes| bytes <= feature_bytes as u64 + 1), "单个主内容请求不应重复计数");
    let _ = capture.shutdown().await;
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_capture_reports_playback_metrics_until_ended() {
    let fixture = FixtureServer::start().await;
    let capture = launch_capture(capture_config(None, true, Duration::from_secs(10), Duration::from_secs(2))).await;
    let policy = mode_policy(TaskType::Video, Mode::Full).clone();
    let outcome = capture
        .capture(
            &format!("{}/video/feed.html", fixture.url),
            &policy,
            CancellationToken::new(),
        )
        .await;
    validate(&outcome, &policy, Mode::Full);
    assert_eq!(outcome.validity, Validity::Valid);
    let playback = outcome.playback.as_ref().expect("缺少播放状态");
    assert_eq!(playback.state, PlaybackState::Played);
    assert!(playback.ended);
    assert!(playback.play_success);
    assert_eq!(playback.startup_evidence, Some(StartupEvidence::Rvfc));
    assert_startup(&outcome);
    assert_fixture_payload(&fixture, &outcome, "feature").await;
    assert!(observed(&outcome, "video.active_play_ms") >= 10000.0);
    let duration = observed(&outcome, "video.duration_ms");
    assert!((11500.0..=12500.0).contains(&duration), "duration_ms={duration}");
    let fps = observed(&outcome, "video.observed_fps");
    assert!((15.0..=30.0).contains(&fps), "observed_fps={fps}");
    assert_eq!(observed(&outcome, "video.rebuffer_count"), 0.0);
    assert_eq!(observed(&outcome, "video.rebuffer_ms"), 0.0);
    assert_eq!(observed(&outcome, "video.rebuffer_ratio"), 0.0);
    let download_rate = sample(&outcome, "video.download_rate_bytes_per_second");
    assert!(
        download_rate.status == SampleStatus::Nullable
            || download_rate.value.is_some_and(|value| value > 0.0)
    );
    assert!(observed(&outcome, "video.decoded_frames") > 0.0);
    assert_eq!(sample(&outcome, "video.dropped_frames").status, SampleStatus::Observed);
    assert_eq!(sample(&outcome, "video.dns_ms").status, SampleStatus::Observed);
    assert_eq!(sample(&outcome, "video.tcp_ms").status, SampleStatus::Observed);
    assert_eq!(sample(&outcome, "video.http_status").status, SampleStatus::Observed);
    assert_eq!(observed(&outcome, "video.width_px"), 640.0);
    assert_eq!(observed(&outcome, "video.height_px"), 360.0);
    let player_ready = outcome
        .events
        .iter()
        .find(|event| event.kind == crate::measurement::model::TimelineEventKind::PlayerReady)
        .expect("缺少 PlayerReady 事件");
    let detail = player_ready.detail.as_deref().unwrap_or_default();
    assert!(detail.contains("width_source=rvfc"), "detail={detail}");
    let declared_sample = sample(&outcome, "video.declared_bitrate_bytes_per_second");
    match declared_sample.status {
        SampleStatus::Observed => {
            assert_eq!(
                declared_sample.value,
                Some((655_830.0_f64 / 8.0).round())
            );
            assert!(detail.contains("codec=avc1.42C01E"), "detail={detail}");
            assert!(detail.contains("codec_source=container_mp4"), "detail={detail}");
            assert!(
                detail.contains("declared_bitrate_source=container_btrt_max"),
                "detail={detail}"
            );
        }
        SampleStatus::Nullable => {
            assert_eq!(
                declared_sample.reason.as_ref().map(|reason| reason.code),
                Some(ReasonCode::NoObservation)
            );
            assert!(detail.contains("declared_bitrate_source=none"), "detail={detail}");
        }
        other => panic!("未预期的声明码率状态: {other:?}"),
    }
    let artifact = outcome
        .artifacts
        .iter()
        .find(|artifact| artifact.kind == ArtifactKind::RequestSummary)
        .expect("缺少请求摘要产物");
    let rows = artifact.requests.as_ref().expect("请求摘要缺少记录");
    assert!(rows.iter().any(|row| row.resource_type.starts_with("media_payload:primary")));
    assert!(rows.iter().any(|row| row.resource_type.starts_with("media_payload:ad")));
    let _ = capture.shutdown().await;
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocked_autoplay_is_reported_without_muted_fallback() {
    let fixture = FixtureServer::start().await;
    let media_url = format!("{}/media/ad.mp4?page=blocked", fixture.url);
    let page = PageServer::start(blocked_page(&media_url)).await;
    let capture = launch_capture(capture_config(
        Some("document-user-activation-required"),
        false,
        Duration::from_secs(2),
        Duration::from_secs(2),
    ))
    .await;
    let policy = mode_policy(TaskType::Video, Mode::Quick).clone();
    let outcome = capture
        .capture(&page.url, &policy, CancellationToken::new())
        .await;
    validate(&outcome, &policy, Mode::Quick);
    assert_eq!(outcome.validity, Validity::Valid);
    let playback = outcome.playback.as_ref().expect("缺少播放状态");
    assert_eq!(playback.state, PlaybackState::Blocked);
    assert!(!playback.play_success);
    assert_eq!(playback.startup_evidence, None);
    assert_eq!(
        outcome.error.as_ref().map(|error| error.code.as_str()),
        Some("autoplay_blocked")
    );
    let startup = sample(&outcome, "video.startup_ms");
    assert_eq!(startup.status, SampleStatus::Blocked);
    assert_eq!(
        startup.reason.as_ref().map(|reason| reason.code),
        Some(ReasonCode::AutoplayBlocked)
    );
    assert_eq!(sample(&outcome, "video.http_status").status, SampleStatus::Observed);
    assert!(
        observed(&outcome, "video.media_payload_bytes") > 0.0,
        "自动播放被阻止前仍可能预下载媒体"
    );
    assert!(outcome
        .events
        .iter()
        .any(|event| event.kind == crate::measurement::model::TimelineEventKind::AccessBlock));
    let _ = capture.shutdown().await;
    drop(page);
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_mp4_capture_reconciles_experiment_dimensions_codec_and_declared_bitrate() {
    let server = ExperimentsServer::start().await;
    let capture = launch_capture(capture_config(
        None,
        true,
        Duration::from_secs(10),
        Duration::from_secs(3),
    ))
    .await;
    let policy = mode_policy(TaskType::Video, Mode::Full).clone();
    let outcome = capture
        .capture(
            &format!("{}/page/direct?v=reconcile-direct", server.url),
            &policy,
            CancellationToken::new(),
        )
        .await;
    validate(&outcome, &policy, Mode::Full);
    assert_eq!(outcome.validity, Validity::Valid);
    let experiment = experiment_scenario("direct");
    let metrics = &experiment["primaryMetrics"]["metrics"];
    assert_eq!(
        observed(&outcome, "video.media_payload_bytes"),
        metrics["video.media_payload_bytes"].as_f64().unwrap()
    );
    assert_eq!(
        observed(&outcome, "video.segment_count"),
        metrics["video.segment_count"].as_f64().unwrap()
    );
    assert_eq!(
        observed(&outcome, "video.width_px"),
        experiment["primaryMetrics"]["video_width"].as_f64().unwrap()
    );
    assert_eq!(
        observed(&outcome, "video.height_px"),
        experiment["primaryMetrics"]["video_height"].as_f64().unwrap()
    );
    assert_eq!(observed(&outcome, "video.width_px"), 640.0);
    assert_eq!(observed(&outcome, "video.height_px"), 360.0);
    assert_eq!(
        observed(&outcome, "video.declared_bitrate_bytes_per_second"),
        (1_207_950.0_f64 / 8.0).round()
    );
    let player_ready = outcome
        .events
        .iter()
        .find(|event| event.kind == crate::measurement::model::TimelineEventKind::PlayerReady)
        .expect("缺少 PlayerReady 事件");
    let detail = player_ready.detail.as_deref().unwrap_or_default();
    assert!(detail.contains("width_source=rvfc"), "detail={detail}");
    assert!(detail.contains("codec=avc1.42C01E"), "detail={detail}");
    assert!(detail.contains("codec_source=container_mp4"), "detail={detail}");
    assert!(
        detail.contains("declared_bitrate_source=container_btrt_avg"),
        "detail={detail}"
    );
    let _ = capture.shutdown().await;
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mse_capture_reconciles_experiment_evidence_and_keeps_segment_accounting() {
    let server = ExperimentsServer::start().await;
    let capture = launch_capture(capture_config(
        None,
        true,
        Duration::from_secs(15),
        Duration::from_secs(3),
    ))
    .await;
    let mut policy = mode_policy(TaskType::Video, Mode::Full).clone();
    policy.window.effective_play_ms = Some(3000);
    let outcome = capture
        .capture(
            &format!("{}/page/mse?v=reconcile-mse", server.url),
            &policy,
            CancellationToken::new(),
        )
        .await;
    validate(&outcome, &policy, Mode::Full);
    assert_eq!(outcome.validity, Validity::Valid);
    let experiment = experiment_scenario("mse");
    let metrics = &experiment["primaryMetrics"]["metrics"];
    for metric_id in [
        "video.media_payload_bytes",
        "video.manifest_bytes",
        "video.segment_count",
    ] {
        assert_eq!(
            observed(&outcome, metric_id),
            metrics[metric_id].as_f64().unwrap(),
            "{metric_id}"
        );
    }
    let duration_ms = observed(&outcome, "video.duration_ms");
    let expected_duration = metrics["video.duration_ms"].as_f64().unwrap();
    assert!(
        (duration_ms - expected_duration).abs() <= 100.0,
        "duration_ms={duration_ms} expected={expected_duration}"
    );
    assert_eq!(
        observed(&outcome, "video.width_px"),
        experiment["primaryMetrics"]["video_width"].as_f64().unwrap()
    );
    assert_eq!(
        observed(&outcome, "video.height_px"),
        experiment["primaryMetrics"]["video_height"].as_f64().unwrap()
    );
    assert_eq!(
        observed(&outcome, "video.declared_bitrate_bytes_per_second"),
        (800_000.0_f64 / 8.0).round()
    );
    let player_ready = outcome
        .events
        .iter()
        .find(|event| event.kind == crate::measurement::model::TimelineEventKind::PlayerReady)
        .expect("缺少 PlayerReady 事件");
    let detail = player_ready.detail.as_deref().unwrap_or_default();
    assert!(detail.contains("width_source=rvfc"), "detail={detail}");
    assert!(detail.contains("codec=avc1.42C01E"), "detail={detail}");
    assert!(detail.contains("codec_source=container_mp4"), "detail={detail}");
    assert!(detail.contains("mse_codec=avc1.42E01E"), "detail={detail}");
    assert!(
        detail.contains("declared_bitrate_source=container_btrt_avg"),
        "detail={detail}"
    );
    let _ = capture.shutdown().await;
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn page_without_video_reports_not_started_and_window_closed() {
    let fixture = FixtureServer::start().await;
    let capture = launch_capture(capture_config(
        None,
        true,
        Duration::from_secs(2),
        Duration::from_millis(500),
    ))
    .await;
    let policy = mode_policy(TaskType::Video, Mode::Quick).clone();
    let outcome = capture
        .capture(
            &format!("{}/site/standard.html", fixture.url),
            &policy,
            CancellationToken::new(),
        )
        .await;
    validate(&outcome, &policy, Mode::Quick);
    assert_eq!(outcome.validity, Validity::Valid);
    let playback = outcome.playback.as_ref().expect("缺少播放状态");
    assert_eq!(playback.state, PlaybackState::NotStarted);
    assert!(!playback.play_success);
    assert!(outcome.error.is_none());
    for metric in &policy.metric_ids {
        let sample = sample(&outcome, metric);
        assert_eq!(sample.status, SampleStatus::NotCollected, "{metric}");
    }
    assert!(outcome
        .events
        .iter()
        .any(|event| event.kind == crate::measurement::model::TimelineEventKind::CollectTimeout));
    let artifact = outcome
        .artifacts
        .iter()
        .find(|artifact| artifact.kind == ArtifactKind::RequestSummary)
        .expect("缺少请求摘要产物");
    let rows = artifact.requests.as_ref().expect("请求摘要缺少记录");
    assert!(!rows.is_empty());
    assert!(rows
        .iter()
        .all(|row| row.resource_type.starts_with("non_media") || row.resource_type == "unknown"));
    let _ = capture.shutdown().await;
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn platform_hints_click_play_button_and_prefer_main() {
    let fixture = FixtureServer::start().await;
    let capture = launch_capture(capture_config(
        None,
        true,
        Duration::from_secs(10),
        Duration::from_secs(2),
    ))
    .await;
    let hints = VideoCaptureHints {
        platform_key: "fixture".into(),
        play_button_selectors: vec!["#play-feature".into()],
        main_selectors: vec!["#feature".into()],
        ad_selectors: vec!["#ad".into()],
        pre_roll_timeout_ms: Some(5000),
        ..VideoCaptureHints::default()
    };
    let policy = mode_policy(TaskType::Video, Mode::Quick).clone();
    let outcome = capture
        .capture_with_hints(
            &format!("{}/video/feed.html", fixture.url),
            &policy,
            &hints,
            CancellationToken::new(),
        )
        .await;
    validate(&outcome, &policy, Mode::Quick);
    assert_eq!(outcome.validity, Validity::Valid);
    let playback = outcome.playback.as_ref().expect("缺少播放状态");
    assert_eq!(playback.state, PlaybackState::Played);
    assert!(playback.play_success);
    assert_eq!(playback.startup_evidence, Some(StartupEvidence::Rvfc));
    let player_ready = outcome
        .events
        .iter()
        .find(|event| event.kind == crate::measurement::model::TimelineEventKind::PlayerReady)
        .expect("缺少 PlayerReady 事件");
    let detail = player_ready.detail.as_deref().unwrap_or_default();
    assert!(detail.contains("primary=feature"), "detail={detail}");
    assert!(detail.contains("excluded=[ad:ad_marked]"), "detail={detail}");
    assert_startup(&outcome);
    let media = observed(&outcome, "video.media_payload_bytes");
    let feature_bytes = media_bytes(&fixture.url, "feature").await;
    assert!(media > 0.0);
    let artifact = outcome
        .artifacts
        .iter()
        .find(|artifact| artifact.kind == ArtifactKind::RequestSummary)
        .expect("缺少请求摘要产物");
    let rows = artifact.requests.as_ref().expect("请求摘要缺少记录");
    assert!(rows.iter().any(|row| row.resource_type.starts_with("media_payload:primary")));
    assert!(rows.iter().any(|row| row.resource_type.starts_with("media_payload:ad")));
    assert!(rows
        .iter()
        .filter(|row| row.resource_type.starts_with("media_payload:primary"))
        .filter_map(|row| row.bytes)
        .all(|bytes| bytes <= feature_bytes as u64 + 1));
    let _ = capture.shutdown().await;
    fixture.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn login_gate_blocks_capture_with_auth_required() {
    let page = PageServer::start(login_page()).await;
    let capture = launch_capture(capture_config(
        None,
        true,
        Duration::from_secs(3),
        Duration::from_millis(300),
    ))
    .await;
    let hints = VideoCaptureHints {
        platform_key: "fixture".into(),
        login_text_patterns: vec!["请登录".into()],
        ..VideoCaptureHints::default()
    };
    let policy = mode_policy(TaskType::Video, Mode::Quick).clone();
    let outcome = capture
        .capture_with_hints(&page.url, &policy, &hints, CancellationToken::new())
        .await;
    validate(&outcome, &policy, Mode::Quick);
    assert_eq!(outcome.validity, Validity::Valid);
    let playback = outcome.playback.as_ref().expect("缺少播放状态");
    assert_eq!(playback.state, PlaybackState::Blocked);
    assert!(!playback.play_success);
    assert_eq!(
        outcome.error.as_ref().map(|error| error.code.as_str()),
        Some("auth_required")
    );
    let startup = sample(&outcome, "video.startup_ms");
    assert_eq!(startup.status, SampleStatus::Blocked);
    assert_eq!(
        startup.reason.as_ref().map(|reason| reason.code),
        Some(ReasonCode::AuthRequired)
    );
    assert!(outcome
        .events
        .iter()
        .any(|event| event.kind == crate::measurement::model::TimelineEventKind::AccessBlock));
    let _ = capture.shutdown().await;
    drop(page);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blob_playback_is_not_counted_as_network_payload() {
    let fixture = FixtureServer::start().await;
    let page = PageServer::start(blob_page()).await;
    let capture = launch_capture(capture_config(
        None,
        true,
        Duration::from_secs(10),
        Duration::from_secs(3),
    ))
    .await;
    let policy = mode_policy(TaskType::Video, Mode::Quick).clone();
    let outcome = capture
        .capture(&page.url, &policy, CancellationToken::new())
        .await;
    validate(&outcome, &policy, Mode::Quick);
    assert_eq!(outcome.validity, Validity::Valid);
    let playback = outcome.playback.as_ref().expect("缺少播放状态");
    assert_eq!(playback.state, PlaybackState::Played);
    assert!(playback.play_success);
    let media = sample(&outcome, "video.media_payload_bytes");
    assert_eq!(media.status, SampleStatus::Nullable);
    assert_eq!(
        media.reason.as_ref().map(|reason| reason.code),
        Some(ReasonCode::BytesUnattributedBlob)
    );
    let ad_bytes = media_bytes(&fixture.url, "ad").await;
    let artifact = outcome
        .artifacts
        .iter()
        .find(|artifact| artifact.kind == ArtifactKind::RequestSummary)
        .expect("缺少请求摘要产物");
    let rows = artifact.requests.as_ref().expect("请求摘要缺少记录");
    assert!(rows.iter().any(|row| row.resource_type.starts_with("media_payload:primary")));
    assert!(rows
        .iter()
        .any(|row| row.resource_type.starts_with("blob_local") && row.bytes == Some(ad_bytes as u64)));
    assert!(rows.iter().any(|row| row.resource_type == "manifest"));
    assert!(rows.iter().any(|row| row.resource_type == "license"));
    let _ = capture.shutdown().await;
    drop(page);
    fixture.stop().await;
}
