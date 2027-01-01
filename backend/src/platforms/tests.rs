use std::path::PathBuf;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::{PlatformRegistry, GENERIC_PLATFORM_KEY, UNKNOWN_PLATFORM_KEY};
use crate::capture::browser::BrowserOptions;
use crate::capture::video::{VideoCapture, VideoCaptureConfig, VideoCaptureHints};
use crate::config::{
    AppConfig, BrowserConfig, DatabaseConfig, JwtConfig, LoggingConfig, ServerConfig,
    StorageConfig, TaskConfig, VideoBrowserConfig, VideoPlatformConfig,
};
use crate::measurement::catalog::mode_policy;
use crate::measurement::model::{Mode, PlaybackState, TaskType};

const LOGIN_PAGE: &str = r#"<!doctype html><html><head><meta charset="utf-8"><title>login-gate</title></head><body><main><p>登录 免费享高清视频 试看30秒</p></main><video width="640" height="360"></video></body></html>"#;
const VERIFY_PAGE: &str = r#"<!doctype html><html><head><meta charset="utf-8"><title>verify-gate</title></head><body><main><p>拖动滑块完成拼图</p></main><video width="640" height="360"></video></body></html>"#;

fn platform(name: &str, keywords: &[&str], detect_only: Option<bool>) -> VideoPlatformConfig {
    VideoPlatformConfig {
        name: name.to_string(),
        url_keywords: keywords.iter().map(|keyword| keyword.to_string()).collect(),
        detect_only,
    }
}

fn default_platforms() -> Vec<VideoPlatformConfig> {
    vec![
        platform("youtube", &["youtube.com", "youtu.be"], None),
        platform("bilibili", &["bilibili.com", "b23.tv"], None),
        platform("sohu", &["sohu.com"], None),
        platform("youku", &["youku.com", "tudou.com"], None),
        platform("mgtv", &["mgtv.com", "hunantv.com"], None),
        platform("pptv", &["pptv.com", "pps.tv"], None),
        platform("qq", &["v.qq.com", "video.qq.com"], None),
        platform("netflix", &["netflix.com"], Some(true)),
    ]
}

fn registry() -> PlatformRegistry {
    PlatformRegistry::from_platforms(&default_platforms())
}

fn assert_default_hints(hints: &VideoCaptureHints) {
    assert!(hints.play_button_selectors.is_empty());
    assert!(hints.main_selectors.is_empty());
    assert!(hints.ad_selectors.is_empty());
    assert!(hints.preview_selectors.is_empty());
    assert!(hints.ready_selectors.is_empty());
    assert!(hints.login_text_patterns.is_empty());
    assert!(hints.verify_text_patterns.is_empty());
    assert!(!hints.canvas_player);
    assert_eq!(hints.pre_roll_timeout_ms, None);
}

#[test]
fn experiment_urls_resolve_to_configured_platforms_and_profiles() {
    let registry = registry();
    let cases = [
        (
            "https://www.youtube.com/watch?v=aqz-KE-bpKQ",
            "youtube",
            false,
        ),
        (
            "https://www.bilibili.com/video/av115060127046689/",
            "bilibili",
            false,
        ),
        (
            "https://v.qq.com/x/cover/mzc00200dz1cimd/c4101itu1kj.html",
            "qq",
            false,
        ),
        (
            "https://v.youku.com/v_show/id_XNjUyMDA4NjkwMA==.html",
            "youku",
            false,
        ),
        ("https://www.mgtv.com/b/325153/4481541.html", "mgtv", false),
        (
            "https://tv.sohu.com/v/dXMvNDA2NTUwNjM2Lzc1ODU1NzY0MS5zaHRtbA==.html",
            "sohu",
            false,
        ),
        (
            "https://v.pptv.com/show/02lDwSmPicz2gHoY.html",
            "pptv",
            false,
        ),
        ("https://www.netflix.com/", "netflix", true),
    ];
    for (url, key, detect_only) in cases {
        assert_eq!(
            registry.platform_key_for(url),
            Some(key.to_string()),
            "{url}"
        );
        assert_eq!(registry.platform_key_or_unknown(url), key, "{url}");
        let hints = registry.hints_for(url);
        assert_eq!(hints.platform_key, key, "{url}");
        assert_eq!(hints.detect_only, detect_only, "{url}");
    }
}

#[test]
fn profile_hints_only_contain_observed_page_evidence() {
    let registry = registry();

    let bilibili = registry.hints_for("https://www.bilibili.com/video/av115060127046689/");
    assert_eq!(bilibili.main_selectors, vec![".bpx-player-video-wrap"]);
    assert_eq!(
        bilibili.play_button_selectors,
        vec![".bpx-player-ctrl-play"]
    );
    assert_eq!(bilibili.login_text_patterns, vec!["试看30秒"]);
    assert!(bilibili.verify_text_patterns.is_empty());

    let qq = registry.hints_for("https://v.qq.com/x/cover/mzc00200dz1cimd/c4101itu1kj.html");
    assert_eq!(qq.ad_selectors, vec![".txp-post-ad"]);
    assert!(qq.main_selectors.is_empty());
    assert!(qq.login_text_patterns.is_empty());

    let youku = registry.hints_for("https://v.youku.com/v_show/id_XNjUyMDA4NjkwMA==.html");
    assert_eq!(youku.ad_selectors, vec!["#youku-advertise"]);
    assert_eq!(youku.login_text_patterns, vec!["由于安全原因"]);
    assert!(youku.main_selectors.is_empty());

    let mgtv = registry.hints_for("https://www.mgtv.com/b/325153/4481541.html");
    assert_eq!(mgtv.ad_selectors, vec!["mango-ad-layer"]);
    assert!(mgtv.main_selectors.is_empty());

    let sohu =
        registry.hints_for("https://tv.sohu.com/v/dXMvNDA2NTUwNjM2Lzc1ODU1NzY0MS5zaHRtbA==.html");
    assert_eq!(sohu.verify_text_patterns, vec!["拖动滑块完成拼图"]);
    assert!(sohu.login_text_patterns.is_empty());

    let pptv = registry.hints_for("https://v.pptv.com/show/02lDwSmPicz2gHoY.html");
    assert_eq!(pptv.main_selectors, vec!["#pplive-player"]);

    let youtube = registry.hints_for("https://www.youtube.com/watch?v=aqz-KE-bpKQ");
    assert_default_hints(&youtube);
    let netflix = registry.hints_for("https://www.netflix.com/");
    assert_default_hints(&netflix);

    for hints in [bilibili, qq, youku, mgtv, sohu, pptv, youtube, netflix] {
        assert!(!hints
            .login_text_patterns
            .iter()
            .any(|pattern| pattern == "登录"));
        assert!(!hints
            .login_text_patterns
            .iter()
            .any(|pattern| pattern == "注册"));
        assert!(!hints
            .verify_text_patterns
            .iter()
            .any(|pattern| pattern == "验证"));
        assert!(!hints
            .login_text_patterns
            .iter()
            .any(|pattern| pattern == "广告"));
    }
}

#[test]
fn custom_platforms_use_normalized_keys_and_default_hints() {
    let registry = PlatformRegistry::from_platforms(&[platform(
        "  Acme Video ",
        &["Video.Example.ORG"],
        Some(true),
    )]);
    let url = "https://VIDEO.example.org/watch/1";
    assert_eq!(
        registry.platform_key_for(url),
        Some("acme video".to_string())
    );
    let hints = registry.hints_for(url);
    assert_eq!(hints.platform_key, "acme video");
    assert!(hints.detect_only);
    assert_default_hints(&hints);
    assert_eq!(
        registry.platform_key_for("https://example.org/watch/1"),
        None
    );
}

#[test]
fn duplicate_empty_and_reserved_platform_names_are_ignored() {
    let registry = PlatformRegistry::from_platforms(&[
        platform(" ", &["empty.example"], None),
        platform("unknown", &["reserved.example"], Some(true)),
        platform("Video", &["first.example"], Some(false)),
        platform(" video ", &["second.example"], Some(true)),
    ]);

    let first = registry.hints_for("https://first.example/watch");
    assert_eq!(first.platform_key, "video");
    assert!(!first.detect_only);
    assert_eq!(
        registry.platform_key_for("https://first.example/watch"),
        Some("video".to_string())
    );
    assert_eq!(
        registry.platform_key_for("https://second.example/watch"),
        None
    );
    assert_eq!(
        registry.platform_key_for("https://reserved.example/watch"),
        None
    );
    assert_eq!(
        registry.platform_key_for("https://empty.example/watch"),
        None
    );
    assert_eq!(
        registry
            .hints_for("https://second.example/watch")
            .platform_key,
        UNKNOWN_PLATFORM_KEY
    );
}

#[test]
fn generic_direct_media_and_unknown_platforms_are_separate() {
    let registry = PlatformRegistry::from_platforms(&[]);
    let generic_urls = [
        "https://interactive-examples.mdn.mozilla.net/media/cc0-videos/flower.mp4",
        "https://test-streams.mux.dev/x36xhzz/x36xhzz.m3u8",
        "https://dash.akamaized.net/akamai/bbb_30fps/bbb_30fps.mpd",
        "https://example.com/video.MP4?token=1",
    ];
    for url in generic_urls {
        assert_eq!(
            registry.platform_key_for(url),
            Some(GENERIC_PLATFORM_KEY.to_string()),
            "{url}"
        );
        assert_eq!(registry.platform_key_or_unknown(url), GENERIC_PLATFORM_KEY);
        let hints = registry.hints_for(url);
        assert_eq!(hints.platform_key, GENERIC_PLATFORM_KEY);
        assert!(!hints.detect_only);
        assert_default_hints(&hints);
    }

    for url in [
        "https://example.com/watch",
        "https://example.com/video.html",
        "ftp://example.com/video.mp4",
    ] {
        assert_eq!(registry.platform_key_for(url), None, "{url}");
        assert_eq!(registry.platform_key_or_unknown(url), UNKNOWN_PLATFORM_KEY);
        let hints = registry.hints_for(url);
        assert_eq!(hints.platform_key, UNKNOWN_PLATFORM_KEY);
        assert!(!hints.detect_only);
        assert_default_hints(&hints);
    }

    let configured =
        PlatformRegistry::from_platforms(&[platform("media", &["media.example.com"], Some(false))]);
    assert_eq!(
        configured.platform_key_for("https://media.example.com/clip.mp4"),
        Some("media".to_string())
    );
}

#[test]
fn detect_only_is_passed_through() {
    let registry = PlatformRegistry::from_platforms(&[
        platform("netflix", &["netflix.com"], Some(false)),
        platform("youtube", &["youtube.com"], Some(true)),
        platform("custom", &["custom.example"], Some(true)),
    ]);
    assert!(!registry.hints_for("https://www.netflix.com/").detect_only);
    assert!(
        registry
            .hints_for("https://www.youtube.com/watch?v=x")
            .detect_only
    );
    assert!(
        registry
            .hints_for("https://custom.example/watch")
            .detect_only
    );
    assert!(
        !registry
            .hints_for("https://example.com/video.mp4")
            .detect_only
    );
    assert!(!registry.hints_for("https://example.com/watch").detect_only);
}

#[test]
fn app_config_constructor_uses_video_platforms() {
    let config = AppConfig {
        server: ServerConfig {
            host: "127.0.0.1".to_string(),
            port: 0,
            trusted_proxies: Vec::new(),
        },
        database: DatabaseConfig {
            path: ":memory:".to_string(),
        },
        logging: LoggingConfig {
            level: "info".to_string(),
            file_dir: ".".to_string(),
            format: "console".to_string(),
            console: false,
            file: false,
        },
        browser: BrowserConfig {
            path: "/bin/true".to_string(),
            headless: true,
        },
        task: TaskConfig {
            concurrency: 1,
            timeout_seconds: 30,
            allow_private_targets: true,
        },
        storage: StorageConfig {
            screenshot_dir: ".".to_string(),
            excel_dir: ".".to_string(),
            secure_dir: ".".to_string(),
        },
        jwt: JwtConfig {
            secret: "x".repeat(32),
            expiration_hours: 1,
        },
        video_platforms: vec![
            platform("  BiliBili ", &["bilibili.com"], None),
            platform("Custom", &["custom.example"], Some(true)),
        ],
        video_browser: VideoBrowserConfig {
            path: "/bin/true".to_string(),
            headless: true,
            user_data_dir: None,
        },
    };
    let registry = PlatformRegistry::from_app_config(&config);
    assert_eq!(
        registry.platform_key_for("https://www.bilibili.com/video/av1/"),
        Some("bilibili".to_string())
    );
    assert_eq!(
        registry
            .hints_for("https://www.bilibili.com/video/av1/")
            .main_selectors,
        vec![".bpx-player-video-wrap"]
    );
    let custom = registry.hints_for("https://custom.example/watch");
    assert_eq!(custom.platform_key, "custom");
    assert!(custom.detect_only);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn login_and_verify_hints_block_capture_in_real_chrome() {
    let server = TestServer::start().await;
    let capture = launch_capture().await;
    let policy = mode_policy(TaskType::Video, Mode::Quick).clone();
    let registry = registry();

    let bilibili = registry.hints_for("https://www.bilibili.com/video/av115060127046689/");
    let login = capture
        .capture_with_hints(
            &format!("{}/login", server.base),
            &policy,
            &bilibili,
            CancellationToken::new(),
        )
        .await;
    assert_eq!(
        login.playback.as_ref().map(|playback| playback.state),
        Some(PlaybackState::Blocked)
    );
    assert_eq!(
        login.error.as_ref().map(|error| error.code.as_str()),
        Some("auth_required")
    );

    let sohu =
        registry.hints_for("https://tv.sohu.com/v/dXMvNDA2NTUwNjM2Lzc1ODU1NzY0MS5zaHRtbA==.html");
    let verify = capture
        .capture_with_hints(
            &format!("{}/verify", server.base),
            &policy,
            &sohu,
            CancellationToken::new(),
        )
        .await;
    assert_eq!(
        verify.playback.as_ref().map(|playback| playback.state),
        Some(PlaybackState::Blocked)
    );
    assert_eq!(
        verify.error.as_ref().map(|error| error.code.as_str()),
        Some("verification_required")
    );

    let _ = capture.shutdown().await;
    server.stop().await;
}

fn chrome_path() -> PathBuf {
    std::env::var("NETPULSE_CHROME_PATH")
        .or_else(|_| std::env::var("CHROME_PATH"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/home/fjgt/.local/bin/google-chrome"))
}

async fn launch_capture() -> VideoCapture {
    let executable = chrome_path();
    assert!(
        executable.exists(),
        "Chrome 可执行文件不存在: {}",
        executable.display()
    );
    let mut config = VideoCaptureConfig::new();
    config.media_wait = Duration::from_millis(300);
    config.first_frame_timeout = Duration::from_secs(3);
    let options = BrowserOptions::new(executable).with_extra_arg("--no-proxy-server");
    VideoCapture::launch(options, config)
        .await
        .expect("启动视频采集浏览器失败")
}

struct TestServer {
    base: String,
    task: JoinHandle<()>,
}

impl TestServer {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("绑定测试页面端口失败");
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buffer = [0u8; 4096];
                    let read = stream.read(&mut buffer).await.unwrap_or(0);
                    let request = String::from_utf8_lossy(&buffer[..read]);
                    let path = request
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let (status, body) = match path {
                        "/login" => ("200 OK", LOGIN_PAGE),
                        "/verify" => ("200 OK", VERIFY_PAGE),
                        _ => ("404 Not Found", "not found"),
                    };
                    let response = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.write_all(body.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        Self {
            base: format!("http://127.0.0.1:{port}"),
            task,
        }
    }

    async fn stop(self) {
        self.task.abort();
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}
