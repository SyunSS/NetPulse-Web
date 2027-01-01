# 网页采集可控实验

## 范围与运行

实验在 `experiments/web/` 内使用真实 Chrome 131、Node 24 与本地 HTTP(S) 服务验证导航前注入、性能事件、CDP 网络生命周期、iframe 资源与结束判定。服务只监听 `127.0.0.1`、`::1` 与 `localhost`，测试页不引用外部地址。HTTPS 场景使用运行期生成的自签名证书，Chrome 以临时 profile 与 `--ignore-certificate-errors` 启动，该参数只作用于本地实验。

运行：

```bash
node experiments/web/run.mjs
```

输出写入 `experiments/web/results/`，`summary.json` 保存 90 条断言与摘要，逐场景文件保存完整帧、网络与探针记录。

## 文件

| 文件 | 作用 |
| --- | --- |
| `probe-injected.js` | 导航前注入的探针，注册六类 `PerformanceObserver`，通过 binding 实时上报并暴露快照与渲染屏障 |
| `cdp.mjs` | 最小 CDP WebSocket 客户端 |
| `browser.mjs` | 启动 Chrome、创建页面、注册隔离世界探针与 binding、处理 OOPIF 子会话 |
| `server.mjs` | 动态测试页、受控带宽与延迟、HTTP/HTTPS 双栈本地服务 |
| `collect.mjs` | 网络生命周期归并、结束判定、探针快照采集、Resource Timing 关联与可报告性标记 |
| `run.mjs` | 10 个场景与断言 |
| `results/` | 实测输出 |

## 注册语句

正式实现使用的注册顺序：

```js
await host.add_binding(bindingName);
await page.add_init_script_in_world(worldName, probeSource);
await page.navigate(url);
```

实验中的等价调用：

```js
await Runtime.addBinding({ name: bindingName, executionContextName: worldName });
await Page.addScriptToEvaluateOnNewDocument({ source: probeSource, worldName });
await Target.setAutoAttach({ autoAttach: true, waitForDebuggerOnStart: true, flatten: true });
```

探针内部注册：

```js
for (const type of [
  'navigation', 'paint', 'largest-contentful-paint',
  'layout-shift', 'longtask', 'resource'
]) {
  new PerformanceObserver((list) => handler(list.getEntries()))
    .observe({ type, buffered: true });
}
```

Chrome 131 对六类类型均接受 `buffered: true`。`navigation` 观察器在每个文档触发两次更新，最终值在快照时读取 `performance.getEntriesByType('navigation')[0]`。探针在隔离世界执行，页面主世界看不到探针状态与 binding；快照通过 `Runtime.evaluate` 的 `contextId` 读取。

## 事件归并

1. 网络请求主键为 `(sessionId, requestId)`。重定向在同一记录上更新最终 URL 与 hop 列表。
2. 请求在以下任一事件后离开 inflight：`Network.loadingFinished`、`Network.loadingFailed`、`Content-Length` 已收齐的 `Fetch` 传输完成、OOPIF 文档请求移交子会话。
3. `Network.dataReceived.dataLength` 累计为解码字节；`Network.loadingFinished.encodedDataLength` 为传输字节。传输完成回退值为 `responseReceived.encodedDataLength + ΣdataReceived.encodedDataLength`。
4. OOPIF 目标附加时，父会话中该帧的 `Document` 请求标记为 delegated 并移出 inflight。子会话文档请求与父记录重复时标记 duplicate，不计入资源数。父文档的 Resource Timing 条目属于 iframe 文档视图，不计入字节核算。
5. 探针事件按 `(sessionId, contextId)` 归到帧；同一帧同一文档取最新上下文。探针事件键为 `type + startTime + 标识字段`，避免观察器重复回调。
6. 网络与 Resource Timing 关联条件为：最终 URL 相同、双方 frameId 可得时一致、`frame.timeOrigin + rt.startTime` 与 `requestWillBeSent.wallTime * 1000` 的差值不超过 250ms，且最近候选与次近候选至少相差 2ms。未命中保持 unmatched。本次运行 61 次关联的最大差值为 3.24ms。
7. iframe 文档在父帧 Resource Timing 中出现为 `initiatorType=iframe`，在子帧 Navigation Timing 中出现为文档导航。前者只作为视图，后者作为文档字节与时序依据。
8. 缓存标志由 `requestServedFromCache`、`fromDiskCache`、`fromPrefetchCache`、`fromServiceWorker` 汇总。连接复用依据 `connectionReused` 与 `response.timing` 的 `-1` 字段，Resource Timing 不参与复用判定。

## 导航结束算法

快速模式（quick）：

1. 导航前启用 Page、Runtime、Network，注册 binding 与隔离世界探针，开启自动附加。
2. 处理网络、页面与 binding 事件，维护 inflight、主文档 load 与请求代次。
3. 主文档 load 已到达且 inflight 为空时，执行一次 CDP `Runtime.evaluate` 往返屏障，在隔离世界等待两个 `requestAnimationFrame`，再排空事件队列。
4. 屏障后仍满足 load 且 inflight 为空时结束；否则继续等待。全过程不使用固定 sleep。
5. 在隔离世界取快照，计算指标。

完整模式（full）：

1. 先完成快速模式的导航结束。
2. 继续观察 `stop_delay_ms`（契约值 1000ms）的无活动窗口。活动包括探针 observer/lifecycle 事件与网络请求事件；inflight 非空时窗口不结束。
3. 静默窗口到达后再次执行渲染屏障。屏障期间出现新活动或 inflight 重新非空时继续观察。
4. 达到最大窗口（quick 15000ms、full 30000ms）时硬截止，未确认指标标记 `not_collected + window_closed`，已确认指标保留，Attempt 错误码为 `timeout`。

取消时返回 `invalid + canceled_partial`，错误码 `canceled_by_user`，未确认指标标记 `not_collected + canceled_partial`。

LCP 取观察窗口内最后一个候选，不发送合成输入。`lcpFinal` 在实验中保持 false，快照中记录窗口截止时的候选。

## 可报告性

| 指标或字段 | 可报告条件 | 不可报告时的处理 |
| --- | --- | --- |
| Navigation Timing | 快照中存在 navigation 条目 | 缺失时相关非空指标为 collection_failed，连接阶段为 nullable |
| first-paint、FCP | 存在对应 paint 条目 | FCP 标记 nullable + `no_paint` |
| LCP | 观察窗口内存在候选 | nullable + `no_candidates` |
| CLS | 观察器从 document-start 注册；0 为可报告值 | 观察器不可用或快照缺失时按采集失败处理 |
| longtask | 观察器从 document-start 注册；0 为可报告值 | 同上 |
| DNS、TCP、TLS | CDP 响应 timing 中对应阶段非负 | 复用、无连接或未执行时 nullable + `connect_reused`；timing 缺失时 nullable + `resource_timing_unavailable` |
| 主文档 response_status | 收到响应状态，404 也报告 | 无响应时 collection_failed + `network_failure` |
| transfer_bytes | 主文档 Navigation Timing 的 transferSize | 无 Navigation Timing 时使用 CDP 主文档传输字节；均缺失时 collection_failed |
| 资源 transfer/decoded 字节 | `loadingFinished` 或传输完成 | 失败请求仅 partial 或 unavailable |
| 跨源 Resource Timing 细项 | 同源或响应含允许该帧源的 `Timing-Allow-Origin` | 细项字段为 0，`detailAllowed=false`；CDP 网络数据仍独立可报告 |
| 缓存资源 | 缓存标志为真 | transfer 为 0；decoded 在 dataReceived 存在时报告，否则需同源/TAO 的 Resource Timing 回填 |
| iframe 文档与资源 | 子会话已附加；文档请求委托后以子帧 Navigation Timing 为字节依据 | 未附加子会话时该 iframe 资源不可报告，不计为 0 |
| 404 脚本 | status=404、failed=true、errorText=`net::ERR_ABORTED`、canceled=true | 状态可报告，body 字节不可报告 |
| CORS 失败 | failed=true、errorText=`net::ERR_FAILED` | 无 status，无字节 |
| 连接失败 | failed=true、errorText=`net::ERR_EMPTY_RESPONSE` 等 | 无 status，无字节 |
| resource_count | 排除主文档，包含 iframe 文档与子资源，重复记录不计 | 未观察到资源时 collection_failed |
| failed_resource_count | 非主文档资源中 failed 或 HTTP status >= 400 | 同上 |

## 实测输出

以下数值来自 `results/summary.json` 的一次运行，端口与毫秒值随运行变化。

| 场景 | 实测 |
| --- | --- |
| basic | settle 1098.5ms，主文档 loadEventEnd 1034ms，FCP 121.9ms，LCP 1041.5ms（`shift-image`），CLS 0.0045216，长任务 1 条 80ms；同源 iframe 资源 2 条；binding 收到 hello 2、observer 23、load 2 |
| basic 未消费 fetch | 无 `loadingFinished` 与 Resource Timing；transport-complete，transfer 733 字节，decoded 551 字节 |
| cacheFirst / cacheSecond | 首次 3 个资源各 629/678/457 字节；第二次 `servedFromCache=true`、transfer 0、decoded 433/468/256、RT `deliveryType=cache`；第二次 FP/FCP/LCP 15.5ms |
| cross-origin | OOPIF 子会话独立；无 TAO 的跨源 RT `transferSize=0`、`encodedBodySize=0`、`decodedBodySize=0`；带 TAO 的图片 `transferSize=564`、`decodedBodySize=264`；CORS 失败 `net::ERR_FAILED`；iframe 文档委托 |
| bytes | 明文 transfer 4285、decoded 4096、RT transferSize 4396；gzip transfer 354、decoded 4096、RT encodedBodySize 119、decodedBodySize 4096 |
| slowLong / slowShort | 资源完成 2234.12ms，settle 2237.93ms；资源完成 196.12ms，settle 197.46ms；两次 load 分别在 17.92ms 与 30.77ms 触发 |
| tls | 主文档 connect 0–3.324ms、TLS 0–3.311ms；顺序 fetch 复用连接；RT `connectStart=secureConnectionStart=fetchStart` |
| dns | `probe.localhost` 首次 dns 0.136ms、connect 0.139ms；第二次 dns/connect 为 -1 且复用；RT `connectStart=fetchStart=16.7` |
| fail | 404 脚本 `failed=true`、`net::ERR_ABORTED`、canceled；连接重置 `net::ERR_EMPTY_RESPONSE`；语法错误与内联异常各 1 条；主世界 `JSON.stringify` 返回 `{"tampered":true}`，主世界看不到探针与 binding，隔离世界仍取得导航与资源 |

## 关键行为发现

- Chrome 131 中未读取响应体的 `fetch` 不会产生 `Network.loadingFinished` 与 Resource Timing 条目。`dataReceived` 仍完整到达。使用 `Content-Length` 与 `dataReceived.encodedDataLength` 的传输完成判定可以结束请求，字节来源需单列。
- OOPIF 的 iframe 文档请求可能在父会话中永远不产生终态。子目标附加后必须把该文档请求标记为 delegated；父帧 Resource Timing 对同一 iframe 文档还会产生一个 `initiatorType=iframe` 的重复视图。
- OOPIF 子会话的 `Runtime.executionContextsCleared` 会清空未按 session 分区的上下文表。探针隔离世界上下文必须按 `(sessionId, frameId)` 保存；正式实现已按此修复并通过跨站 OOPIF 测试。
- 连接复用时 CDP timing 的 dns/connect/ssl 字段为 -1；Resource Timing 将复用字段折叠为 `fetchStart`，仍为非零值。复用判定必须使用 CDP 字段。
- 无 TAO 的跨源 Resource Timing 细项为 0，TAO 允许后恢复。零值不能反推为真实 0 字节或 0 耗时。
- 404 脚本在 Chrome 131 中同时产生响应状态与 `loadingFailed(net::ERR_ABORTED, canceled=true)`。主文档 404 的 `response_status` 仍可报告，资源失败由 `failed_resource_count` 单独统计。
- 主文档 load 可以早于首次绘制。缓存页在 load 与网络静默后仍未产生 paint 条目，等待两个 animation frame 后获得 FP/FCP/LCP。
- 早于约 500ms 的布局偏移在 headless Chrome 中可能带 `hadRecentInput=true`，CLS 为 0；测试页把主要偏移放在 1s 后。CLS 计算始终排除 `hadRecentInput` 条目。
- 页面主世界劫持 `JSON.stringify`、`performance.getEntriesByType` 与 `PerformanceObserver` 不影响隔离世界探针。`Runtime.addBinding` 的 `executionContextName` 与 `Page.addScriptToEvaluateOnNewDocument` 的 `worldName` 组合下，主世界看不到 binding 与探针状态。
- CDP `loadingFinished.encodedDataLength` 与 Resource Timing `transferSize` 的统计口径不同，gzip 资源分别为 354 与 419 字节。报告必须保留来源，不能混算。

## 未验证项

HTTP/2、HTTP/3、304 再验证、Service Worker、WebSocket、EventSource、分块传输且响应体未消费的 fetch、JavaScript 重定向、bfcache、后台隐藏页面、跨源重定向计时限制、HTTPS 证书错误路径、嵌套超过一层的 OOPIF 资源归并、请求体上传字节。正式实现未对 Resource Timing 缺失的跨源资源做子帧快照回填。

## 正式实现

正式代码位于 `backend/src/capture/web/`，入口：

```rust
pub struct WebCapture;

impl WebCapture {
    pub fn new(executable: impl Into<PathBuf>) -> Self;
    pub async fn capture(
        &self,
        target: &str,
        policy: &ModePolicy,
        cancel: CancellationToken,
    ) -> CaptureOutcome;
    pub async fn capture_in_host(
        &self,
        host: &BrowserHost,
        target: &str,
        policy: &ModePolicy,
        cancel: CancellationToken,
    ) -> CaptureOutcome;
}
```

`capture` 自行启动并关闭 Chrome；`capture_in_host` 复用调用方 `BrowserHost`，每次采集创建独立 BrowserContext，结束后释放上下文。`capture` 返回 `CaptureOutcome`，样本遵循 `contracts/metrics.json` 的 website.* 定义与 `measurement` 规则。

正式探针使用 `page.add_init_script_in_world` 与 `host.add_binding`，快照与渲染屏障通过 `Runtime.evaluate` 的隔离世界 `contextId` 执行。quick 在导航结束后立即采样；full 在导航结束后等待契约的 1000ms 观察静默窗口，并在静默结束时执行渲染屏障。超时、取消、404、OOPIF 委托与资源计数规则与实验一致。`resource_count` 排除主文档并包含 iframe 文档与子资源；未附加子会话的 iframe 资源不计为可报告资源。

真实 Chrome 集成测试位于 `backend/src/capture/web/tests.rs`，使用 `tests/fixtures` 服务覆盖 quick、full、重定向、iframe、失败资源、取消与超时，并包含一个 `127.0.0.1` 到 `127.0.0.2` 的跨站 OOPIF 资源计数用例。运行：

```bash
cd backend
cargo test capture::web::tests
```

本次运行 4 个测试全部通过，覆盖 90 条实验断言与正式契约校验。
