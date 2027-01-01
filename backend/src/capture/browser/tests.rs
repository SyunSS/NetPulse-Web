use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::process::profile_processes;
use super::{BrowserError, BrowserHost, BrowserOptions, CdpEvent};

fn chrome_path() -> PathBuf {
    std::env::var("NETPULSE_CHROME_PATH")
        .or_else(|_| std::env::var("CHROME_PATH"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/home/fjgt/.local/bin/google-chrome"))
}

async fn launch_host(user_data_dir: Option<PathBuf>) -> BrowserHost {
    let executable = chrome_path();
    assert!(
        executable.exists(),
        "Chrome 可执行文件不存在: {}",
        executable.display()
    );
    let mut options = BrowserOptions::new(executable).with_extra_arg("--no-proxy-server");
    options.user_data_dir = user_data_dir;
    BrowserHost::launch(options)
        .await
        .expect("启动真实 Chrome 失败")
}

struct Fixture {
    port: u16,
    task: JoinHandle<()>,
}

impl Fixture {
    async fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("绑定 fixture 端口失败");
        let port = listener.local_addr().unwrap().port();
        let listeners = [
            listener,
            TcpListener::bind(("127.0.0.2", port)).await.unwrap(),
            TcpListener::bind(("127.0.0.3", port)).await.unwrap(),
        ];
        let task = tokio::spawn(async move {
            futures::future::join_all(listeners.into_iter().map(|listener| async move {
                while let Ok((stream, _)) = listener.accept().await {
                    tokio::spawn(async move {
                        handle_connection(stream, port).await;
                    });
                }
            }))
            .await;
        });
        Self { port, task }
    }

    fn url(&self, host: &str, path: &str) -> String {
        format!("http://{host}:{}{}", self.port, path)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn handle_connection(mut stream: TcpStream, port: u16) {
    let mut buffer = vec![0u8; 8192];
    let Ok(read) = stream.read(&mut buffer).await else {
        return;
    };
    let request = String::from_utf8_lossy(&buffer[..read]);
    let path = request
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("/");
    let path = path.split('?').next().unwrap_or("/");
    match path {
        "/basic" => {
            let body = "<script>document.documentElement.dataset.npProbe = String(globalThis.__npProbe ?? 'missing'); console.log('np-console', document.documentElement.dataset.npProbe); fetch('/api/beacon'); setTimeout(() => { throw new Error('np-uncaught'); }, 50);</script><div>basic</div>";
            respond(
                &mut stream,
                "200 OK",
                "text/html; charset=utf-8",
                &page("basic", body),
            )
            .await;
        }
        "/plain" => {
            respond(
                &mut stream,
                "200 OK",
                "text/html; charset=utf-8",
                &page("plain", "<div>plain</div>"),
            )
            .await;
        }
        "/visible" => {
            let body = "<script>window.__npRaf = 0; function tick() { window.__npRaf++; requestAnimationFrame(tick); } requestAnimationFrame(tick);</script><div>visible</div>";
            respond(
                &mut stream,
                "200 OK",
                "text/html; charset=utf-8",
                &page("visible", body),
            )
            .await;
        }
        "/host" => {
            let body = format!("<iframe src=\"http://127.0.0.2:{port}/ooframe\"></iframe>");
            respond(
                &mut stream,
                "200 OK",
                "text/html; charset=utf-8",
                &page("host", &body),
            )
            .await;
        }
        "/ooframe" => {
            let body = format!(
                "<script>document.documentElement.dataset.npProbe = String(globalThis.__npProbe ?? 'missing'); console.log('np-oopif', document.documentElement.dataset.npProbe); fetch('/oopif-data.json');</script><iframe src=\"http://127.0.0.3:{port}/inner-frame\"></iframe><div>ooframe</div>"
            );
            respond(
                &mut stream,
                "200 OK",
                "text/html; charset=utf-8",
                &page("ooframe", &body),
            )
            .await;
        }
        "/inner-frame" => {
            let body = "<script>document.documentElement.dataset.npProbe = String(globalThis.__npProbe ?? 'missing'); fetch('/inner-data.json');</script><div>inner</div>";
            respond(
                &mut stream,
                "200 OK",
                "text/html; charset=utf-8",
                &page("inner", body),
            )
            .await;
        }
        "/slow" => {
            tokio::time::sleep(Duration::from_secs(8)).await;
            respond(
                &mut stream,
                "200 OK",
                "text/html; charset=utf-8",
                &page("slow", "<div>slow</div>"),
            )
            .await;
        }
        "/api/beacon" | "/oopif-data.json" | "/inner-data.json" => {
            let body = format!("{{\"route\":\"{path}\"}}");
            respond(&mut stream, "200 OK", "application/json", &body).await;
        }
        _ => respond(&mut stream, "404 Not Found", "text/plain", "not found").await,
    }
}

fn page(title: &str, body: &str) -> String {
    format!("<!doctype html><html><head><meta charset=\"utf-8\"><title>{title}</title></head><body>{body}</body></html>")
}

async fn respond(stream: &mut TcpStream, status: &str, content_type: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

struct EventLog {
    receiver: broadcast::Receiver<CdpEvent>,
    buffered: Vec<CdpEvent>,
}

impl EventLog {
    fn new(host: &BrowserHost) -> Self {
        Self {
            receiver: host.subscribe_events(),
            buffered: Vec::new(),
        }
    }

    async fn wait<F>(&mut self, label: &str, timeout: Duration, predicate: F) -> CdpEvent
    where
        F: Fn(&CdpEvent) -> bool,
    {
        if let Some(index) = self.buffered.iter().position(|event| predicate(event)) {
            return self.buffered.remove(index);
        }
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                panic!("等待事件超时: {label}");
            }
            match tokio::time::timeout(remaining, self.receiver.recv()).await {
                Ok(Ok(event)) => {
                    if predicate(&event) {
                        return event;
                    }
                    self.buffered.push(event);
                }
                Ok(Err(broadcast::error::RecvError::Lagged(skipped))) => {
                    eprintln!("事件接收滞后，丢弃 {skipped} 条");
                }
                Ok(Err(broadcast::error::RecvError::Closed)) => {
                    panic!("事件通道已关闭: {label}");
                }
                Err(_) => panic!("等待事件超时: {label}"),
            }
        }
    }
}

async fn read_scope(page: &super::Page) -> (Option<String>, String) {
    let response = page
        .evaluate("({ localStorage: localStorage.getItem('npScope'), cookie: document.cookie })")
        .await
        .unwrap();
    (
        response
            .get("localStorage")
            .and_then(Value::as_str)
            .map(str::to_string),
        response
            .get("cookie")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    )
}

async fn evaluate_in_session(host: &BrowserHost, session_id: &str, expression: &str) -> Value {
    let response = host
        .call(
            Some(session_id),
            "Runtime.evaluate",
            json!({ "expression": expression, "returnByValue": true, "awaitPromise": true }),
        )
        .await
        .expect("Runtime.evaluate 失败");
    response
        .get("result")
        .and_then(|result| result.get("value"))
        .cloned()
        .unwrap_or(Value::Null)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn isolated_contexts_and_pre_navigation_injection() {
    let fixture = Fixture::start().await;
    let host = launch_host(None).await;
    let tag = "rust-probe";
    host.add_init_script(&format!("globalThis.__npProbe = '{tag}';"))
        .await
        .unwrap();

    let context_a = host.create_context().await.unwrap();
    let context_b = host.create_context().await.unwrap();
    assert_ne!(context_a.id(), context_b.id());

    let page_a1 = context_a.create_page().await.unwrap();
    assert_eq!(page_a1.browser_context_id(), context_a.id());
    let mut log = EventLog::new(&host);
    page_a1
        .navigate(&fixture.url("127.0.0.1", "/basic"))
        .await
        .unwrap();
    log.wait("Page.loadEventFired", Duration::from_secs(10), |event| {
        event.method == "Page.loadEventFired"
            && event.session_id.as_deref() == Some(page_a1.session_id())
    })
    .await;
    let injected = page_a1
        .evaluate("document.documentElement.dataset.npProbe")
        .await
        .unwrap();
    assert_eq!(injected.as_str(), Some(tag));

    let console_event = log
        .wait(
            "Runtime.consoleAPICalled",
            Duration::from_secs(5),
            |event| {
                event.method == "Runtime.consoleAPICalled"
                    && event
                        .params
                        .get("args")
                        .and_then(Value::as_array)
                        .map(|args| {
                            args.iter().any(|arg| {
                                arg.get("value").and_then(Value::as_str) == Some("np-console")
                            })
                        })
                        .unwrap_or(false)
            },
        )
        .await;
    assert_eq!(
        console_event.target_id.as_deref(),
        Some(page_a1.target_id())
    );
    assert_eq!(console_event.target_type.as_deref(), Some("page"));
    log.wait("Runtime.exceptionThrown", Duration::from_secs(5), |event| {
        event.method == "Runtime.exceptionThrown"
            && event.session_id.as_deref() == Some(page_a1.session_id())
    })
    .await;
    log.wait(
        "Network.requestWillBeSent",
        Duration::from_secs(5),
        |event| {
            event.method == "Network.requestWillBeSent"
                && event
                    .params
                    .get("request")
                    .and_then(|request| request.get("url"))
                    .and_then(Value::as_str)
                    .map(|url| url.ends_with("/api/beacon"))
                    .unwrap_or(false)
        },
    )
    .await;

    page_a1
        .evaluate(
            "localStorage.setItem('npScope', 'A'); document.cookie = 'npScope=A; path=/'; 'ok'",
        )
        .await
        .unwrap();
    let page_a2 = context_a.create_page().await.unwrap();
    page_a2
        .navigate(&fixture.url("127.0.0.1", "/plain"))
        .await
        .unwrap();
    log.wait("Page.loadEventFired", Duration::from_secs(10), |event| {
        event.method == "Page.loadEventFired"
            && event.session_id.as_deref() == Some(page_a2.session_id())
    })
    .await;
    let page_b = context_b.create_page().await.unwrap();
    page_b
        .navigate(&fixture.url("127.0.0.1", "/plain"))
        .await
        .unwrap();
    log.wait("Page.loadEventFired", Duration::from_secs(10), |event| {
        event.method == "Page.loadEventFired"
            && event.session_id.as_deref() == Some(page_b.session_id())
    })
    .await;

    let shared = read_scope(&page_a2).await;
    assert_eq!(shared.0.as_deref(), Some("A"));
    assert!(shared.1.contains("npScope=A"));
    let isolated = read_scope(&page_b).await;
    assert_eq!(isolated.0, None);
    assert!(!isolated.1.contains("npScope=A"));

    page_b
        .evaluate(
            "localStorage.setItem('npScope', 'B'); document.cookie = 'npScope=B; path=/'; 'ok'",
        )
        .await
        .unwrap();
    let after_write_a = read_scope(&page_a2).await;
    let after_write_b = read_scope(&page_b).await;
    assert_eq!(after_write_a.0.as_deref(), Some("A"));
    assert_eq!(after_write_b.0.as_deref(), Some("B"));

    context_b.dispose().await.unwrap();
    assert!(page_b.evaluate("1 + 1").await.is_err());
    assert_eq!(page_a2.evaluate("1 + 1").await.unwrap().as_i64(), Some(2));
    context_a.dispose().await.unwrap();
    assert!(page_a1.evaluate("1 + 1").await.is_err());
    assert!(host.version().await.unwrap().contains("Chrome"));

    let profile_dir = host.profile_dir();
    host.shutdown().await.unwrap();
    host.wait_closed().await;
    assert!(host.is_closed());
    assert!(!profile_dir.exists(), "临时 profile 应被删除");
    assert!(profile_processes(&profile_dir).is_empty());
    assert!(host
        .call(None, "Browser.getVersion", json!({}))
        .await
        .is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_pages_are_visible_and_animate() {
    let fixture = Fixture::start().await;
    let host = launch_host(None).await;
    let context_a = host.create_context().await.unwrap();
    let context_b = host.create_context().await.unwrap();
    let mut pages = Vec::new();
    for _ in 0..3 {
        pages.push(context_a.create_page().await.unwrap());
    }
    for _ in 0..3 {
        pages.push(context_b.create_page_in_window().await.unwrap());
    }
    let targets = host
        .call(None, "Target.getTargets", json!({}))
        .await
        .unwrap();
    let own_pages = targets["targetInfos"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|target| {
            let context_id = target["browserContextId"].as_str();
            context_id == Some(context_a.id()) || context_id == Some(context_b.id())
        })
        .count();
    assert_eq!(own_pages, 6);
    let mut log = EventLog::new(&host);
    let url = fixture.url("127.0.0.1", "/visible");
    let navigations = pages.iter().map(|page| {
        let page = page.clone();
        let url = url.clone();
        async move { page.navigate(&url).await }
    });
    futures::future::try_join_all(navigations).await.unwrap();
    for page in &pages {
        log.wait("Page.loadEventFired", Duration::from_secs(10), |event| {
            event.method == "Page.loadEventFired"
                && event.session_id.as_deref() == Some(page.session_id())
        })
        .await;
    }
    for page in &pages {
        page.call("Page.bringToFront", json!({})).await.unwrap();
    }
    tokio::time::sleep(Duration::from_millis(1200)).await;
    for (index, page) in pages.iter().enumerate() {
        assert_eq!(
            page.visibility_state().await.unwrap(),
            "visible",
            "page {index} visibilityState"
        );
        let value = page
            .evaluate("({ raf: window.__npRaf, focused: document.hasFocus() })")
            .await
            .unwrap();
        let raf = value["raf"].as_u64().unwrap_or(0);
        assert!(raf >= 10, "page {index} raf={raf}");
        assert_eq!(value["focused"].as_bool(), Some(true), "page {index} focus");
    }
    context_a.dispose().await.unwrap();
    context_b.dispose().await.unwrap();
    let context_c = host.create_context().await.unwrap();
    let page_after = context_c.create_page().await.unwrap();
    page_after.navigate(&url).await.unwrap();
    log.wait("Page.loadEventFired", Duration::from_secs(10), |event| {
        event.method == "Page.loadEventFired"
            && event.session_id.as_deref() == Some(page_after.session_id())
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(page_after.visibility_state().await.unwrap(), "visible");
    let raf = page_after
        .evaluate("window.__npRaf")
        .await
        .unwrap()
        .as_u64()
        .unwrap_or(0);
    assert!(raf >= 1, "page_after raf={raf}");
    context_c.dispose().await.unwrap();
    host.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oopif_auto_attach_and_session_calls() {
    let fixture = Fixture::start().await;
    let host = launch_host(None).await;
    let tag = "rust-oopif-probe";
    let context = host.create_context().await.unwrap();
    let page = context.create_page().await.unwrap();
    page.add_init_script(&format!(
        "globalThis.__npProbe = '{tag}'; if (globalThis.npEmit) npEmit('probe');"
    ))
    .await
    .unwrap();
    page.add_init_script_in_world(
        "npRuntime",
        "document.addEventListener('DOMContentLoaded', () => { document.documentElement.dataset.isolatedProbe = 'isolated'; });",
    )
    .await
    .unwrap();
    host.add_binding("npEmit").await.unwrap();
    let mut log = EventLog::new(&host);
    page.navigate(&fixture.url("127.0.0.1", "/host"))
        .await
        .unwrap();
    log.wait("Page.loadEventFired", Duration::from_secs(10), |event| {
        event.method == "Page.loadEventFired"
            && event.session_id.as_deref() == Some(page.session_id())
    })
    .await;

    let outer_attach = log
        .wait(
            "外层 OOPIF 自动附加",
            Duration::from_secs(10),
            |event| {
                event.method == "Target.attachedToTarget"
                    && event.session_id.as_deref() == Some(page.session_id())
                    && event.params["targetInfo"]["type"].as_str() == Some("iframe")
            },
        )
        .await;
    let outer_session = outer_attach.params["sessionId"]
        .as_str()
        .unwrap()
        .to_string();
    let outer_network = log
        .wait(
            "外层 OOPIF 网络事件",
            Duration::from_secs(10),
            |event| {
                event.method == "Network.requestWillBeSent"
                    && event.session_id.as_deref() == Some(outer_session.as_str())
                    && event.params["request"]["url"]
                        .as_str()
                        .map(|url| url.ends_with("/oopif-data.json"))
                        .unwrap_or(false)
            },
        )
        .await;

    let inner_attach = log
        .wait(
            "内层 OOPIF 自动附加",
            Duration::from_secs(10),
            |event| {
                event.method == "Target.attachedToTarget"
                    && event.session_id.as_deref() == Some(outer_session.as_str())
                    && event.params["targetInfo"]["type"].as_str() == Some("iframe")
            },
        )
        .await;
    let inner_session = inner_attach.params["sessionId"]
        .as_str()
        .unwrap()
        .to_string();
    log.wait(
        "内层 OOPIF 网络事件",
        Duration::from_secs(10),
        |event| {
            event.method == "Network.requestWillBeSent"
                && event.session_id.as_deref() == Some(inner_session.as_str())
                && event.params["request"]["url"]
                    .as_str()
                    .map(|url| url.ends_with("/inner-data.json"))
                    .unwrap_or(false)
        },
    )
    .await;

    let outer_probe = evaluate_in_session(
        &host,
        &outer_session,
        "document.documentElement.dataset.npProbe",
    )
    .await;
    let inner_probe = evaluate_in_session(
        &host,
        &inner_session,
        "document.documentElement.dataset.npProbe",
    )
    .await;
    assert_eq!(outer_probe.as_str(), Some(tag));
    assert_eq!(inner_probe.as_str(), Some(tag));
    let outer_isolated = evaluate_in_session(
        &host,
        &outer_session,
        "document.documentElement.dataset.isolatedProbe",
    )
    .await;
    let inner_isolated = evaluate_in_session(
        &host,
        &inner_session,
        "document.documentElement.dataset.isolatedProbe",
    )
    .await;
    assert_eq!(outer_isolated.as_str(), Some("isolated"));
    assert_eq!(inner_isolated.as_str(), Some("isolated"));
    let binding_event = log
        .wait("Runtime.bindingCalled", Duration::from_secs(10), |event| {
            event.method == "Runtime.bindingCalled"
                && event.session_id.as_deref() == Some(outer_session.as_str())
                && event.params["name"].as_str() == Some("npEmit")
        })
        .await;
    assert_eq!(binding_event.params["payload"].as_str(), Some("probe"));

    let outer_info = host.session(&outer_session).expect("外层 session 未登记");
    assert_eq!(outer_info.target_type, "iframe");
    assert_eq!(
        outer_info.parent_session_id.as_deref(),
        Some(page.session_id())
    );
    assert_eq!(outer_info.browser_context_id.as_deref(), Some(context.id()));
    assert_eq!(outer_network.target_type.as_deref(), Some("iframe"));
    assert_eq!(
        outer_network.parent_session_id.as_deref(),
        Some(page.session_id())
    );
    assert_eq!(
        outer_network.browser_context_id.as_deref(),
        Some(context.id())
    );
    assert_eq!(
        outer_network.target_id.as_deref(),
        Some(outer_info.target_id.as_str())
    );

    let inner_info = host.session(&inner_session).expect("内层 session 未登记");
    assert_eq!(
        inner_info.parent_session_id.as_deref(),
        Some(outer_session.as_str())
    );

    let targets = host
        .call(None, "Target.getTargets", json!({}))
        .await
        .unwrap();
    let iframe_targets = targets["targetInfos"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|target| target["type"].as_str() == Some("iframe"))
        .count();
    assert!(
        iframe_targets >= 2,
        "应存在至少两个 iframe target: {iframe_targets}"
    );

    context.dispose().await.unwrap();
    host.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn close_target_during_navigation_and_dispose_context() {
    let fixture = Fixture::start().await;
    let host = launch_host(None).await;
    let context = host.create_context().await.unwrap();
    let page = context.create_page().await.unwrap();
    let mut log = EventLog::new(&host);
    let url = fixture.url("127.0.0.1", "/slow");
    let nav_page = page.clone();
    let navigation = tokio::spawn(async move { nav_page.navigate(&url).await });
    log.wait("slow 请求", Duration::from_secs(5), |event| {
        event.method == "Network.requestWillBeSent"
            && event.session_id.as_deref() == Some(page.session_id())
            && event.params["request"]["url"]
                .as_str()
                .map(|url| url.ends_with("/slow"))
                .unwrap_or(false)
    })
    .await;

    let started = Instant::now();
    page.close().await.unwrap();
    let elapsed = started.elapsed();
    let _ = tokio::time::timeout(Duration::from_secs(2), navigation)
        .await
        .unwrap()
        .unwrap();
    assert!(
        elapsed < Duration::from_secs(2),
        "关闭耗时过长: {elapsed:?}"
    );
    log.wait("Target.targetDestroyed", Duration::from_secs(5), |event| {
        event.method == "Target.targetDestroyed"
            && event.params["targetId"].as_str() == Some(page.target_id())
    })
    .await;
    let targets = host
        .call(None, "Target.getTargets", json!({}))
        .await
        .unwrap();
    assert!(!targets["targetInfos"]
        .as_array()
        .unwrap()
        .iter()
        .any(|target| target["targetId"].as_str() == Some(page.target_id())));

    let page2 = context.create_page().await.unwrap();
    page2
        .navigate(&fixture.url("127.0.0.1", "/plain"))
        .await
        .unwrap();
    log.wait("Page.loadEventFired", Duration::from_secs(10), |event| {
        event.method == "Page.loadEventFired"
            && event.session_id.as_deref() == Some(page2.session_id())
    })
    .await;
    assert_eq!(
        page2.evaluate("document.title").await.unwrap().as_str(),
        Some("plain")
    );

    context.dispose().await.unwrap();
    assert!(page2.evaluate("1 + 1").await.is_err());
    let targets = host
        .call(None, "Target.getTargets", json!({}))
        .await
        .unwrap();
    let remaining = targets["targetInfos"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|target| target["browserContextId"].as_str() == Some(context.id()))
        .count();
    assert_eq!(remaining, 0);
    host.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn renderer_crash_recovery() {
    let fixture = Fixture::start().await;
    let host = launch_host(None).await;
    let context = host.create_context().await.unwrap();
    let page = context.create_page().await.unwrap();
    let mut log = EventLog::new(&host);
    page.navigate(&fixture.url("127.0.0.1", "/plain"))
        .await
        .unwrap();
    log.wait("Page.loadEventFired", Duration::from_secs(10), |event| {
        event.method == "Page.loadEventFired"
            && event.session_id.as_deref() == Some(page.session_id())
    })
    .await;

    let crash_host = host.clone();
    let crash_session = page.session_id().to_string();
    let crash_task = tokio::spawn(async move {
        let _ = crash_host
            .call(Some(&crash_session), "Page.crash", json!({}))
            .await;
    });
    let crashed = log
        .wait("Target.targetCrashed", Duration::from_secs(5), |event| {
            event.method == "Target.targetCrashed"
                && event.params["targetId"].as_str() == Some(page.target_id())
        })
        .await;
    assert_eq!(crashed.target_type.as_deref(), Some("page"));
    let _ = tokio::time::timeout(Duration::from_secs(5), crash_task).await;

    page.close().await.unwrap();
    log.wait("Target.targetDestroyed", Duration::from_secs(5), |event| {
        event.method == "Target.targetDestroyed"
            && event.params["targetId"].as_str() == Some(page.target_id())
    })
    .await;
    let recovered = context.create_page().await.unwrap();
    recovered
        .navigate(&fixture.url("127.0.0.1", "/plain"))
        .await
        .unwrap();
    log.wait("Page.loadEventFired", Duration::from_secs(10), |event| {
        event.method == "Page.loadEventFired"
            && event.session_id.as_deref() == Some(recovered.session_id())
    })
    .await;
    assert_eq!(
        recovered.evaluate("document.title").await.unwrap().as_str(),
        Some("plain")
    );
    context.dispose().await.unwrap();
    host.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browser_crash_is_detected_and_cleaned() {
    let fixture = Fixture::start().await;
    let host = launch_host(None).await;
    let context = host.create_context().await.unwrap();
    let page = context.create_page().await.unwrap();
    let mut log = EventLog::new(&host);
    page.navigate(&fixture.url("127.0.0.1", "/plain"))
        .await
        .unwrap();
    log.wait("Page.loadEventFired", Duration::from_secs(10), |event| {
        event.method == "Page.loadEventFired"
            && event.session_id.as_deref() == Some(page.session_id())
    })
    .await;

    let profile_dir = host.profile_dir();
    let pid = host.pid();
    assert!(profile_dir.exists());
    unsafe {
        libc::kill(pid as i32, libc::SIGKILL);
    }
    tokio::time::timeout(Duration::from_secs(12), host.wait_closed())
        .await
        .expect("浏览器崩溃后清理超时");
    assert!(host.is_closed());
    assert!(!profile_dir.exists(), "崩溃后临时 profile 应被删除");
    assert!(profile_processes(&profile_dir).is_empty());
    assert!(host
        .call(None, "Browser.getVersion", json!({}))
        .await
        .is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn profile_exclusivity_rejects_second_host() {
    let fixture = Fixture::start().await;
    let profile_dir = std::env::temp_dir().join(format!(
        "netpulse-browser-explicit-{}",
        uuid::Uuid::new_v4()
    ));
    let first = launch_host(Some(profile_dir.clone())).await;
    let second = BrowserHost::launch({
        let mut options = BrowserOptions::new(chrome_path()).with_extra_arg("--no-proxy-server");
        options.user_data_dir = Some(profile_dir.clone());
        options
    })
    .await;
    assert!(matches!(second, Err(BrowserError::ProfileInUse(_))));

    let context = first.create_context().await.unwrap();
    let page = context.create_page().await.unwrap();
    let mut log = EventLog::new(&first);
    page.navigate(&fixture.url("127.0.0.1", "/plain"))
        .await
        .unwrap();
    log.wait("Page.loadEventFired", Duration::from_secs(10), |event| {
        event.method == "Page.loadEventFired"
            && event.session_id.as_deref() == Some(page.session_id())
    })
    .await;
    first.shutdown().await.unwrap();
    assert!(profile_dir.exists(), "显式 profile 不应被删除");

    let third = launch_host(Some(profile_dir.clone())).await;
    assert!(third.version().await.unwrap().contains("Chrome"));
    third.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(&profile_dir);
    assert!(!Path::new(&profile_dir).exists());
}
