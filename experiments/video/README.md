# 视频采集验证实验

本目录用于验证 NetPulse Video 采集方案的可观测证据、字节归因与事件聚合口径。实验只使用本地生成的媒体与本地测试页面，不访问平台登录态，不获取 DRM 许可，不修改 `backend/` 与 `frontend/`。

## 目录

- `src/generate-media.mjs`：用 ffmpeg 生成随帧变化的本地媒体与 HLS fMP4 分片。
- `src/server.mjs`：本地测试服务器，提供 Range、限速、卡顿脚本、重定向、MSE 分片、iframe 页面与访问日志。
- `src/cdp.mjs`：Chrome 启动、CDP 会话管理、Target 自动附加、网络事件记录与探针数据收集。
- `src/probe.js`：注入到每个文档的探针，采集媒体事件、`requestVideoFrameCallback`、MSE/Blob 钩子、fetch/XHR 与资源计时。
- `src/scenarios.mjs`：11 个场景的执行步骤。
- `src/analyze.mjs`：请求分类、元素归属、播放时间线、指标计算、缺失原因与校验。
- `src/run.mjs`：运行全部场景，写入 `results/experiments.json` 与 `results/summary.md`。
- `results/summary.md`：本次实测结果摘要。
- `results/experiments.json`：完整实测证据，包含逐请求记录、元素证据、服务器日志与校验明细。

## 运行

环境要求：Chrome 131（`/home/fjgt/.local/bin/google-chrome`）、ffmpeg、Node 24。

```bash
cd experiments/video
node src/run.mjs
```

首次运行会生成媒体到 `.generated/`。重新生成媒体：

```bash
node src/generate-media.mjs
```

单独启动测试页面：

```bash
node src/server.mjs
```

## 测试媒体与页面

| 媒体 | 内容 | 用途 |
| --- | --- | --- |
| `main.mp4` | 8s、640x360、25fps、H.264/AAC、画面含帧号与时间 | 直接播放、多元素、自动播放、MSE 源、Blob、iframe、重定向 |
| `preview.webm` | 4s、160x90、15fps、VP9 | 预览元素、缓存场景 |
| `ad.webm` | 6s、320x180、25fps、VP9 | 广告元素 |
| `stall.mp4` | 10s、1280x720、25fps、约 2.6 Mbps | 慢速响应与再缓冲 |
| `seek.mp4` | 20s、960x540、25fps、约 1.1 Mbps | 暂停、恢复、跳转、取消 |
| `mse/init.mp4`、`mse/seg-*.m4s` | 8s、4 个分片、H.264/AAC fMP4 | MSE 分片播放 |

测试页面覆盖：直接播放、主内容+广告+预览+隐藏元素、慢速响应、自动播放限制、暂停与跳转、MSE、Blob、同源与跨源 iframe、重定向、取消、缓存复用。

每个场景使用独立媒体 URL 查询参数，避免 Chrome 媒体缓存跨场景续传。缓存场景故意复用同一 URL，用于观察第二次播放的缓存命中。

## 网络采集口径

### 去重与字节

- 请求键使用 `(target session, requestId)`。`requestId` 在单个 CDP 会话内唯一，跨 iframe 目标存在重复取值。
- 重定向复用同一个 `requestId`。只统计最终响应的字节；`redirectResponse` 单列，重定向响应体通常为 0。
- 响应体字节使用 `Network.dataReceived.dataLength` 累计。`Network.loadingFinished.encodedDataLength` 包含响应头，实测比响应体多 225 字节左右；未完成请求的 `encodedDataLength` 为 `null`。
- 取消请求按 `dataReceived` 已收到的字节统计，并记录 `loadingFailed.canceled` 与 `errorText`。
- 服务器侧按 `Host + path + query + Range` 一对一匹配访问日志，与 CDP 响应体、文件大小核对。

实测：直接播放场景的 CDP 响应体、服务器写入字节、文件大小均为 1,310,275；`loadingFinished` 为 1,310,500，响应头开销 225 字节。

### 请求分类

| 分类 | 判定 | 是否计入主内容媒体字节 |
| --- | --- | --- |
| `media_payload` | `video/*` 响应，或 `type=Media`，或媒体扩展名（`.mp4/.webm/.m4s/.ts` 等），或 MSE fetch+appendBuffer 归属的载荷 | 计入，按元素归属 |
| `manifest` | `.m3u8/.mpd`、`application/vnd.apple.mpegurl`、`application/dash+xml` | 单列 `manifest_bytes` |
| `blob_local` | `blob:` 协议请求 | 不计网络字节，单列本地读取 |
| `license` | 许可端点（`license/widevine/playready/fairplay/clearkey`） | 不计 |
| `non_media` | 页面文档、favicon、HTML 等 | 不计 |
| `unknown` | 无法判定 | 不计，保留记录 |

MSE 分片以 `application/octet-stream` 提供时，仅按 MIME 分类会漏计。本实验用 URL 扩展名、`type=Fetch`、探针 `fetch` 记录与 `SourceBuffer.appendBuffer` 记录联合判定，4 个分片与 init 均归为 `media_payload`。

## 播放证据与定义

### 首帧

首帧证据为 `requestVideoFrameCallback` 回调：`presentedFrames > 0` 且 `width/height > 0`。探针记录首帧时间、`mediaTime`、呈现帧号、分辨率与最大帧间隔。

自动播放被拦截时，Chrome 仍可能在 `loadeddata` 后呈现首帧。实测 blocked 快照中 `rvfc.count=1`、`paused=true`、无 `playing` 事件，同时已下载 1,310,275 字节。因此 `rvfc.count > 0` 只证明首帧已呈现，起播判定需要 `playing` 事件与时间推进。

### 起播

- `play_request_ms`：调用 `play()` 的时刻。优先取 `resolved=true` 的调用；自动播放场景取手势后的第二次调用。
- `startup_ms`：`play_request_ms` 之后首个 rVFC 回调时刻减去 `play_request_ms`。
- `startup_evidence`：有 rVFC 时为 `rvfc`；rVFC 不可用且有 `loadeddata` 时为 `loadeddata`；未起播时为 `null`。
- 自动播放被拦截且未起播时，`startup_ms` 为 `null`。

### 有效播放与状态

- `playing` 事件出现，且未暂停，`currentTime` 推进或 rVFC 呈现帧增长，判定为 `played`。
- `play()` 拒绝为 `NotAllowedError` 且没有 `playing` 事件，判定为 `blocked`。
- 媒体错误判定为 `failed`；没有播放调用与播放证据判定为 `not_started`。
- `play_success` 在 `played` 时为 `true`。

### 卡顿与再缓冲

- 再缓冲定义：首次 `playing` 之后，在非暂停、非 seeking 状态出现 `waiting`，到下一次 `playing` 的区间。
- 首次 `playing` 之前的 `waiting` 属于初始缓冲，计入起播过程，不计入再缓冲。
- `pause`、`seeking`、`seeked`、`ended`、`emptied`、`abort`、`error` 会关闭当前播放或再缓冲区间；暂停与跳转区间不计播放时长，也不计再缓冲。
- `stalled` 事件表示网络取数停顿，单独记录，不计入再缓冲次数。
- `active_play_ms` 为处于 `playing` 状态的墙钟时长，剔除暂停、再缓冲与跳转。
- `rebuffer_ratio = rebuffer_ms / (active_play_ms + rebuffer_ms)`。
- rVFC 最大帧间隔作为再缓冲的交叉证据；文档不可见时 rVFC 间隔会受节流影响，`document_hidden` 会进入 `invalid_reasons`。

实测 stall 场景：`rebuffer_count=1`、`rebuffer_ms=2732`、rVFC 最大间隔 2775.7ms；`active_play_ms=2243`。

### 暂停、跳转、结束、取消

- 暂停：`pause()` 后 `currentTime` 增量 0.004s，rVFC 帧数增量 0；暂停区间不计入 `active_play_ms`。
- 跳转：`currentTime=15` 触发 `seeking/seeked`，Chrome 发出 `Range: bytes=2097152-` 的新 206 请求；跳转区间不计入再缓冲。实测 `currentTime=16.08`、`seeks=1`、`rebuffer_count=0`。
- 结束：`ended` 事件出现，`currentTime` 到达媒体时长；`ended=true`、`status=completed`。
- 取消：`pause + removeAttribute("src") + load()` 后出现 `abort`、`emptied`，CDP 记录 `loadingFailed.canceled=true`、`errorText=net::ERR_ABORTED`，`ended=false`。实测收到 245,760 字节，文件大小 3,033,072，服务器侧连接中止。

### 自动播放

测试启动参数为 `--autoplay-policy=document-user-activation-required`。未静音 `play()` 返回 `NotAllowedError`；静音播放允许；CDP 真实点击按钮后第二次 `play()` 成功。被拦截时已下载 1,310,275 字节，首帧已呈现，播放状态仍为暂停。该场景在 `missing_reasons` 中保留 `autoplay_blocked`。

## 主内容选择算法

输入为各文档中的视频元素证据。元素键使用 `文档实例 + 元素 ID`；探针的元素 ID 只在单个文档内唯一，跨 iframe 直接使用元素 ID 会产生冲突。

候选条件：

1. 元素面积大于 0，`maxIntersectionRatio > 0`。
2. 存在播放证据：`playing` 事件，并且 rVFC 呈现帧大于 0 或 `currentTime` 大于 0.05。
3. 排除广告标记：`data-ad` 容器、标签、URL 路径或祖先属性匹配 `ad/ads/advert/sponsor/promo/preview`。

评分：

```text
score = width * height * (0.25 + maxIntersectionRatio) * (0.5 + 0.5 * min(1, rvfc.count / 30))
```

按 `score`、rVFC 帧数、元素键排序。得分接近的多个候选标记 `selection_ambiguous=true`。

实测多元素场景选择 `main`：主内容 1,310,275 字节、广告 218,934 字节、预览 62,742 字节、隐藏元素 0 字节且无播放证据。广告与预览被排除，未计入主内容字节。

iframe 场景中两个主内容 iframe 的几何与播放证据相同，`selection_ambiguous=true`。跨源 iframe 的视频元素坐标位于 iframe 视口内，主内容选择需要父文档中的 iframe 几何与广告上下文。

同一 URL 被多个播放元素共享时，请求可能被浏览器合并或缓存复用。时间窗口内只有一个元素存在时，按元素注册时间可以归属到实际发起元素；多个元素同时存在时，标记 `shared_resource`，请求只计一次字节。

## 事件聚合算法

对每个主内容元素维护以下状态：

1. `playing`：关闭再缓冲区间，开启活跃播放区间；首次出现时记录起播。
2. `waiting`：关闭活跃播放区间；若已起播、未暂停、未跳转且未结束，开启再缓冲区间并增加次数。
3. `pause`、`seeking`、`ended`、`emptied`、`abort`、`error`：关闭活跃播放与再缓冲区间。
4. `seeked`：记录跳转完成；后续 `playing` 重新开启活跃播放。
5. `ended`：标记结束；`abort/emptied` 且此前有 `playing` 时标记取消。

输出字段：`startup_ms`、`rebuffer_count`、`rebuffer_ms`、`active_play_ms`、`rebuffer_ratio`、`observed_fps`、`dropped_frames`、`decoded_frames`、`duration_ms`、`ended`、`canceled`、`state`、`startup_evidence`、`validity`、`invalid_reasons`、`missing_reasons`。

`observed_fps` 使用 rVFC `presentedFrames` 增量除以 `active_play_ms`；实验全程 `playbackRate=1`，未调整倍速。直接播放场景观测 24.75 fps（25fps 内容）；预览内容 15fps，缓存场景观测 14.93 fps。

## MSE 归因

探针在文档开始时包裹以下接口：

- `URL.createObjectURL`：记录 MediaSource 与 Blob 的 blob URL。
- `MediaSource.prototype.addSourceBuffer`：建立 MediaSource 与 SourceBuffer 的对应关系。
- `SourceBuffer.prototype.appendBuffer`：记录每次追加的字节数与时间。
- `window.fetch`、`XMLHttpRequest`：记录请求 URL、状态、`Content-Length` 与响应 URL。

归因路径：网络请求 URL 匹配探针 fetch 记录，MediaSource 的 blob URL 匹配元素 `currentSrc`，从而把分片字节归属到元素。`init.mp4` 与分片均计入媒体载荷；`.m3u8` 计入 `manifest_bytes`。

实测 MSE 场景：init 1,355 字节 + 4 个分片 907,393 字节 = 908,748 字节；追加字节 908,748；网络媒体载荷 908,748；清单 259 字节；`segment_count=5`；分片 MIME 为 `application/octet-stream`，仍被正确分类。网络字节与追加字节在无预取、无取消、单码率场景相等；存在预取、重复下载、取消或码率切换时，两者分别统计，分别报告。

当前探针的 fetch 记录没有直接绑定到具体 MediaSource。单 MediaSource 场景可以精确归属；多 MediaSource 并存时，应通过播放器侧调用栈、URL 规则或包装 loader 建立 fetch 到 MediaSource 的映射，否则标记 `bytes_unattributed_mse`。

## Blob 归因

实测发现 Chrome 131 会为 `blob:` 媒体源额外产生一条 CDP 媒体请求：

- `fetch('/media/main')`：真实网络下载 1,310,275 字节。
- `blob:` 请求：`type=Media`、`status=206`、`dataLength=1,310,275`、`loadingFinished.encodedDataLength=0`，服务器无对应请求。

该 `blob:` 请求是本地读取，必须分类为 `blob_local` 并从网络字节中排除。主内容 `media_payload_bytes` 置为 `null`，缺失原因记录 `bytes_unattributed_blob`；下载总量在证据中单列（`blob_download_total`，按 Blob 大小与 fetch 响应体匹配）。播放期间没有新增网络请求。

## 缓存与部分响应

缓存场景中同一 URL 播放两轮，两轮均到达 `ended`：

- 服务器只收到 1 次 `/media/cached` 请求，响应体 62,742 字节。
- 第一轮元素归属 62,742 字节；第二轮元素归属 0 字节，`bytes_from_cache=true`，`missing_reasons` 包含 `bytes_from_cache` 与 `resource_timing_unavailable`。

Chrome 媒体缓存还可能在后续页面或元素上从已缓存偏移续传。本实验在多个场景发现相同 URL 的后续请求从 `bytes=360448-` 等偏移开始。每个场景使用唯一媒体 URL 后，首次请求从 `bytes=0-` 开始。采集器应按实际 `dataLength` 统计网络字节，并把缓存前缀导致的缺失记录为 `bytes_from_cache`。

## DRM 可观测边界

可观测项：

- 加密媒体分片的网络请求、状态码、响应头、传输字节。
- 清单与许可请求的分类。许可请求单列为 `license`，不计入媒体载荷字节。
- 元素的播放状态、`currentTime`、`ended`、`readyState`、错误码。
- 浏览器暴露的 rVFC 时间与帧元数据。
- 元素是否存在 `mediaKeys`，据此记录 `drm_protected`。

不可观测项：

- 解密后的帧内容、密钥材料、受保护内容的身份与画面质量。
- 许可请求与解密后的媒体播放之间的语义绑定。
- 硬件 DRM 管线下帧呈现行为的完整细节。

本实验不请求 DRM 许可，不使用受保护内容，只记录 EME API 是否存在。DRM 场景下的字节统计基于网络元数据；许可请求与加密媒体分片分别计数。

## 缺失原因

| 原因码 | 触发条件 |
| --- | --- |
| `autoplay_blocked` | `play()` 被 `NotAllowedError` 拒绝 |
| `no_first_frame` | 状态为 blocked/failed 且 rVFC 帧数为 0 |
| `rvfc_unavailable` | 浏览器不支持 `requestVideoFrameCallback` |
| `document_hidden` | 文档不可见，rVFC 与播放计时受节流影响 |
| `bytes_from_cache` | 媒体前缀来自缓存，网络字节小于实际播放媒体 |
| `bytes_unattributed_mse` | MSE 载荷无法归属到元素 |
| `bytes_unattributed_blob` | Blob 播放的媒体字节无法按播放消费归因 |
| `shared_resource` | 同一 URL 被多个播放元素共享，字节无法唯一归属 |
| `canceled_partial` | 取消导致请求中止，字节不完整且未到达 ended |
| `drm_protected` | 元素存在 mediaKeys |
| `codec_unsupported` | 媒体错误码 4 |
| `resource_timing_unavailable` | 主媒体请求缺少 Resource Timing，DNS/TCP 置空 |
| `window_closed` | 采集窗口在播放结束前关闭，字段未采集 |

## 与契约字段的对应

指标 ID 使用 `video.` 前缀：

`video.dns_ms`、`video.tcp_ms`、`video.http_status`、`video.startup_ms`、`video.media_payload_bytes`、`video.manifest_bytes`、`video.segment_count`、`video.download_rate_bytes_per_second`、`video.rebuffer_count`、`video.rebuffer_ms`、`video.active_play_ms`、`video.rebuffer_ratio`、`video.observed_fps`、`video.dropped_frames`、`video.decoded_frames`、`video.duration_ms`。

- `video.duration_ms` 取媒体元素 `duration * 1000`；播放观测窗口使用 `video.active_play_ms`。
- `video.dns_ms`、`video.tcp_ms` 取首个主内容媒体载荷请求的 Resource Timing 域名查询与连接耗时；本机 127.0.0.1 场景实测为 0。
- `video.http_status` 取首个主内容媒体载荷请求的 CDP 响应状态码。
- Blob 场景媒体字节为 `null` 并记录 `bytes_unattributed_blob`；跨源缺少 Timing-Allow-Origin 时 DNS/TCP 为 `null` 并记录 `resource_timing_unavailable`。
- `Attempt.status` 取 `running | completed | failed | cancelled`；`Attempt.playback` 包含 `state`、`play_success`、`ended`、`canceled`、`startup_evidence`；`Attempt.validity` 取 `valid | invalid` 并附 `invalid_reasons`。

## 实测结果

完整数字见 `results/summary.md`。本轮 11 个场景的校验全部通过，关键结果：

| 场景 | 结果 |
| --- | --- |
| direct | 起播 61.7ms；媒体 1,310,275 字节，与服务器、文件大小一致；观测 24.75 fps；到达 ended |
| multi | 选择 main；main 1,310,275、ad 218,934、preview 62,742、hidden 0 字节 |
| stall | 再缓冲 1 次、2,732ms；rVFC 最大间隔 2,775.7ms |
| autoplay | 未静音 play() 拒绝；下载 1,310,275 字节、首帧 1 帧但暂停；点击后起播 |
| pause-seek | 暂停 0.004s 时间增量、0 帧增量；跳转至 16.08s，产生 `bytes=2097152-` 请求；无再缓冲计数 |
| mse | 网络与追加均为 908,748 字节；清单 259 字节；5 段；octet-stream 分片正确分类 |
| blob | fetch 1,310,275 字节；blob 本地读取 1,310,275 字节不计网络；主内容字节为 null |
| iframe | 3 份文档、2 个 target、2 个 session、2 个 origin；7 个请求键唯一；2 个主内容请求分别位于两个 target |
| redirect | 302 响应体 0；最终 206 响应体 1,310,275，只计一次 |
| cancel | `net::ERR_ABORTED`；245,760 字节后中止；`ended=false`、`canceled=true` |
| cache | 两轮播放均结束；服务器 1 次请求 62,742 字节；第二轮 0 字节并记录缓存原因 |

实验环境为本机回环地址，起播与下载速率反映本机条件。公网环境的数值需要在实际网络中重新采集。

## 对 `backend/src/capture/video/**` 的实现建议

1. 网络层使用 CDP `Network` 域按 `(target session, requestId)` 聚合：`requestWillBeSent` 记录 URL、类型、初始化栈与 Range；`responseReceived` 记录 MIME、状态、缓存标记与 timing；`dataReceived` 累计响应体；`loadingFinished` 记录最终编码长度；`loadingFailed` 记录取消与错误。
2. 分类器使用响应 MIME、请求类型、URL 扩展名、探针 fetch 记录与 MSE 追加记录联合判定；`m3u8/mpd` 进入清单字节；`blob:` 进入本地读取；许可端点单独分类；页面与静态资源进入非媒体。
3. 对每个 target 注入文档级探针；使用 `Target.setAutoAttach(flatten=true, waitForDebuggerOnStart=true)` 覆盖跨源 iframe，并在放行前注入脚本。元素键使用文档实例加元素 ID。
4. 起播与卡顿使用媒体事件与 rVFC 证据，`stalled` 仅作网络取数停顿记录；再缓冲排除初始缓冲、暂停与跳转区间。
5. 主内容选择使用可见面积、交集比例、播放证据与广告标记；跨 iframe 主内容需要父文档几何；共享 URL 只计一次并标记。
6. MSE 场景记录网络字节与追加字节，二者分别输出；Blob 场景主内容网络字节置空并记录下载总量与本地读取；缓存复用记录 `bytes_from_cache`。
7. quick 模式在首个呈现帧后观察 5s 或到 ended；full 模式观察到 ended 或 60s 超时；两种模式使用同一套字段与口径，未到达字段置空并记录缺失原因。
8. 当前实现中的 `SegmentLoaded` 在请求开始时以 0 字节上报、卡顿依赖 `currentTime` 采样、媒体 URL 关键词筛选会漏掉 octet-stream 分片；实现迁移时按上述证据源替换。

## 限制

- 实验不访问平台登录态，不获取 DRM 许可，不使用受保护内容。
- 跨源 iframe 主内容的几何需要父文档映射；本实验只验证目标级网络采集与文档级播放证据。
- 多 MediaSource 并存时，fetch 到 MediaSource 的映射需要播放器侧配合。
- 本机回环环境下的 DNS/TCP 为 0，起播与下载速率不反映公网条件。
- rVFC 在文档不可见时受节流影响，相关样本标记 `document_hidden` 并进入无效原因。
