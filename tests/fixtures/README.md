# 本地集成测试样本

`tests/fixtures` 提供可启动、可停止、可对账的本地 HTTP 服务，用于网页采集与视频采集的集成测试。页面和媒体只引用该服务的本地路由。控制接口供测试读取请求记录与修改响应行为，只监听回环地址且没有认证。

## 环境

- Node 24；本环境为 v24.23.0。
- Chrome 131；本环境为 `/home/fjgt/.local/bin/google-chrome`，HeadlessChrome/131.0.0.0。
- ffmpeg；本环境为 8.0.1，需包含 libx264 与 aac 编码器。首次启动时生成 MP4，缺失文件或清单失效时重新生成。
- 可选工具：curl、jq。

## 启动与停止

前台启动：

```bash
node tests/fixtures/server.mjs --port 4310
```

监听成功后输出一行：

```text
fixture server listening url=http://127.0.0.1:4310 pid=12345
```

推荐使用随机端口并写入状态文件，避免与其他实验冲突：

```bash
node tests/fixtures/server.mjs --port 0 \
  --state-file tests/fixtures/.generated/server.json
```

状态文件包含 `pid`、`host`、`port`、`url`、`startedAt`。向其进程发送 `SIGINT` 或 `SIGTERM` 即可停止，或执行 `kill "$(jq -r .pid tests/fixtures/.generated/server.json)"`。停止时服务关闭监听与现有连接，并删除状态文件。

| 选项 | 默认值 | 说明 |
| --- | --- | --- |
| `--port` | `4310` | 监听端口；`0` 由系统分配。环境变量 `FIXTURE_PORT`。 |
| `--host` | `127.0.0.1` | 监听地址。环境变量 `FIXTURE_HOST`。 |
| `--media-dir` | `.generated/media` | 媒体生成目录，位于 `tests/fixtures` 下。环境变量 `FIXTURE_MEDIA_DIR`。 |
| `--state-file` | 无 | 监听成功后写入启动信息，退出时删除。 |
| `--help` | 无 | 输出选项说明。 |

Node 测试可直接导入：

```js
import { startFixtureServer } from './tests/fixtures/server.mjs';

const fixture = await startFixtureServer({ port: 0 });
console.log(fixture.url);
await fixture.stop();
```

`tests/fixtures/fixture-process.mjs` 提供子进程启动和停止函数，解析启动输出中的 URL 与 pid。Rust 集成测试可用 `Command::new("node").args([...])` 启动同一入口，从标准输出读取 `fixture server listening url=...`，或读取状态文件。端口必须由调用方传入；服务地址由实际端口决定。

生成的媒体、状态文件、日志和 Chrome 用户目录都位于 `tests/fixtures/.generated/`，该目录已由 `tests/fixtures/.gitignore` 忽略。

## 媒体生成

服务启动时检查 `.generated/media/manifest.json` 与文件大小，缺失或不一致时串行调用 ffmpeg 生成四个 H.264/AAC MP4，并原子写入清单。清单通过 `/__control/media` 返回；测试应以其中的 `bytes` 与时长为准。

| id | 路由 | 时长 | 分辨率 | fps | 当前环境字节数 |
| --- | --- | --- | --- | --- | --- |
| `ad` | `/media/ad.mp4` | 4s | 320x180 | 20 | 48739 |
| `feature` | `/media/feature.mp4` | 12s | 640x360 | 24 | 1039736 |
| `feature-b` | `/media/feature-b.mp4` | 8s | 480x270 | 15 | 436157 |
| `landing` | `/media/landing.mp4` | 6s | 640x360 | 24 | 98067 |

视频画面来自 ffmpeg 的移动测试图，音轨为不同频率的正弦波。编码参数变化会改变字节数，测试运行时应读取清单。

## 控制接口

所有 `/__control/*` 请求只用于测试，不计入请求记录；默认只监听回环地址。

| 方法与路径 | 行为 |
| --- | --- |
| `GET /__control/health` | 返回 `ok`、`pid`、`host`、`port`、`url`、`startedAt`、`now`、当前配置、记录数、活动请求数和媒体片段数。 |
| `GET /__control/media` | 返回媒体清单，包含每个片段的 `id`、`path`、`bytes`、时长、分辨率、fps、编码器。 |
| `GET /__control/requests` | 请求记录列表。过滤参数：`since`、`limit`（默认 1000，最大 10000）、`kind`、`path`、`pathPrefix`、`status`、`active`（`1` 活动，`0` 已完成）。返回 `requests`、`count`、`total`。 |
| `GET /__control/requests/<id>` | 单条记录；不存在返回 404。 |
| `GET /__control/stats` | 记录数、活动请求数、正文总字节、按 `kind` 与 `status` 汇总的数量和字节。 |
| `POST /__control/config` | 接受 `{ "delayMs": 0, "throttleBytesPerSecond": 0 }` 的子集；`delayMs` 范围 0 到 60000；`throttleBytesPerSecond` 为 0 或不小于 1024；返回应用后的配置。未知字段返回 400。 |
| `POST /__control/reset` | 清空请求记录并将配置恢复为 0；请求编号继续递增。 |

请求级覆盖：

- 任意非控制路由支持 `?delay=<毫秒>`，覆盖全局延迟。
- 非控制路由支持 `?rate=<字节每秒>`，覆盖全局节流；0 表示不节流，正数不小于 1024。
- 延迟在发送响应头之前生效。全局配置对后续请求生效；`reset` 同时清除记录和全局配置。

记录字段：

| 字段 | 含义 |
| --- | --- |
| `id`、`sequence` | 请求编号 `r-000001` 形式，以及递增序号；控制请求不占用编号。 |
| `method`、`url`、`path`、`query`、`kind` | 请求方法与路径；`kind` 为 `document`、`style`、`script`、`image`、`media`、`data`、`text` 或 `other`。 |
| `status`、`headersSent` | 计划或已发送的状态码；响应头是否发出。 |
| `contentLength`、`declaredContentLength` | 本响应声明的正文长度。 |
| `bytesSent` | 已交给 Node HTTP 响应流的正文字节数，头部不计入。 |
| `requestedRange`、`range`、`contentRange` | 客户端 Range 头、服务端响应的范围与 `Content-Range`。 |
| `redirectTo` | 重定向响应的 `Location`。 |
| `delayMs`、`throttleBytesPerSecond` | 本次请求生效的延迟和节流参数，含全局配置与查询覆盖。 |
| `startedAt`、`finishedAt`、`durationMs` | 服务端接收请求、完成响应或连接关闭的时间，单位为毫秒。 |
| `completed`、`aborted`、`truncated` | 正常完成、客户端中断、服务端故意截断。 |
| `request.destination`、`request.referer`、`request.userAgent` | 请求的 `Sec-Fetch-Dest`、`Referer`、`User-Agent`，缺失时为 `null`。 |

每条非控制响应都带有 `x-fixture-request-id` 响应头，值与记录中的 `id` 相同。所有响应设置 `Cache-Control: no-store`，不启用压缩，正文长度由 `Content-Length` 声明。

字节计数对应三种结果：

- 正常完成：`completed=true`，`bytesSent` 等于 `contentLength`；媒体 Range 响应的 `contentLength` 等于实际返回的区段长度。
- 客户端中断：`completed=false`、`aborted=true`；`bytesSent` 为关闭前已交给响应流的字节数，可能小于 `contentLength`。
- 截断样本：`truncated=true`、`completed=false`、`aborted=false`；`bytesSent` 等于 `send`，`contentLength` 等于 `length`。

媒体支持单段 `Range`：`bytes=start-end`、`bytes=start-`、`bytes=-suffix`。越界或不可满足的 Range 返回 416 和 `Content-Range: bytes */<size>`，多段 Range 也返回 416。节流分块大小为 `clamp(rate/4, 1024, 16384)` 字节，首块立即发送；完整读取耗时近似 `(bytesSent - chunkSize) / rate`。

页面中的媒体 URL 使用 `page` 查询键区分来源，例如 `/media/feature.mp4?page=replace`。同一浏览器会话在不同文档间复用已加载的媒体时，服务端可能看不到第二次请求；测试核对媒体请求时应同时匹配 `path` 与 `query`，或在同一浏览器配置下使用不同查询键。

## 页面内观测接口

每个页面在 `<head>` 内先安装采集脚本，再加载其他资源。页面提供 `window.__fixture`：

| 成员 | 含义 |
| --- | --- |
| `loaded` | 窗口 `load` 事件是否已触发。 |
| `snapshot()` | 返回当前可序列化快照，包含页面路径、`loaded`、LCP、CLS、布局偏移、长任务、资源计时、错误、事件、fetch 结果、视频记录、iframe 路径与导航计时。 |
| `lcpEntries`、`lcp()` | LCP 观察器条目；`lcp()` 取最后一条的 `startTime`，无条目时为 `null`。 |
| `layoutShifts`、`cls()` | 布局偏移条目；`cls()` 按 1 秒间隔、最长 5 秒的会话窗口取最大值，并排除 `hadRecentInput` 条目。 |
| `longTasks` | 长任务条目的 `name`、`startTime`、`duration`。 |
| `resources` | 当前文档的资源计时条目，含 `name`、`initiatorType`、`startTime`、`responseEnd`、`transferSize`、`encodedBodySize`。iframe 子文档及其资源不计入顶层文档的此数组。 |
| `errors` | 资源加载错误、窗口错误、未处理 Promise 拒绝；页面脚本捕获的 fetch 错误记录在 `fetches`。 |
| `fetches` | 失败样本页的 fetch 结果，含 `name`、`url`、`status`、`ok`、`bytes` 或 `error`。 |
| `pageData` | 场景专用数据，如注入时刻、替换原因、iframe 路径、节流参数。 |
| `trackVideo(id)`、`videos` | 视频记录，含 `srcHistory`、`events`、每 200ms 的 `samples`、`errors`，以及 `live` 当前状态。 |
| `navigation` | 顶层文档的 `startTime`、`responseStart`、`domContentLoadedEventEnd`、`loadEventEnd`、`transferSize`、`duration`。 |

页面快照中的时间使用 `performance.now()`，`timeOrigin` 与 `startedAt` 可用于换算。服务端记录使用 Unix 毫秒时间戳，关联两边时使用各自相对时间与请求顺序。

## 页面样本

下表“观测事实”中的数值下限是核对脚本的断言条件；括号内为本机 Chrome 131 的一次实测值。

| 路径 | 行为 | 预期观测事实 |
| --- | --- | --- |
| `/index.html`、`/` | 样本导航目录。 | 只有文档请求；不加载样式、脚本或图片。 |
| `/site/standard.html` | 文档、`base.css`、`app.js`、`logo.png`。 | 服务端记录 4 条 200 且全部完成，`bytesSent` 等于各自 `contentLength`；`__fixture.loaded=true`，`resources` 含三个静态资源；`loadEventEnd` 为正。实测 `loadEventEnd` 343 到 422ms。 |
| `/site/slow.html` | `slow.css?delay=1200`、`slow.js?delay=1800`、`slow.png?delay=2400`。 | 三条记录 `delayMs` 分别为 1200、1800、2400，全部 200 且完成；`loadEventEnd` 不小于 2000ms。实测 2419 到 2440ms。 |
| `/site/failures.html` | `missing.css`、`missing.js`、`missing.png` 为 404；fetch `/assets/error.js` 为 500；fetch `/assets/truncated.bin?length=8192&send=2048` 被服务端在 2048 字节后截断。 | `fetches` 两条：`serverError` 的 `status=500`、`ok=false`；`truncated` 的 `status=0`、含非空 `error`（实测 `TypeError: Failed to fetch`）。`errors` 至少 3 条资源错误。服务端 3 条 404、1 条 500；截断记录 `truncated=true`、`completed=false`、`aborted=false`、`bytesSent=2048`、`contentLength=8192`。 |
| `/site/redirect/start` | 302 到 `/site/redirect/step`，302 到 `/site/redirect/final.html`，终点页含 `logo.png?redirect=1`。 | 最终 `location.pathname=/site/redirect/final.html`；服务端按顺序记录 302、302、200，前两条 `redirectTo` 为下一跳；终点页图片为 200。 |
| `/site/iframes.html` | 顶层包含 `frame-parent.html`，其内包含 `frame-child.html`；两页各加载 `logo.png?frame=parent` 与 `logo.png?frame=child`。 | `pageData.frames.parentPath=/site/frame-parent.html`、`childPath=/site/frame-child.html`；服务端有两条 iframe 文档，子文档的 `request.referer` 以父文档 URL 结尾，另有两条 logo 请求。 |
| `/site/dynamic.html`、`?inject=<ms>` | 延迟后插入 160px 横幅、`dynamic.png?delay=150` 与动态脚本 `dynamic.js?delay=100`；默认 900ms。 | `pageData.injectedAt` 不小于注入延迟；LCP 条目含 `id=dynamic-image`；`cls > 0.02`；服务端图片请求相对文档请求晚至少 300ms（默认延迟下约 900ms）。实测默认值：`injectedAt=912ms`、`cls=0.1058`。`?inject=400` 时偏移条目会带 `hadRecentInput=true`，`cls()=0`；需要观测 CLS 时使用不小于 600ms 的注入延迟。 |
| `/site/lcp.html` | `lcp.png?delay=260`，图像尺寸在 HTML 中预留。 | 最后一条 LCP 条目 `id=lcp-image`、`tag=IMG`、URL 含 `/assets/lcp.png`；`lcp()` 不小于 250ms；`cls < 0.01`。实测 LCP 291.9 到 337.3ms。 |
| `/site/cls.html` | 600ms 后在内容顶部插入 160px 横幅。 | `pageData.shiftAt` 不小于 550ms；`layoutShifts` 含 `hadRecentInput=false` 且值大于 0 的条目；`cls > 0.02`。实测 `cls=0.1063`。 |
| `/site/long-tasks.html` | 300ms 起阻塞 220ms，900ms 起阻塞 380ms。 | `longTasks` 至少 2 条；至少一条不小于 180ms、至少一条不小于 300ms；`pageData.longTaskPlan` 为 `{ durations: [220, 380], startOffsets: [300, 900] }`。实测 220ms 与 380ms。 |
| `/site/metrics.html` | `lcp.png?delay=200`；700ms 插入横幅；1100ms 阻塞 200ms；1700ms 阻塞 300ms。 | 最后一条 LCP 条目 `id=lcp-image`；`cls > 0.02`；`longTasks` 至少 2 条。实测 LCP 222.2 到 255.0ms、`cls=0.1063`、长任务 2 条。 |

## 视频样本

媒体请求在服务端按路径与查询键记录；浏览器是否完整读取取决于缓冲与中断，`bytesSent` 不超过清单中的文件大小。视频元素自身的播放进度与事件通过 `__fixture.videos[].live` 读取。

| 路径 | 行为 | 预期观测事实 |
| --- | --- | --- |
| `/video/feed.html` | 三个视频：`ad` 为 `/media/ad.mp4?page=feed`，静音自动播放；`feature` 为 `/media/feature.mp4?page=feed`，`preload=metadata`；`lazy` 为 `/media/feature-b.mp4?page=feed`，`preload=none`。按钮 `#play-feature`、`#play-lazy`；`?autoplay=1` 在 300ms 后播放后两个视频。 | 初始 `videos.map(id)` 为 `ad`、`feature`、`lazy`；点击前 `ad` 有媒体请求且 `bytesSent>0`，`lazy` 没有媒体请求；点击后 `feature` 与 `feature-b` 均有请求，`events` 含 `playing`，`live.currentTime` 递增。实测点击后 1 秒左右两个视频的 `currentTime` 均超过 0.4s，媒体记录 4 条。 |
| `/video/replace.html`、`?at=<ms>` | `player` 先加载 `/media/ad.mp4?page=replace`；`#skip`、`ended` 或 `at` 定时器将 `src` 换成 `/media/feature.mp4?page=replace`。 | `pageData.replacedBy` 为 `button`、`ended` 或 `timer`；`srcHistory` 从广告 URL 变为正片 URL；新正片播放，`currentTime` 递增；服务端记录两个媒体路径，且没有 `/video/landing.html` 文档请求。实测 `?at=700` 时 `replacedAt=738ms`、`srcHistory` 长度 2。 |
| `/video/jump.html`、`?auto=<ms>` | `player` 加载 `/media/ad.mp4?page=jump`；`#jump`、`#jump-link`、`ended` 或 `auto` 定时器导航到 `/video/landing.html?from=jump&why=<reason>`。 | 浏览器最终路径为落地页，查询为 `from=jump&why=timer`（定时器）或对应原因；落地页 `pageData.marker=video-landing`，`from` 与 `why` 与查询一致；服务端记录跳转页、落地页和 `/media/landing.mp4`，落地页 `request.referer` 以跳转页 URL 结尾。 |
| `/video/landing.html` | 静音自动播放 `/media/landing.mp4?page=landing`。 | `pageData.marker=video-landing`；`pageData.from`、`why` 来自查询参数；服务端记录落地页文档与媒体请求。 |
| `/video/throttled.html` | `player` 加载 `/media/ad.mp4?page=throttle&rate=32768`，静音自动播放。 | `pageData.throttleBytesPerSecond=32768`；对应媒体记录 `throttleBytesPerSecond=32768`，`bytesSent>0`；完成时 `durationMs` 不小于 `(bytesSent - 8192) / 32768 * 1000 * 0.6 - 100`。实测完整读取 48739 字节，`durationMs=1250`、`completed=true`。浏览器可能因缓冲完成而中断请求，此时使用同一记录中的实际 `bytesSent`；`waiting`、`stalled` 等事件不作固定断言。 |

## 核对脚本

```bash
node tests/fixtures/selfcheck.mjs
CHROME_PATH=/home/fjgt/.local/bin/google-chrome node tests/fixtures/browser-check.mjs
```

两个脚本都启动真实服务子进程，使用 `--port 0`，在 `.generated/` 下写临时状态文件，结束后停止服务并清理。

- `selfcheck.mjs` 不依赖浏览器，覆盖启动与状态文件、页面及静态资源字节、控制请求不入库、重置、404/500、重定向、Range、节流、截断、延迟与非法参数、过滤与统计、停止清理，共 10 项。
- `browser-check.mjs` 启动真实 Headless Chrome 131，通过 CDP 读取页面内观测接口并查询服务端记录，覆盖媒体清单、标准页、慢资源、失败与截断、重定向、iframe、动态注入、LCP、CLS、长任务、综合指标、多视频、广告替换、页面跳转和带宽节流，共 15 项。脚本只访问本地 URL，失败时以非零状态退出。

本机最近一次核对：`selfcheck.mjs` 10 项全部通过；`browser-check.mjs` 15 项全部通过，浏览器为 HeadlessChrome/131.0.0.0。关键实测值：慢资源页 `loadEventEnd` 约 2.42s；LCP 约 222 到 337ms；CLS 约 0.106；长任务 220ms 与 380ms；失败页 fetch 错误为 `TypeError: Failed to fetch`，截断记录 `2048/8192`；节流视频 48739 字节在 1250ms 内完成。

## 限制与接入说明

- 服务默认只绑定回环地址，没有公网域名、端口映射或隧道。本机可用的回环、私网与 Tailscale CGNAT 地址都会被旧版 `validate_url_safety` 拒绝；旧版不能通过 URL 访问这批样本，应在基线中记录拒绝错误并将其归为不可测项。新版测试可直接在服务所在机器启动服务并用回环访问。
- 字节字段统计的是服务端正文写入量，不包含 HTTP 头部。浏览器的 `transferSize` 包含头部或受范围、缓存与中断影响，对账以 `/__control/requests` 中的 `bytesSent`、`contentLength`、Range 字段和媒体清单为准。
- 媒体只提供渐进式 MP4 与单段 Range，不提供 HLS 或 DASH 播放列表；分片读取通过 Range 请求实现。
- 所有页面只引用本地路由，媒体由本机 ffmpeg 生成；测试过程不访问视频平台，也不包含绕过访问控制的逻辑。
- 控制接口没有认证，只用于本机测试；监听地址保持回环。
