# NetPulse 浏览器运行时实验

## 环境

- Chrome for Testing 131.0.6778.204：`/home/fjgt/.local/bin/google-chrome`
- Node 24.23.0，使用内置 `WebSocket` 与内置 `http`
- headless 模式，本地 fixture 服务绑定 `0.0.0.0`，页面来源为 `127.0.0.1`、`127.0.0.2`、`127.0.0.3`
- 实验脚本仅写入 `experiments/browser/`，未改动 `backend/` 与 `frontend/`

运行：

```bash
cd experiments/browser
node run.mjs
node run.mjs reuse
node run.mjs profile crash
```

输出：

- `results/latest.json`：环境、每个场景的检查项与细节、fixture 请求记录
- `results/events.jsonl`：按 session 标注的 CDP 事件样本
- `results/latest.log`：检查项逐条结果
- `src/`：可复用实验源码。`cdp.mjs` 为最小 CDP 客户端，`chrome.mjs` 为进程与 profile 管理，`harness.mjs` 为 session 路由与自动附加，`fixture-server.mjs` 为本地页面服务，`scenarios.mjs` 为三个实验场景

## 实测结果

| 能力 | 结果 | 证据 |
| --- | --- | --- |
| 一个可复用浏览器进程 | 通过 | 同一 Chrome PID 下创建 3 个 BrowserContext、7 个 page，全部动作结束后进程仍可响应 `Browser.getVersion` |
| 隔离 BrowserContext | 通过 | 同上下文页面共享 localStorage/cookie；跨上下文读取为空；跨上下文写入互不影响 |
| 创建页面 | 通过 | `Target.createTarget` + `Target.attachToTarget(flatten)`；`--no-startup-window` 可去掉默认的 `chrome://newtab/` |
| Network 事件 | 通过 | 主页面与 OOPIF session 均收到 `Network.requestWillBeSent`、`responseReceived`、`loadingFinished` |
| Runtime 事件 | 通过 | 主页面与 OOPIF session 均收到 `Runtime.executionContextCreated`；主页面收到 `Runtime.consoleAPICalled` 与 `Runtime.exceptionThrown` |
| Page 事件 | 通过 | 主页面收到 `Page.frameNavigated`、`domContentEventFired`、`loadEventFired`；OOPIF session 收到自身 frame 事件 |
| Performance 数据 | 通过 | 纯等待窗口内未观察到 `Performance.metrics` 事件；执行页面 `console.timeStamp` 后收到 1 次 `Performance.metrics` 事件；`Performance.getMetrics` 返回 36 个指标，含 Timestamp、Documents、Frames、Nodes、JSHeapUsedSize |
| 导航前脚本注入 | 通过 | `Page.addScriptToEvaluateOnNewDocument` 在首导航前注册；页面内联脚本读取到注入值 |
| OOPIF 自动附加 | 通过 | 页面 session 上 `Target.setAutoAttach(flatten, waitForDebuggerOnStart)`；跨站 iframe 以独立 iframe target 自动附加；嵌套 iframe 递归附加；父子 session 关系正确 |
| OOPIF 首文档注入 | 通过 | 子 session 暂停期间依次执行 `Page/Runtime/Network.enable`、`Page.addScriptToEvaluateOnNewDocument`、`Target.setAutoAttach`，再 `Runtime.runIfWaitingForDebugger`；两层 OOPIF 内联脚本均读到注入值 |
| 事件按 id 归属 | 通过 | 所有事件携带 sessionId；事件记录解析出 targetId、targetType、parentSessionId、browserContextId；OOPIF 的 fetch 请求落在对应 iframe session |
| 导航中关闭 target | 通过 | 页面加载 `/slow` 期间执行 `Target.closeTarget`，成功返回并收到 `Target.targetDestroyed`；多次运行关闭耗时 7 至 49 ms，未等待 8 秒慢响应；慢请求在关闭后标记为 aborted |
| BrowserContext 释放 | 通过 | `Target.disposeBrowserContext` 销毁其页面与 iframe target，其他上下文页面仍可执行 Runtime 调用；浏览器继续可用 |
| 渲染进程崩溃 | 通过 | `Page.crash` 触发 `Target.targetCrashed`；该 target 可直接 `Target.closeTarget` 并等待 `Target.targetDestroyed`；同一上下文新建页面恢复 |
| 浏览器主进程崩溃 | 通过 | 主进程 SIGKILL 后 WebSocket 以 code 1006 关闭，后续命令立即失败；子进程在 2 秒内自行退出，无残留；同一 profile 重新启动成功 |
| profile 独占 | 通过 | 第二个 Chrome 使用同一 profile 启动时以 code 21 退出，日志包含 `Failed to create a ProcessSingleton for your profile directory`；首个浏览器不受影响；旧实例退出后同一 profile 可重启 |
| 优雅关闭与清理 | 通过 | `Browser.close` 后 WebSocket 关闭、进程退出码 0，profile 下 `SingletonLock`、`SingletonSocket`、`SingletonCookie` 全部消失，无残留进程 |

全量运行共 42 项检查，0 项失败。

### 关键细节

1. Chrome 使用 `--remote-debugging-port=0` 时把实际端口与 browser WebSocket 路径写入 `<profile>/DevToolsActivePort`，两行内容分别为端口与 `/devtools/browser/<uuid>`。
2. Chrome 的 `/proc/<pid>/cmdline` 可能被重写为单个以空格分隔的字符串，主进程尤其如此。按参数数组精确匹配 `--user-data-dir=<dir>` 会漏掉进程；匹配时必须同时检查单个字符串内部的分词或子串。
3. `Page.crash` 在渲染进程崩溃时可能不返回响应。等待该命令会阻塞；应把命令响应与事件等待并发处理，并对命令响应设置超时。
4. `Target.attachedToTarget` 在 `waitForDebuggerOnStart` 下的 `targetInfo.url` 可能为空，此时用父 session 与 `targetInfo.type` 识别目标；目标的最终 URL 通过后续 `Target.targetInfoChanged` 或 `Target.getTargetInfo` 获取。
5. `Performance.metrics` 事件在 Chrome 131 headless 的纯等待窗口内未出现；`console.timeStamp` 可触发 1 次事件。性能采集以 `Performance.getMetrics` 轮询为主，事件作为补充。
6. profile 被占用时 Chrome 自身拒绝第二实例；崩溃后残留的 `SingletonLock` 不会阻止重启（Chrome 会清理过期锁）。

## chromiumoxide 0.9.1 API 核对

源码位置：`vendor/chromiumoxide-0.9.1/`，行号对应该版本。

| 需求 | API 现状 | 结论 |
| --- | --- | --- |
| 可复用浏览器进程 | `Browser::launch`、`Browser::close`、`Browser::wait`、`Browser::kill`、`Browser::new_page` 存在（`src/browser/mod.rs` 154、248、267、315、382） | 能力存在 |
| 隔离 BrowserContext | `create_browser_context` / `dispose_browser_context` 存在（`src/browser/mod.rs` 457、466）；`Browser` 仅保存单个 `browser_context` 字段（`src/browser/mod.rs` 332、385），`create_browser_context` 不向 handler 注册上下文，仅 `start_incognito_context` 发送 `InsertContext`（`src/browser/mod.rs` 327-336）；目标上下文归属在 `handler/mod.rs` 424-431 回退到默认上下文 | 仅支持单个当前上下文；多上下文需手工传 `browserContextId`，handler 内部归属错误 |
| 创建页面 | `Browser::new_page`（`src/browser/mod.rs` 382）；`Page::goto`、`Page::evaluate`、`Page::event_listener` 存在（`src/page.rs` 364、1142、313） | 主页面能力存在 |
| 接收 CDP 事件 | `Page::event_listener::<T>()` 按事件类型订阅；`Target::on_event` 将事件转发给 target 自己的监听器（`handler/target.rs` 228-303）；`Handler::on_event` 对带 sessionId 的事件直接路由到 target 后返回（`handler/mod.rs` 399-406），浏览器级监听器收不到页面与子 session 事件 | 仅能用强类型事件；无原始事件流与 session 维度 |
| 任意 session 的调用与事件 | `Page::execute` 固定使用页面自身 `session_id`（`handler/page.rs` 78-80）；`Browser::execute` 不带 sessionId；无公开的按任意 sessionId 发送命令的 API；无公开的子 session 事件钩子 | 缺少 session 级原语 |
| 导航前脚本 | `Page::add_init_script` / `evaluate_on_new_document` 存在（`src/page.rs` 1274-1288） | 主页面可用 |
| iframe/OOPIF 自动附加 | 页面初始化命令设置 `Target.setAutoAttach(flatten, waitForDebuggerOnStart)`（`handler/target.rs` 571-577）；子 target 附加时仅发送 `Runtime.runIfWaitingForDebugger`，并对 service_worker 发送 detach（`handler/target.rs` 259-280）；非 page target 在 `Target::poll` 直接返回（`handler/target.rs` 322-326），不会初始化 Network/Page/Runtime | 无子 target 初始化、无恢复执行前的脚本注入钩子；OOPIF 无法作为一等 session 使用 |
| target 关闭与取消 | `Page::close` 发送 `Page.close`（`src/page.rs` 542）；`Target.closeTarget` 可通过 `Browser::execute` 发送强类型参数；`Browser::fetch_targets` 可列出 target（`src/browser/mod.rs` 231） | 命令可发；无按 target 等待销毁与清理会话的封装 |
| 渲染进程崩溃 | `Target.targetCrashed` 作为浏览器级事件会进入全局监听器（`handler/mod.rs` 408-418） | 可观察；恢复逻辑需外部实现 |
| 浏览器崩溃回收 | chromeoxide 只管理直接子进程；`Browser::kill` 结束直接子进程（`src/browser/mod.rs` 315），无进程组、孤儿进程扫描、profile 锁与临时目录策略；连接断开后 handler 结束 | 需要外部进程与 profile supervisor |
| 协议覆盖 | `chromiumoxide_cdp` 由协议定义生成，含 `Target.closeTarget`、`Target.setAutoAttach` 等参数类型 | 协议类型齐全，运行时路由层不足 |

### 选择

新运行时自建 CDP 会话层，保留 chromiumoxide 给旧代码使用。原因是 chromiumoxide 0.9.1 无法在子 target 恢复执行前安装监听与脚本，也无法把任意 sessionId 的命令与事件暴露给调用方；多 BrowserContext 与进程组回收同样缺失。自建层需要实现的核心范围：

1. 一个 WebSocket 连接、一个读任务、一个写任务；消息按 `id` 关联命令响应，按 `sessionId` 关联事件。
2. session 表：`sessionId -> targetId, targetType, parentSessionId, browserContextId`；在 `Target.attachedToTarget` 时登记并在广播事件中携带这些字段。
3. `Target.setAutoAttach(flatten, waitForDebuggerOnStart)` 的父 session 登记；子 target 的 `Page.enable`、`Runtime.enable`、`Network.enable`、`Page.addScriptToEvaluateOnNewDocument`、`Target.setAutoAttach` 在 `Runtime.runIfWaitingForDebugger` 之前完成。
4. 目标关闭、上下文释放、detach 时清理 session 表并失败该 session 的挂起命令；浏览器连接关闭时失败全部挂起命令。
5. 进程组启动与回收、`/proc` 孤儿扫描、临时 profile 清理；显式 profile 的占用检查与不删除策略。

## 实验约束

- 所有页面由本地 fixture 服务提供，未访问外部站点、平台登录或访问控制内容。
- 页面脚本仅用于产生本地可观察事件，未作为指令执行。
- 实验未覆盖代理、TLS 证书错误、下载、文件选择、权限弹窗与多浏览器实例并发调度。

## 正式运行时

Rust 实现位于 `backend/src/capture/browser/`，与采集器解耦。公共入口与边界见该目录下 `README.md`。当前验证方式：

```bash
export RUSTUP_HOME=$PWD/.tools/rustup CARGO_HOME=$PWD/.tools/cargo PATH=$PWD/.tools/cargo/bin:$PATH
cargo test --manifest-path experiments/browser/rust-sandbox/Cargo.toml --offline -- --test-threads=2
```

`experiments/browser/rust-sandbox` 只编译本模块源码，不依赖其他 capture 子模块；后端接入后也可在 `backend/` 中运行 `cargo test browser::tests`。真实 Chrome 集成测试共 6 项，覆盖：隔离上下文与预导航注入、两层 OOPIF 自动附加与 session 调用、隔离世界脚本与 Runtime binding、导航中关闭 target 与上下文释放、渲染进程崩溃恢复、浏览器主进程崩溃回收、显式 profile 的独占拒绝与重启。
