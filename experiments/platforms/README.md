# 视频平台浏览器可访问性实验

本目录记录 2027-01-01 15:06–15:14（Asia/Shanghai）使用真实 Chrome 131 对仓库视频平台配置和公开测试媒体的只读检查。实验未修改 `backend/`、`frontend/` 与 `prototype/`，未提交 git。

## 环境与方法

- 浏览器：`/home/fjgt/.local/bin/google-chrome`，`Chrome/131.0.6778.204`（Google Chrome for Testing），`--headless=new`。机器没有 X/Wayland 显示服务。
- 启动参数包含 `--autoplay-policy=no-user-gesture-required`、`--mute-audio`，与仓库 `backend/src/engines/video/browser.rs` 的自动播放设置一致；未修改 User-Agent，未注入 stealth 脚本，未使用代理。
- 每个目标启动全新临时 profile，位于本目录 `.profiles/`，只读访问公开页面；未导入、读取或导出任何真实用户 Cookie；结束后删除 profile。
- 验证码只观察，不拖动、不提交。YouTube 与 Netflix 的结果使用当前机器出口网络，未绕过网络或地区访问控制。
- 平台目标仅由页面自身自动播放产生播放状态，检查程序没有调用 `play()`（`targets.json` 中 `play: false`）；公开媒体目标由程序调用静音 `play()`，记录播放进度。没有保存媒体流或影片文件，结果目录只保存 JSON 与页面截图。
- 浏览器启动参数与仓库配置有两处不同：实验使用 Chrome 131 路径，仓库 `backend/config.toml` 的 `[video_browser].path` 为 `/usr/bin/chromium`；实验未配置持久化 `user_data_dir`。
- 页面状态用 CDP `Runtime.evaluate` 采集，OOPIF 用 `Target.getTargets` 中 `type=iframe` 的目标与附加后的 `Runtime.evaluate` 采集；同进程 iframe 通过 `Page.getFrameTree` 与 `Page.createIsolatedWorld` 采集。网络只记录 URL（去掉查询串）、资源类型、主文档响应状态和媒体请求，不记录请求头、Cookie 或响应体。

## 复现命令

需要 Node.js 22 及以上版本（使用全局 `WebSocket`）和 Chrome 131。实际使用 Node.js 24.23.0。

```bash
node experiments/platforms/check.mjs --all
node experiments/platforms/check.mjs --target bilibili-video
node experiments/platforms/check.mjs --url 'https://example.com/video' --label example --platform example
node experiments/platforms/check.mjs --url 'https://example.com/video' --label example --platform example --play
node experiments/platforms/report.mjs
```

- `--all` 运行 `targets.json` 的全部 13 个目标；`--target` 可重复；`--url` 用于临时入口，`--play` 会让程序调用静音 `video.play()`。
- 每个目标有 `loadTimeoutMs`、`settleMs`，公开媒体另有 `playMs`；每条 CDP 命令有 20 秒超时。实测单目标耗时 6–26 秒。
- 结果写入 `results/<id>.json` 和 `results/<id>.png`；`report.mjs` 生成 `results/summary.json`。
- HLS 与 DASH 页面由本地 HTTP 服务托管，播放器库已固定在 `harness/vendor/`：hls.js 1.5.17（Apache-2.0）与 dash.js 4.7.4（BSD-3-Clause）。页面引用的公开测试流在 `harness/*.html` 中。
- 失败时 `finally` 会关闭 Chrome 并删除本次 profile；本轮结束后 `.profiles/` 不存在。

## 平台观察

主文档、视频元素、iframe/OOPIF、广告、登录与验证码证据见各目标 JSON。页面是否可见由主文档状态、`document.body.innerText` 长度和截图共同记录。

| 目标 | 主文档 | 页面 | 主文档 video 数 | iframe / OOPIF | 页面证据 |
| --- | --- | --- | ---: | ---: | --- |
| youtube-watch | `net::ERR_CONNECTION_RESET` | Chrome 错误页 | 0 | 0 / 0 | `This site can’t be reached`，未进入站点页面 |
| bilibili-video | 200 | 可见 | 1 | 2 / 2 | 视频自动播放至 7.25 秒；播放器提示“登录 免费享高清视频 试看30秒” |
| qq-video | 200 | 可见 | 2 | 4 / 0 | 可见广告层“VIP可关闭该广告”；`video[0]` 为 15.125 秒广告，快照 7.95 秒播放中 |
| youku-video | 200 | 可见 | 2 | 1 / 0 | `video[1]` 为 15.08 秒广告，快照 8.08 秒播放中；`video[0]` 正片 105.16 秒暂停在 0 |
| youku-vip-course | 200 | 可见 | 0 | 0 / 0 | 可见登录层“由于安全原因，请 登录 后继续观看” |
| mgtv-video | 200 | 可见 | 1 | 0 / 0 | 视频自动播放至 8.32 秒；可见广告层 `mango-ad-layer` 等 |
| sohu-video | 200 → 200 | 验证页可见 | 0 | 0 / 0 | 跳转 `/s/captcha/index.html`，标题“验证”，文本“拖动滑块完成拼图” |
| pptv-video | 200 | 可见 | 1 | 1 / 1 | 视频自动播放至 8.16 秒；OOPIF 为 `dfp.suning.com` |
| netflix-home | 403 `text/plain` | 仅“Not Available” | 0 | 0 / 0 | 未获得 Netflix 页面 |

补充观察：

- **youtube**：本机到 `www.youtube.com` 的导航得到 `net::ERR_CONNECTION_RESET`，主文档响应为空，Chrome 错误页可见。该结果发生在传输层，未进入平台页面，页面侧没有广告、登录、验证码或 DRM 证据。仓库对 youtube 未设置 `detect_only`，因此正式引擎会走浏览器路径；需要在能到达 YouTube 的网络上重新采集。真实账号验收需确认地区、登录状态与“Sign in to confirm you’re not a bot”类校验。
- **bilibili**：页面 HTTP 200，标题与视频信息可见，主 frame 有 1 个 `video`（`blob:` MSE）。DOM 有 2 个隐藏的跨域 iframe（`s1.hdslb.com` 的 cols 与 leader-election），对应 2 个 OOPIF，iframe 内 video 数为 0。可见广告位“看火影手游领小电视头像框&材料”；播放器有登录提示，页面有“请先登录或注册”和“试看30秒”。没有出现验证码、地区限制或 DRM 文本；`video.mediaKeys` 为空，网络没有 license 类请求。主播放器位于主 frame，2 个 OOPIF 为辅助 iframe；完整播放与高清画质需要登录。
- **qq（腾讯视频）**：页面 HTTP 200，主 frame 有 2 个 `video`，其中一个为 `blob:` MSE；4 个 iframe 都是同进程 child frame，没有 OOPIF。可见 `.txp_ad` 广告层与“VIP可关闭该广告”，`video[0]` 是 15.125 秒的广告视频并在快照时播放到 7.95 秒；`video[1]` 尚未加载。页面显示登录入口与评论登录提示，没有验证码或地区文本。广告层与会员提示说明完整正片和评论需要相应登录状态，当前 PV 页面的播放状态包含广告。
- **youku**：免费新闻页 HTTP 200，主 frame 有 2 个 `video`；`video[0]` 是 105.16 秒正片，暂停在 0，`video[1]` 是 15.08 秒广告，快照 8.08 秒播放中；页面可见广告层“7秒 开始游戏 广告”。隐藏的登录层文本为“由于安全原因，请 登录 后继续观看”。乐学 VIP 课程页 HTTP 200、video 数为 0，同一登录层变为可见。页面还请求了 `.mp4`、`.m3u8` 与 `.ts` 媒体，登录层和广告层与正片同时存在。没有验证码、地区或 DRM 文本。
- **mgtv（芒果 TV）**：页面 HTTP 200，主 frame 有 1 个 `video`（`blob:` MSE），自动播放到 8.32 秒，时长 4438.12 秒；可见 `mango-ad-layer`、`ad-wrapper` 等广告层，另有空的 `mango-danmu-modal-layer` 对话框。登录提示存在但隐藏，会员提示可见“开通VIP会员”。存在 `.m3u8` 与 `.ts` 媒体请求；没有验证码、地区或 DRM 文本。
- **sohu**：目标 URL 先返回 200 并跳转到另一个 `tv.sohu.com` 地址，随后进入 `/s/captcha/index.html`，标题“验证”，页面文本“拖动滑块完成拼图”“手速太快啦！请拖动滑块完成拼图”。没有 video，页面可见滑块拼图。没有执行验证。该拦截来自页面，不属于传输失败。现有 `classify_playback_failure` 的 captcha 关键词不含“拖动滑块”“滑块”“拼图”“验证”，本轮页面也未出现匹配 `captcha|verify` 的 id/class；按现有代码，该场景会被归入后续的 no_video/unknown 分支。
- **pptv**：有效公开页 HTTP 200，主 frame 有 1 个 `video`（`blob:` MSE），自动播放到 8.16 秒，时长 2462.08 秒。1 个 iframe 为 `dfp.suning.com` 的测量/广告落地页，对应 1 个 OOPIF，video 数为 0。页面没有可见广告、登录墙或验证码。此前选用的 `https://v.pptv.com/show/mzsCgelPvic1g3kY.html` 返回 404 站点错误页，已从 `targets.json` 替换为当前首页可取得且实测 200 的页面；404 属于失效 URL。
- **netflix**：仓库 `[[video_platforms]] netflix` 配置 `detect_only = true`，正式引擎在该模式下跳过浏览器，只做 DNS/TCP/HTTP 探测。浏览器对照访问首页得到 HTTP 403、`text/plain`、正文“Not Available”，没有 video、iframe、登录、验证码或地区说明文本。该结果来自当前出口地址的 HTTP 响应。当前 Chrome 的 EME 检测为 Widevine 可用、PlayReady 与 FairPlay 不可用；由于页面未到达播放器，未观测到 `mediaKeys` 或 license 请求。

### 现有检测模式的代码结论

- `backend/src/engines/video/mod.rs:233-246` 的 detect-only 分支在 `platform_cfg.is_detect_only()` 为真时跳过浏览器，并以 `http_result.error.is_none()` 作为 `play_success`。
- `backend/src/engines/http/mod.rs:163-179` 对所有非重定向 HTTP 响应返回 `error = None`，包括 403；因此 Netflix 的 403 “Not Available” 在现有 detect-only 语义下会被记为 HTTP 探测成功。该成功没有浏览器页面或视频播放证据。
- `backend/src/engines/video/mod.rs:682-745` 的失败分类只看给定页面文本中的关键词；sohu 实际文本不在 captcha 关键词列表中，youku 可见登录层文本“由于安全原因，请 登录 后继续观看”带有空格，也不匹配现有“登录后观看”等连续字符串。分类器需要补充这些文本或改为读取标题/DOM。
- `backend/src/engines/video/hooks/mod.rs:61-64` 与 `backend/src/engines/video/players/generic.rs:57-60` 会遍历并调用所有 `video` 的 `play()`，但 `backend/src/engines/video/hooks/mod.rs:137-150` 的轮询只读 `videos[0]`。本轮 QQ 的 `video[0]` 是广告，优酷的 `video[1]` 是广告、`video[0]` 是正片，页面同时存在多个 video。平台适配需要按平台区分内容视频与广告视频，并处理登录层、广告层与正片播放状态。

### 登录状态与验收入口

| 平台 | 公开入口形式 | 当前配置/适配 | 匿名观测 | 完整播放需要的账号状态 |
| --- | --- | --- | --- | --- |
| youtube | `youtube.com/watch?v=...`、`youtu.be/...` | 浏览器路径，专用 youtube 适配器 | 本机网络失败 | 网络可达；遇到登录/机器人校验时使用持久化已登录 profile |
| bilibili | `bilibili.com/video/BV...`、`av...` | 浏览器路径，专用 bilibili 适配器 | 页面可见，30 秒试看，自动播放 | 登录后验证正片与高清画质 |
| qq | `v.qq.com/x/cover/.../...html` | 浏览器路径，通用 HTML5 适配器 | 页面可见，15 秒广告自动播放，可见登录入口 | 会员内容与评论需要登录；PV 页面需要先过广告 |
| youku | `v.youku.com/v_show/id_....html` | 浏览器路径，通用 HTML5 适配器 | 免费新闻页可见，广告视频播放，正片暂停 | VIP/乐学课程需要登录；可见登录层会阻断正片 |
| mgtv | `www.mgtv.com/b/<id>/<id>.html` | 浏览器路径，通用 HTML5 适配器 | 页面可见，广告层存在，内容自动播放 | 会员节目需要对应登录状态 |
| sohu | `tv.sohu.com/v/<opaque>.html` | 浏览器路径，通用 HTML5 适配器 | 进入滑块验证页，无视频 | 需人工完成滑块并复用持久化 profile |
| pptv | `v.pptv.com/show/<id>.html` | 浏览器路径，通用 HTML5 适配器 | 页面可见，内容自动播放，无可见登录墙 | 本样例无需登录；会员内容另需登录 |
| netflix | `netflix.com/...` | `detect_only = true`，不启动浏览器 | HTTP 403，无页面内容 | 如启用浏览器路径，需要 Netflix 服务地区的合法网络、登录账号与 Widevine |

### 真实账号验收条件

1. 准备不含真实用户 Cookie 的持久化 `video_browser.user_data_dir`，由操作者在浏览器中手动登录并处理账号要求的人机验证；不得把 Cookie、密码或一次性验证码写入仓库。
2. 每个平台至少验证：主页面标题可见、video 元素数量与内容正片选择正确、广告结束后正片 `currentTime` 持续增长、页面无可见登录/验证码/地区阻断、失败分类与平台原因一致。
3. youtube：在能到达站点的网络下验证公开视频；遇到 bot 校验时使用登录 profile，记录校验与登录后的状态差异。
4. bilibili：匿名只能确认 30 秒试看；真实账号验收要求正片超过 30 秒并持续播放，同时验证登录层与画质。
5. qq/youku/mgtv：在广告结束后验证正片而非广告视频的播放进度；分别验证会员/付费内容与免费内容。youku 乐学课程页需要登录层消失后 video 元素和播放出现。
6. sohu：用有界面的 Chrome 手动完成滑块后保留同一 profile 再运行检查；无头模式单独复测，记录验证是否再次出现。
7. netflix：当前 `detect_only` 结果不包含浏览器验收。若需要浏览器播放，先在 `backend/config.toml` 移除 `detect_only` 后再验证 403 是否消失、登录后页面是否出现、EME/Widevine 与 license 请求是否成立，并确认 403 在 detect-only 下不会再被当作成功。
8. 所有平台验收完成后，再修改播放器适配器与失败分类；本轮浏览器观察只用于确定入口、登录状态、广告/登录层和验证码阻断条件。

## 公开测试媒体

四个样本均来自公开测试页/直链，没有保存媒体文件。

| 目标 | 地址 | 页面 | video | 播放结果 | 备注 |
| --- | --- | --- | ---: | --- | --- |
| mp4-direct | `https://interactive-examples.mdn.mozilla.net/media/cc0-videos/flower.mp4` | 200，`video/mp4` | 1 | 3.08 秒起，播放到 5.055 秒结束，`progressed=true` | MDN CC0 直链；Chrome 原生媒体文档 |
| html5-harness | `harness/html5.html`，引用同一 MP4 | 200 | 1 | 从 0 播放到 5.055 秒结束 | 本地 HTML5 `<video>` 元素 |
| hls-harness | `harness/hls.html` | 200 | 1 | 加载 hls.js 1.5.17，播放到 11.92 秒，缓冲至 90.00 秒 | Mux 公开 Big Buck Bunny HLS；请求 `.m3u8` 与 `.ts` |
| dash-harness | `harness/dash.html` | 200 | 1 | 加载 dash.js 4.7.4，播放到 11.96 秒，缓冲至 72.00 秒 | Akamai 公开 Big Buck Bunny DASH；请求 `.mpd`、`.m4a` |

所有媒体目标均为 1 个主文档 video、0 个 iframe/OOPIF，无登录、验证码、地区提示或广告文本。媒体页 EME 结果为 Widevine 可用、PlayReady/FairPlay 不可用；浏览器原生 HLS/DASH 能力检测为空，MSE 可用。公开测试流的播放通过 MSE 完成。

## 结果文件

- `results/<id>.json`：每个目标的 CDP 观测结果，包括主文档响应、标题、页面文本、video 状态、iframe/OOPIF、广告/登录/验证码/DRM 文本命中、EME、网络媒体请求和截图文件名。
- `results/<id>.png`：对应页面截图。
- `results/summary.json`：`report.mjs` 生成的汇总字段。
- `targets.json`：可重复运行的入口、超时和 `play` 设置。
