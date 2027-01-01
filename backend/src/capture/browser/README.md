# BrowserHost 接口与不变量

模块路径：`crate::capture::browser`。采集器只依赖这里的公共类型，不直接管理 Chrome 进程、profile、session 或 CDP 消息编号。

## 最小调用

```rust
use std::time::Duration;

use serde_json::json;

use crate::capture::browser::{BrowserHost, BrowserOptions};

pub async fn capture(chrome: &str, url: &str) -> anyhow::Result<()> {
    let host = BrowserHost::launch(
        BrowserOptions::new(chrome).with_extra_arg("--no-proxy-server"),
    )
    .await?;
    let mut events = host.subscribe_events();
    let context = host.create_context().await?;
    host.add_init_script("globalThis.__netpulseProbe = true;").await?;
    let page = context.create_page().await?;
    page.add_init_script_in_world(
        "netpulse-probe",
        "document.documentElement.dataset.netpulse = 'ready';",
    )
    .await?;
    page.navigate(url).await?;
    let load_event = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let event = events.recv().await?;
            if event.method == "Page.loadEventFired"
                && event.session_id.as_deref() == Some(page.session_id())
            {
                break Ok::<_, tokio::sync::broadcast::error::RecvError>(event);
            }
        }
    })
    .await??;
    let title = page.evaluate("document.title").await?;
    let metrics = page.call("Performance.getMetrics", json!({})).await?;
    if load_event.browser_context_id.as_deref() == Some(context.id())
    {
        let _ = (title, metrics);
    }

    page.close().await?;
    context.dispose().await?;
    host.shutdown().await?;
    Ok(())
}
```

`page.navigate` 只等待 `Page.navigate` 命令响应。页面加载完成需要从 `host.subscribe_events()` 中等待 `Page.loadEventFired` 或 `Page.lifecycleEvent`，并以 `event.session_id` 过滤页面。

## 公共类型

- `BrowserHost`：拥有一个 Chrome 进程、profile 租约与 CDP WebSocket。可克隆，内部共享。
- `BrowserContext`：对应一个 Chrome BrowserContext，互不共享 cookie、localStorage、cache。
- `Page`：一个页面 target 及其 session。可克隆；`close` 之后同一 target 的调用失败。
- `CdpEvent`：`session_id`、`target_id`、`target_type`、`parent_session_id`、`browser_context_id`、`method`、`params`。
- `SessionInfo`：`host.session(session_id)` 查询 session 所属 target、父 session 与 BrowserContext。
- `BrowserOptions`：`new(executable)` 后通过 `with_headless`、`with_extra_arg`、`with_user_data_dir`、`with_init_script`、`with_launch_timeout`、`with_shutdown_timeout`、`with_event_capacity` 设置。
- `BrowserError`：启动、CDP、超时、profile 占用、导航、脚本异常与清理错误。

## 方法

`BrowserHost`：

- `launch(options) -> Result<BrowserHost>`
- `create_context() -> Result<BrowserContext>`
- `call(session_id: Option<&str>, method: &str, params: Value) -> Result<Value>`：`None` 为 browser session，`Some(id)` 为页面/iframe/worker session。
- `subscribe_events() -> broadcast::Receiver<CdpEvent>`：广播所有 CDP 事件。容量由 `event_capacity` 设置，慢消费者会收到 `Lagged`。
- `add_init_script(source)`、`add_init_script_in_world(world_name, source)`：注册到全局脚本表，并立即发送到当前所有 page/iframe session；对之后附加的 page/iframe 在恢复执行前发送。
- `add_binding(name)`：在全局注册表记录 binding，并立即对当前所有 page/iframe session 发送 `Runtime.addBinding`；对之后附加的 page/iframe 在首文档脚本前发送。
- `version()`、`session(id)`、`pid()`、`profile_dir()`、`is_closed()`、`wait_closed()`、`shutdown()`。

`BrowserContext`：

- `id()`
- `create_page() -> Result<Page>`：创建 `about:blank` target，附加 flatten session，完成 Page/Runtime/Network/Performance 启用、脚本与自动附加设置。默认 `newWindow=true, background=false`。
- `create_page_in_window() -> Result<Page>`：独立窗口入口，与 `create_page` 相同。
- `create_page_in_tab() -> Result<Page>`：同窗口 tab 入口；创建命令省略 `newWindow`（Chrome 131 对新 BrowserContext 显式传 `newWindow=false` 会返回 `-32000`），并发页面可能 hidden，不用于多页面测量。
- `dispose()`：发送 `Target.disposeBrowserContext`，等待该上下文的 target 与 session 从状态表移除。

`Page`：

- `target_id()`、`session_id()`、`browser_context_id()`
- `call(method, params)`：发送到本页 session。
- `navigate(url)`、`evaluate(expression)`、`stop_loading()`
- `visibility_state()`：返回当前 document 的 `visibilityState`。
- `add_init_script(source)`、`add_init_script_in_world(world_name, source)`：发送到本页，并记录到本页 session；对现有后代 page/iframe session 立即发送，对之后附加的后代在恢复执行前发送。脚本只影响注册之后创建的文档；要在首文档生效，需在导航前注册。
- `close()`：`Target.closeTarget`，等待 target 从状态表移除；用于取消导航中的页面。

## 事件与关联

- 每个 session 对应一个 target；`Target.setDiscoverTargets(true)` 打开 target 事件。
- 页面 session 上设置 `Target.setAutoAttach(autoAttach=true, waitForDebuggerOnStart=true, flatten=true)`。父页面、iframe 的跨站子 frame 自动附加；嵌套 OOPIF 递归附加。
- 自动附加时按顺序入队：`Page.enable`、`Runtime.enable`、`Runtime.addBinding`、`Network.enable`、`Performance.enable`、`Page.addScriptToEvaluateOnNewDocument`、`Target.setAutoAttach`，最后 `Runtime.runIfWaitingForDebugger`。入队在同一写通道内先于广播 `Target.attachedToTarget`，采集器收到附加事件后可立即对该 session 调用命令。
- 事件 `browser_context_id` 来自该事件所属 session；`Target.attachedToTarget` 事件在父 session 上广播，`browser_context_id` 为父上下文，子 session 的 id 在 `params.sessionId`，子 target 信息在 `params.targetInfo`。
- 浏览器级 `Target.targetCreated`、`Target.targetInfoChanged`、`Target.targetDestroyed`、`Target.targetCrashed` 的 `target_id`/`target_type`/`browser_context_id` 从 `params.targetInfo` 或 `params.targetId` 补齐。
- target 销毁、session detach、target crash 会失败该 session 的挂起命令；WebSocket 关闭会失败全部挂起命令。新调用在断开后返回 `BrowserError::Closed`。
- `Performance.metrics` 事件在 Chrome 131 headless 的纯等待窗口不出现；`Performance.getMetrics` 命令始终可用。采集器应优先轮询 `Performance.getMetrics`，并把 `Performance.metrics` 作为补充。

## 多页面可见性

Chrome 131 headless 的 `Target.createTarget` 默认把同一 BrowserContext 的页面放入同一窗口的后台 tab；只有最后一个 tab 的 `visibilityState=visible`、`document.hasFocus()=true`，其余为 `hidden`、`hasFocus=false`、rAF 帧数为 0。`BrowserContext::create_page` 使用 `newWindow=true, background=false`，每个页面拥有独立窗口。实测同一 BrowserContext 8 个页面全部 `visible`，rAF 约 91 帧/秒；连续 2 轮 8 页均保持全部可见。对 6 个页面（2 个 BrowserContext，共 3+3 页）逐个调用 `Page.bringToFront` 后全部仍为 `visible` 与焦点，rAF 持续。

成本（Chrome 131 headless，8 页同上下文，两轮中位数）：默认窗口组创建页约 150 ms，独立窗口约 265 ms（每页约多 14 ms）；Chrome 进程数均为 15；8 个 Chrome 进程树 RSS 合计约 1407 MB 增至 1520 MB（约多 113 MB）。8 个独立 BrowserContext 各 1 页时，默认与独立窗口均全部 visible，进程数 15，RSS 与创建时间差异在测量波动内。独立窗口适合并行 quick；并发采集每个页面仍建议检查 `visibility_state()`，不要把 hidden 页面当作正常结果。

Chrome 启动保留一个由 Chrome 管理的初始窗口与 `about:blank` 页面；`--no-startup-window` 在部分环境会使 `Target.createTarget(newWindow=true)` 返回 `-32000`，因此不启用。该初始页面不在采集创建的 BrowserContext 中：`Target.getTargets`、`Target.targetCreated` 与事件流会包含它，采集器必须按 `browser_context_id` 过滤，测试只统计显式 BrowserContext 的页面。初始窗口作为后续独立窗口创建的锚点；`BrowserHost::launch` 在返回前等待初始 `page` target 出现。

## 进程与 profile

- 未提供 `user_data_dir` 时，每个 host 在临时目录创建 `netpulse-browser-<uuid>`（0700），关闭或崩溃回收后删除。
- 提供 `user_data_dir` 时视为显式 profile：不删除目录；同一进程内已有 host 使用同一路径时返回 `ProfileInUse`；存在存活 Chrome 的 `SingletonLock` 时返回 `ProfileInUse`；Chrome 自身也会拒绝第二个实例。
- Chrome 以独立进程组启动，参数包含 `--remote-debugging-port=0`；端口与 browser WebSocket 路径从 `<profile>/DevToolsActivePort` 读取。
- WebSocket 关闭时自动失败挂起命令、清空 session/target 状态、对进程组发 SIGTERM 并在超时后 SIGKILL、回收主进程、清理临时 profile。`shutdown()` 先发 `Browser.close`，再执行同一回收流程；`wait_closed()` 在清理完成后返回。
- `HostInner::drop` 是最后兜底：若没有调用 `shutdown()`，向进程组发 SIGKILL、尽力删除临时 profile、中止读写任务。
- 浏览器崩溃后不自动重启。持有 host 的调度层应等待 `wait_closed()` 并重新 `launch`。

## 接入状态

模块源码位于本目录。`backend/src/capture/mod.rs` 已导出 `pub mod browser;`，`main.rs` 已声明 `mod capture;`。独立 crate 只编译本模块源码，不依赖其他 capture 子模块：

```bash
export RUSTUP_HOME=$PWD/.tools/rustup CARGO_HOME=$PWD/.tools/cargo PATH=$PWD/.tools/cargo/bin:$PATH
cargo test --manifest-path experiments/browser/rust-sandbox/Cargo.toml --offline -- --test-threads=2
```

测试位于 `tests.rs`，使用真实 Chrome 与本机 HTTP fixture，不依赖 mock。共 7 项：并发页面可见性与 rAF；隔离上下文与预导航注入；两层 OOPIF 自动附加、隔离世界脚本与 Runtime binding；导航中关闭 target 与上下文释放；渲染进程崩溃恢复；浏览器主进程崩溃回收；显式 profile 独占与重启。
