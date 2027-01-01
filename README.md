# NetPulse Web

NetPulse Web 是网络质量测量平台。后端使用 Rust、Axum、Tokio、SQLx（SQLite），前端使用 Vue 3、TypeScript、Vue Router、Pinia。测量记录按 `PlanItem` → `PlanRun` → `Task` → `Item` → `Attempt` → `Sample` / `Artifact` 组织，`/api/v2` 为主接口。

## 采集能力与模式

每种任务类型有 `quick` 与 `full` 两种模式，指标定义与模式策略来自 `contracts/metrics.json`（指标目录版本 1.0.0），后端编译期嵌入该文件，运行时通过 `GET /api/v2/metrics` 返回。

| 模式 | 必采指标 | 窗口 | 硬上限 |
| --- | --- | --- | --- |
| `website.quick` | `website.dns_ms`、`website.tcp_ms`、`website.tls_ms`、`website.response_status`、`website.ttfb_ms`、`website.transfer_bytes`、`website.dom_content_loaded_ms`、`website.load_ms`、`website.fcp_ms`、`website.lcp_ms`、`website.cls` | 导航开始到 `navigation_settled` | 15000 ms |
| `website.full` | `website.quick` 全部指标，加 `website.long_task_count`、`website.long_task_total_ms`、`website.resource_count`、`website.failed_resource_count` | 导航开始到 `navigation_observers_settled`，条件达成后稳定等待 1000 ms | 30000 ms |
| `video.quick` | `video.dns_ms`、`video.tcp_ms`、`video.http_status`、`video.startup_ms`、`video.media_payload_bytes`、`video.manifest_bytes`、`video.segment_count` | `play()` 调用开始到首帧或 `ended` | 无模式级墙钟上限；首帧等待由采集器超时控制 |
| `video.full` | 视频 19 项指标全部采集，含实际宽高与声明码率 | `play()` 调用开始到 `ended` 或正常倍速有效播放达到 60000 ms | 90000 ms |
| `download.quick` | 9 项下载指标（DNS、TCP、TLS、状态码、TTFB、实收字节、耗时、平均速率、峰值速率） | 字节预算 1 MiB 或下载完成 | 30000 ms |
| `download.full` | 9 项下载指标 | 完整下载 | 60000 ms |
| `ping.quick` | `ping.packet_loss_ratio`、`ping.rtt_mean_ms`、`ping.rtt_min_ms`、`ping.rtt_max_ms`、`ping.rtt_jitter_ms` | 20 个样本或完成 | 15000 ms |
| `ping.full` | 5 项连通指标 | 100 个样本或完成 | 60000 ms |

`video.quick` 的延后指标为 `video.download_rate_bytes_per_second`、`video.rebuffer_count`、`video.rebuffer_ms`、`video.active_play_ms`、`video.rebuffer_ratio`、`video.observed_fps`、`video.dropped_frames`、`video.decoded_frames`、`video.duration_ms`。延后指标不进入任务 `metric_ids`，也不影响完整率；采集器可以在快速结果中省略它们，或写入 `status=not_collected`、`reason=window_closed`。

`website.full` 的稳定等待从 `navigation_observers_settled` 达成时开始计时，不越过 `max_wall_ms`。`video.full` 的有效播放时长按正常倍速计算，暂停、重缓冲和倍速改变不计入 `effective_play_ms`；播放速率改变使 Attempt 标记为 `invalid`，原因码 `playback_rate_changed`。

## 指标口径

### 记录与状态

- `Task.status`：`queued`、`running`、`completed`、`failed`、`cancelled`。`completed` 表示调度流程正常结束，业务成功通过指定指标的 `success_ratio` 或视频 `playback.rate` 判断。
- `Attempt.status`：`running`、`completed`、`failed`、`cancelled`。`completed` 表示采集窗口正常结束；样本失败、访问受限、播放失败由 Sample 与 Playback 表达。`failed` 带 `error`，`completed` 不带 `error`。
- `Attempt.validity`：`valid`、`invalid`。`invalid` 必带 `invalid_reasons`，取值为 `document_hidden`、`playback_rate_changed`、`canceled_partial`、`probe_conflict`。取消的 Attempt 为 `invalid`，原因包含 `canceled_partial`。
- `Attempt.playback.state`（仅视频）：`played`、`failed`、`blocked`、`not_started`。`play_success` 只在 `played` 时为真；自动播放被策略拒绝时状态为 `blocked`，即使页面出现帧也不记为起播成功。`startup_evidence` 记录起播证据来源：`rvfc`、`loadeddata` 或空值。
- `Sample.status`：`observed`、`nullable`、`not_collected`、`unsupported`、`collection_failed`、`blocked`。只有 `observed` 带有限数值且没有 `reason`，数值 0 是有效观测。其余状态 `value=null` 且必须带 `reason`。

原因码按状态分组：

| 状态 | 原因码 |
| --- | --- |
| `nullable` | `not_applicable`、`connect_reused`、`no_candidates`、`no_paint`、`no_observation`、`bytes_from_cache`、`bytes_unattributed_mse`、`bytes_unattributed_blob`、`resource_timing_unavailable` |
| `not_collected` | `window_closed`、`canceled_partial`、`canceled`、`collector_not_scheduled`、`not_reached` |
| `unsupported` | `not_exposed`、`codec_unsupported`、`drm_protected` |
| `collection_failed` | `timeout`、`process_exit`、`protocol_error`、`decode_error`、`storage_error`、`engine_not_available`、`network_failure` |
| `blocked` | `permission_denied`、`auth_required`、`anti_bot_blocked`、`policy_blocked`、`autoplay_blocked`、`region_blocked` |

`blocked` 与 `collection_failed` 不进入成功率与质量均值分母，也不推导为网络故障。界面显示原因码对应的中文标签，存储值保持不变。

### 缺失值与完整率

`Item` 是“目标 × `repeat_index`”。`repeat_count=2` 生成两个 Item，`repeat_index` 为 1、2；重试只追加 Attempt，不改变重复次数。一次 Attempt 中每个必采指标恰好对应一个 Sample，终态 Attempt 一次性提交样本、Artifact 与时间线事件。

完整率计算规则：

- 分母是全部计划 Item，即 `target_count × repeat_count`。
- 分子要求最新 Attempt 同时满足：`status=completed`、`validity=valid`、全部必采指标存在状态为 `observed`、`nullable` 或 `unsupported` 的 Sample。
- `blocked`、`collection_failed`、`not_collected`、取消与执行失败计入分母，不计入分子。
- 延后指标不影响分子；`denominator=0` 时 `rate=null`。
- 汇总只取每个 Item 的最新 Attempt；结果接口与导出保留全部历史 Attempt。

视频 `playback` 汇总只统计 `validity=valid` 的最新 Attempt，分母为 `played+failed`，`blocked` 与 `not_started` 不计入播放成功率分母。

### 网页、下载与 Ping

- 网页 `website.lcp_ms` 取观测窗口截止时的最后候选，无候选为 `nullable + no_candidates`，截止前无法确认为 `not_collected + window_closed`。`website.cls` 只统计 `hadRecentInput=false` 的会话窗口最大累计值，0 是有效值。连接复用为 `nullable + connect_reused`；无法取得 Resource Timing 时为 `nullable + resource_timing_unavailable`。
- 网页 HTTP 404 仍以 `website.response_status=observed` 记录，资源失败单独计数。
- 下载按 DNS、TCP、TLS、HTTP 阶段分别采样，速率使用实收字节与耗时计算；快速模式在 1 MiB 字节预算或完成时结束。
- Ping 调用系统 `ping` 可执行文件，解析 RTT 与丢包；快速模式采样 20 次，完整模式采样 100 次。`ping` 不在 PATH 或权限不足时记录 `collection_failed` 与对应原因。

### 视频

- `video.startup_ms` 从实际发起播放到其后首个 rVFC，缺少 rVFC 时使用 `loadeddata`，`startup_evidence` 记录来源；没有可靠起点时为 `nullable + no_observation`。自动播放受限时 `video.startup_ms` 为 `blocked + autoplay_blocked`。
- `video.media_payload_bytes` 只统计主内容媒体载荷；Blob 场景无法归因时为 `nullable + bytes_unattributed_blob`；缓存命中可为 0 加 `bytes_from_cache`。`video.manifest_bytes` 单列清单，不计入媒体载荷。
- `video.download_rate_bytes_per_second = media_payload_bytes * 1000 / (末字节时间 - 首字节时间)`；`video.rebuffer_ratio = rebuffer_ms / (active_play_ms + rebuffer_ms)`；`video.observed_fps` 使用呈现帧增量与有效播放时长计算；`video.duration_ms` 来自媒体元素 `duration * 1000`。
- `video.width_px` 与 `video.height_px` 取首个已呈现视频帧的实际尺寸，缺失时回退到媒体元素的 `videoWidth`/`videoHeight`，不使用 CSS 尺寸。`video.declared_bitrate_bytes_per_second` 只取实际响应体中容器声明（MP4/fMP4 `stsd`、`btrt`）或 HLS/DASH 清单声明，优先使用容器值；响应体不可取得、变体不唯一或无声明时保留明确缺失原因，不用实测速率代替声明值。视频编码与来源写入 `PlayerReady` 事件详情，快速模式不新增这三项必采指标。
- DRM 媒体只观测页面状态、网络元数据与帧计数是否暴露；`mediaKeys` 存在时不读取解密帧，`video.observed_fps`、`video.dropped_frames`、`video.decoded_frames` 记为 `unsupported + drm_protected`。

完整契约见 `contracts/README.md`、`contracts/metrics.json` 与 `contracts/*.schema.json`。

## 架构与目录

```
HTTP / 浏览器 / CDP
        │
        ▼
capture/{web, video, light, browser}    采集器与自建 CDP 会话层
        │
        ▼
executor/                                任务调度、Item 执行、重试、取消、浏览器池
        │
        ▼
measurement/                             契约模型、指标目录、校验规则、SQLite 仓储
        │
        ▼
SQLite（v2_* 表 + 兼容的旧表）──► /api/v2 ──► frontend（Vue 3）
        ▲
        │
plans/                                   计划、cron 调度、运行快照、旧计划迁移
```

| 路径 | 职责 |
| --- | --- |
| `backend/src/main.rs` | 加载配置、创建默认配置、初始化数据库与旧数据导入、启动 v1 兼容 Worker、v2 Executor、v2 计划调度器与 HTTP 服务 |
| `backend/src/api/` | `/api/v2`（`v2.rs`、`plan_v2.rs`）、认证、v1 兼容任务与计划接口、管理接口 |
| `backend/src/measurement/` | 测量模型、指标目录、请求解析与校验规则、`v2_*` 表结构、任务/结果/旧任务读取 |
| `backend/src/capture/browser/` | Chrome 进程、profile 租约、CDP WebSocket、BrowserContext、Page、事件与会话状态 |
| `backend/src/capture/web/` | 网页采集、probe 注入、Resource Timing、LCP/CLS/长任务、取消处理 |
| `backend/src/capture/video/` | 视频采集、媒体元素 probe、请求归属、播放状态与时间线分析 |
| `backend/src/capture/light/` | 下载与 Ping 采集 |
| `backend/src/executor/` | Task 级与 Item 级调度、私有地址校验、超时、重试、取消、浏览器 host 复用 |
| `backend/src/v2/` | 任务生命周期、查询、总览聚合、事件游标、错误响应 |
| `backend/src/plans/` | 计划模型与仓储、cron 解析、运行生命周期与调度、旧计划迁移 |
| `backend/src/platforms/` | 视频平台注册表、URL 关键词匹配、平台适配提示 |
| `backend/src/report/v2/` | 结果导出：xlsx、csv、json |
| `backend/src/worker/`、`backend/src/engines/`、`backend/src/scheduler/` | v1 兼容链路，保留旧任务执行与旧引擎；新任务不经过这些模块 |
| `backend/src/database/` | SQLite 连接、旧表建表与列迁移，调用 `measurement` 的 v2 表初始化与旧任务快照导入 |
| `frontend/src/` | `views/` 页面、`layouts/` 布局、`components/` 组件、`api/` 客户端、`stores/` 状态、`router/` 路由、`types/contracts.ts` 契约类型 |
| `contracts/` | 指标目录、JSON Schema、样例、校验脚本与 SQLite schema；`metrics.json` 与 `sqlite/*.sql` 在编译期嵌入后端 |
| `tests/fixtures/` | 本地 HTTP 与媒体 fixture 服务、对账脚本；生成物位于 `tests/fixtures/.generated/` |
| `benchmarks/` | 旧版基线、`/api/v2` 对比基准、结果与口径说明 |
| `experiments/` | 浏览器、视频与平台可访问性实验记录 |

### 浏览器与 CDP

v2 网页与视频采集使用 `backend/src/capture/browser/` 的自建 CDP 会话层，通过 `tokio-tungstenite` 维护浏览器 WebSocket，不依赖 `chromiumoxide`。旧 `engines/`、`worker/` 中的 `chromiumoxide` 依赖只服务于 v1 兼容链路。

- `BrowserHost` 拥有一个 Chrome 进程、profile 租约与 CDP 连接。进程使用独立进程组，`--remote-debugging-port=0`，端口与 WebSocket 路径从 profile 的 `DevToolsActivePort` 读取。
- 每次采集创建独立 `BrowserContext` 与 `Page`，隔离 cookie、localStorage 与缓存；跨站 iframe 通过自动附加（flatten session）进入同一事件流，事件按 `session_id` 关联。
- 网页与视频各维护一个 host 池，当前每个池固定一个 host，Chrome 进程启动后在池内复用；同一 host 内按采集创建多个 `BrowserContext`。host 关闭后下一次采集重新启动。并发采集由 `task.concurrency` 限制任务槽位与浏览器/轻量采集信号量，任务内部按 Item 顺序执行。
- 取消通过 `CancellationToken` 传递。采集器在等待、渲染屏障、媒体观察与页面导航阶段检查取消；通道关闭时关闭 `Page` 并释放 `BrowserContext`，Attempt 以 `cancelled`、`validity=invalid`、`invalid_reasons=["canceled_partial"]` 结束，必采指标补齐为 `not_collected + canceled_partial`。执行器为取消保留 2 秒收尾时间，超时后丢弃采集 future。
- Chrome 崩溃或 CDP 断开时，host 失败挂起命令并回收进程，`wait_closed()` 返回后由下一次采集重新启动；不自动恢复进行中的浏览器进程。
- 未配置 `user_data_dir` 时每次启动使用 0700 权限的临时 profile，退出后删除。配置 `video_browser.user_data_dir` 时复用显式 profile，不删除目录；同一 profile 被存活 Chrome 占用时返回 `ProfileInUse`，浏览器启动失败。
- 视频任务在未配置 `user_data_dir` 时，如果当前用户与平台对应的内置登录资料目录已存在，就使用该目录的持久上下文采集；目录不存在时继续使用匿名隔离上下文。内置目录位于 `storage.secure_dir/login-browser-profiles/<用户 ID 哈希>/<平台键>`，不跨用户共享。
- 每次采集在 `task.timeout_seconds` 的执行预算内运行；模式级 `max_wall_ms` 通常先于任务预算触发。超时后 Attempt 记为 `collection_failed + timeout`，错误码 `executor_timeout`。
- 网页与视频的 `*.dns_ms`、`*.tcp_ms` 优先采用浏览器 Resource Timing。连接复用、MSE 拆分或浏览器未提供计时阶段时，执行器调用下载模块的独立 DNS/TCP 探测回退，对目标主机重新解析并建立连接，写入 `observed` 样本，来源名为 `netpulse-network-probe`。IP 字面量不生成 DNS 耗时，探测失败的阶段保留原未观测原因。

## 本地运行

### 工具链

- Rust：仓库内工具链为 Rust 1.101.0，位于 `.tools/`，`cargo` 与 `rustc` 默认不在 PATH，需要显式设置：

```bash
export RUSTUP_HOME="$PWD/.tools/rustup"
export CARGO_HOME="$PWD/.tools/cargo"
export PATH="$PWD/.tools/cargo/bin:$PATH"
```

- Node：24.23.0；pnpm：12.26.0（pnpm 12 及以上）。`frontend/pnpm-lock.yaml` 的 lockfile 版本为 9.0。
- 浏览器：Chromium 或 Chrome，路径写入 `[browser].path` 与 `[video_browser].path`；测试通过 `NETPULSE_CHROME_PATH` 或 `CHROME_PATH` 指定。
- Ping：系统 `ping`（Linux 为 iputils-ping）。
- 视频 fixture 测试与 `tests/fixtures` 的媒体生成需要 `ffmpeg`，包含 libx264 与 aac 编码器。

### 启动后端

仓库根目录包含 `config/`，后端按启动时的当前目录解析 `config/config.toml`、`data/`、`logs/`、`storage/`。

```bash
cd /path/to/NetPulse-Web
export RUSTUP_HOME="$PWD/.tools/rustup"
export CARGO_HOME="$PWD/.tools/cargo"
export PATH="$PWD/.tools/cargo/bin:$PATH"

cargo run --manifest-path backend/Cargo.toml
```

首次启动时，`config/config.toml` 不存在会从 `backend/config.toml` 生成，并把占位 JWT secret 替换为随机 UUID。默认 `[browser].path` 与 `[video_browser].path` 为 `/usr/bin/chromium`，本机 Chrome 位于其他路径时修改这两个配置项。手工复制 `backend/config.toml` 后，占位 secret 会触发配置校验失败，需要同时写入至少 32 字节的随机值。

后端默认监听 `0.0.0.0:3000`。启动时执行 v2 表初始化、旧任务快照导入与旧计划迁移，然后启动 v2 Executor、v2 计划调度器和 v1 兼容 Worker。

### 前端开发

```bash
cd frontend
pnpm install --frozen-lockfile
pnpm dev
```

Vite 开发服务监听 `:5173`，将 `/api` 代理到 `http://127.0.0.1:3000`。后端端口需要与代理目标一致；修改后端端口时同步修改 `frontend/vite.config.ts`。

界面动效使用 Motion for Vue（`motion-v`）与 VueUse。页面切换由快速退出和弹簧进入组成，侧栏选中指示器使用位置动画，详情抽屉、使用说明与登录窗口通过 `AnimatePresence` 进出，按钮与图标按钮提供悬停位移和按压缩放。根节点通过 `MotionConfig` 使用 `reduced-motion="user"`；系统开启减少动态效果时，位移与布局动画停止，透明度过渡保留。

### 静态前端

后端在 cwd 存在 `frontend-dist/` 时提供静态文件与 SPA 回退。本地构建后可以将 `frontend/dist` 复制为 `frontend-dist`：

```bash
cd frontend
pnpm build
cd ..
cp -R frontend/dist frontend-dist
cargo run --manifest-path backend/Cargo.toml
```

访问 `http://127.0.0.1:3000`。`frontend-dist/` 不存在时后端只提供 API。

### 页面与路由

前端路由包含：登录（`/login`）、汇报视图（`/report`）、质量概览（`/`）、测试任务（`/tasks`、`/tasks/new`、`/tasks/:id`）、测试计划（`/plans`、`/plans/new`、`/plans/:id/edit`、`/plans/:id/runs`、`/runs/:id`）、旧任务（`/legacy`、`/legacy/:id`）与设置（`/settings`）。设置页只保存浏览器本地偏好并读取健康检查与指标版本，不写入后端配置。

顶栏“使用说明”打开五节使用指南；首次访问提示可关闭并记住状态。任务详情按目标一行展示最近一次结果，选中后查看指标与证据；登录受阻目标可打开内置浏览器窗口，登录完成后关闭并保存资料。重试次数用尽时页面提供“新建复测任务”，创建同类型、模式、目标与指标集的新任务，旧结果保持不变。

站内菜单、任务详情、计划与设置之间的切换使用内存路由，不写入浏览器地址栏和访问历史。地址栏保持进入应用时的 URL，当前页面保存在本标签页的历史状态中，刷新后恢复原页面。顶部面包屑保留当前页面的真实路由链接，可右键复制；直接打开该链接或刷新后仍可进入对应页面。

## 测试与验证

后端测试使用真实临时 SQLite 文件与本地 HTTP fixture，不使用 Mock。浏览器相关测试启动真实 Chrome；视频测试读取 `tests/fixtures` 的媒体清单。

```bash
cd /path/to/NetPulse-Web
export RUSTUP_HOME="$PWD/.tools/rustup"
export CARGO_HOME="$PWD/.tools/cargo"
export PATH="$PWD/.tools/cargo/bin:$PATH"
export NETPULSE_CHROME_PATH=/path/to/chrome
export CHROME_PATH="$NETPULSE_CHROME_PATH"

cd backend

# 不依赖浏览器的测量契约、数据库、v2 API 与计划测试
cargo test measurement::
cargo test v2::
cargo test plans::

# 需要 Chrome、Node 24 与 ffmpeg 的调度与采集测试
cargo test capture::browser::
cargo test capture::web::
cargo test capture::video::
cargo test platforms::
cargo test executor::

# 全部测试
cargo test
```

fixture 与核对脚本：

```bash
node tests/fixtures/selfcheck.mjs
CHROME_PATH=/path/to/chrome node tests/fixtures/browser-check.mjs
```

`selfcheck.mjs` 校验 fixture 服务的路由、Range、节流、截断、重定向、控制接口与状态文件；`browser-check.mjs` 使用真实 Chrome 校验页面内观测接口与浏览器行为。两个脚本都启动本地 fixture 子进程，生成物写入 `tests/fixtures/.generated/`。

契约校验：

```bash
python3 contracts/tools/build_fixtures.py
python3 contracts/validate.py
pnpm --dir frontend exec tsc --ignoreConfig --noEmit --strict --target ES2022 --module ESNext --moduleResolution bundler ../contracts/types.ts
```

前端类型检查与构建：

```bash
cd frontend
pnpm build
```

`pnpm build` 执行 `vue-tsc -b && vite build`。前端没有独立的 `test` 脚本。

基准与口径说明：

```bash
node benchmarks/compare-v2.mjs --selfcheck
COMPARE_SUITES=fixture node benchmarks/compare-v2.mjs
```

benchmark 脚本托管启动新版服务、创建任务并核对结果、导出、事件与 SQLite；fixture 套件会为新版进程设置 `NETPULSE__TASK__ALLOW_PRIVATE_TARGETS=true`，external 套件不设置该变量。`benchmarks/COMPARISON.md` 与 `benchmarks/V2-RESULTS.md` 记录环境、阶段、对账检查与实测结果。

## 配置

配置文件按 `config/config.toml`、`config.toml` 的顺序查找；环境变量前缀为 `NETPULSE`，分隔符为 `__`，例如 `NETPULSE__TASK__ALLOW_PRIVATE_TARGETS=true`。`backend/config.toml` 是默认配置来源，启动时若 cwd 下不存在 `config/config.toml`，会生成该文件并替换 JWT secret。

| 配置节 | 键 | 默认值 / 示例 | 说明 |
| --- | --- | --- | --- |
| `[server]` | `host` | `0.0.0.0` | 监听地址 |
| | `port` | `3000` | 监听端口 |
| | `trusted_proxies` | `[]` | 可信任的反向代理 IP 或 CIDR；仅当直连地址匹配时读取 `X-Forwarded-For` / `X-Real-IP` 作为限流客户端地址，启动时校验格式 |
| `[database]` | `path` | `./data/netpulse.db` | SQLite 文件路径，相对启动 cwd；WAL 模式 |
| `[logging]` | `level` | `info` | 日志级别；`RUST_LOG` 优先 |
| | `file_dir` | `./logs` | 按天滚动日志目录 |
| | `format` | `console` | `console` 或 `json` |
| | `console` | `true` | 输出到标准输出 |
| | `file` | `true` | 输出到文件 |
| `[browser]` | `path` | `/usr/bin/chromium` | 网页采集使用的 Chrome/Chromium 可执行文件 |
| | `headless` | `true` | 无头启动 |
| `[video_browser]` | `path` | `/usr/bin/chromium` | 视频采集使用的 Chrome/Chromium 可执行文件 |
| | `headless` | `true` | 无头启动 |
| | `user_data_dir` | 未设置 | 显式共享 profile 目录；设置后优先使用该目录。未设置时使用内置登录浏览器按用户与平台隔离的资料目录 |
| `[task]` | `concurrency` | `5` | 在途任务数上限，也是浏览器采集与轻量采集的并发上限；排队上限为该值的 4 倍（至少 4） |
| | `timeout_seconds` | `120` | 单个 Item 的采集执行预算，从进入采集器到采集返回 |
| | `allow_private_targets` | `false` | 允许回环、私网、CGNAT、链路本地、保留网段等非公网目标；默认拒绝，只在本地 fixture 测试中设为 `true` |
| `[storage]` | `screenshot_dir` | `./data/screenshots` | 截图目录；v1 兼容链路写入，启动时确保存在 |
| | `excel_dir` | `./data/excel` | v1 兼容导出目录；启动时确保存在。v2 导出在内存中生成 |
| | `secure_dir` | `./storage` | 加密密钥与本地敏感状态目录；旧 Cookie 存储的加密密钥位于此处，需要持久化并保持未跟踪 |
| `[jwt]` | `secret` | 默认占位值 | 配置缺失时启动生成随机值；手工配置必须替换占位值且不少于 32 字节 |
| | `expiration_hours` | `24` | JWT 有效期 |
| `[[video_platforms]]` | `name` | `youtube` 等 | 平台键，统一转为小写；重复、空名称、`unknown` 会被忽略 |
| | `url_keywords` | `["youtube.com", "youtu.be"]` | URL 小写包含匹配的关键词，空关键词平台被忽略 |
| | `detect_only` | 未设置 / `true` | 为 `true` 时不触发 `play()`，只做页面与媒体元素探测 |

`task.allow_private_targets` 只影响执行阶段的 `validate_target`：默认拒绝解析到回环、私网、CGNAT（100.64/10）、链路本地、组播与保留地址的目标。本地 fixture 使用 `127.0.0.1`，需要显式开启该选项；Docker Compose 与生产配置保持关闭。

`server.trusted_proxies` 仅用于登录/注册限流获取客户端地址；CORS 中间件只允许任意方法与方法头，不反射任意 Origin，跨域部署由可信反向代理处理。

示例配置见 `backend/config.toml`。

## `/api/v2`

所有 `/api/v2` 路由要求 `Authorization: Bearer <JWT>`，按用户隔离数据。成功响应为 `{request_id, data}`；错误响应为 `{request_id, error:{code, message, retryable}}`。错误码：`invalid_request`、`not_found`、`forbidden`、`conflict`、`cursor_invalid`、`unsupported_mode`、`rate_limited`、`internal`。

认证接口为 `POST /api/auth/register` 与 `POST /api/auth/login`，首个注册用户成为管理员。登录与注册按客户端地址限流，每分钟 10 次。`GET /api/health` 无需认证。

### 任务

| 方法 | 路径 | 说明 | 成功状态 |
| --- | --- | --- | --- |
| `POST` | `/api/v2/tasks` | 创建任务，请求体为 `CreateTaskRequest` | 201 |
| `GET` | `/api/v2/tasks?page=1&page_size=20` | 分页任务摘要，`page_size` 1 到 100 | 200 |
| `GET` | `/api/v2/tasks/{task_id}` | 任务详情与 Item 状态 | 200 |
| `DELETE` | `/api/v2/tasks/{task_id}` | 删除已结束任务及其 Item、Attempt、Sample、Artifact 与任务事件；排队或执行中的任务返回 `conflict` | 200 |
| `POST` | `/api/v2/tasks/bulk-delete` | 批量删除已结束任务，请求体 `{"task_ids":["tsk_..."]}`，最多 100 个；返回 `deleted_task_ids` 与 `failed` 明细 | 200 |
| `GET` | `/api/v2/tasks/{task_id}/results` | `ResultSet`，含全部 Attempt、Sample 与 Artifact | 200 |
| `GET` | `/api/v2/tasks/{task_id}/export?format=xlsx` | 导出结果，`format` 为 `xlsx`、`csv`、`json`，默认 `xlsx` | 200 |
| `POST` | `/api/v2/tasks/{task_id}/retry` | 重试，请求体 `{"item_ids":[]}` | 202 |
| `POST` | `/api/v2/tasks/{task_id}/cancel` | 取消任务，无请求体 | 202 |
| `GET` | `/api/v2/metrics` | 指标目录与模式策略 | 200 |
| `GET` | `/api/v2/events` | 事件游标页 | 200 |
| `POST` | `/api/v2/overview` | 质量总览查询 | 200 |
| `GET` | `/api/v2/legacy/tasks/{legacy_task_id}` | 只读旧任务快照 | 200 |

创建任务请求字段：`task_type`（`website`、`video`、`download`、`ping`）、`mode`（`quick`、`full`）、`targets`（唯一、非空、最多 1000 个）、`repeat_count`（默认 1，1 到 100）、`max_attempts`（默认 1，1 到 100）、`metric_ids`（默认取模式全部必采指标，只能从当前模式必采指标中选择）。`target_count × repeat_count` 上限为 5000。需要重复同一目标时使用 `repeat_count`。

创建示例：

```bash
TOKEN=$(curl -s -X POST http://127.0.0.1:3000/api/auth/login \
  -H 'Content-Type: application/json' \
  -d '{"username":"admin","password":"..."}' | python3 -c 'import sys,json; print(json.load(sys.stdin)["data"]["token"])')

curl -s -X POST http://127.0.0.1:3000/api/v2/tasks \
  -H "Authorization: Bearer $TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"task_type":"website","mode":"quick","targets":["https://example.com"],"repeat_count":1,"max_attempts":2}'
```

### 内置登录浏览器

| 方法 | 路径 | 说明 | 成功状态 |
| --- | --- | --- | --- |
| `POST` | `/api/v2/browser-sessions` | 创建当前用户的登录会话，请求体 `{target_url, platform?}` | 201 |
| `GET` | `/api/v2/browser-sessions` | 列出当前用户的活动会话 | 200 |
| `GET` | `/api/v2/browser-sessions/{session_id}` | 查询会话的地址、标题与过期时间 | 200 |
| `DELETE` | `/api/v2/browser-sessions/{session_id}` | 关闭会话并落盘该用户与平台的登录资料 | 200 |
| `GET` | `/api/v2/browser-sessions/{session_id}/stream?token={JWT}` | WebSocket 实时画面与输入通道 | 101 |

会话只允许所属用户访问，WebSocket 使用查询参数中的 JWT 在握手前认证。资料目录按用户与平台隔离；同一资料同时只允许一个登录窗口，资料被任务占用时采集回退匿名上下文并记录警告。空闲 15 分钟的会话自动关闭。该功能不读取、记录或提交输入内容，也不绕过验证码与访问限制。

取消语义：`queued` 任务直接变为 `cancelled`；`running` 任务通过执行器通知采集器取消并等待收尾；`completed` 与 `failed` 任务返回 `conflict`；重复取消已取消任务幂等返回当前详情。重试只追加 Attempt：`item_ids` 为空时选择业务失败项（最新 Attempt 为 `failed`/`cancelled`、`validity=invalid`、存在 `collection_failed` 样本或视频 `playback.state=failed`）；显式列表可选择任意终态 Item。Attempt 序号超过 `max_attempts` 时返回 `conflict`。

删除语义：`DELETE` 仅接受当前用户的 `completed`、`failed`、`cancelled` 任务；`queued` 与 `running` 任务需先取消并等待结束。删除会清除该任务的执行历史、样本、产物与任务事件，操作不可恢复；属于计划运行的任务删除后，该次运行的结果中不再包含该任务。

批量删除使用 `POST /api/v2/tasks/bulk-delete`。接口按相同规则逐个校验：已结束任务会被删除，排队或执行中的任务、不存在的任务与其他账号的任务进入 `failed`，其余任务继续处理；重复的任务编号只处理一次。单次最多 100 个任务，空列表返回 `invalid_request`。

导出格式：

- `xlsx`（默认）：工作簿包含“开始阅读”“任务结论”“目标结果”“平均值汇总”“指标说明”“指标明细”“各次执行”“证据与产物”“请求摘要”“时间线事件”“附件-任务原始字段”“附件-定义版本”12 张中文工作表。首表给出总体结论、问题、阅读顺序与统计口径；目标结果先列结论、原因和关键指标；平均值汇总按每个目标下各次测试的最新执行计算平均值，并给出参与平均的次数与关键耗时/速率；附件表保留全部原始字段。
- `xlsx-legacy`：按重构前的原版中文格式输出纯数据 Excel。单任务导出使用一张类型工作表；计划运行导出使用“任务概览”加“网站测试”“视频测试”“下载测试”“Ping测试”分表，只有包含对应类型结果时才生成该类型表。每个 Item 取最近一次 Attempt 一行，缺失数值显示 `-`，错误显示在对应列；DNS 成功率在取得 DNS 耗时样本时为 `100`，否则为 `0`。视频页面标题与截图若未记录显示 `-`。
- `csv`：包含 `Summary`、`Attempts`、`Samples`、`Definitions` 表，表头带记录类型前缀。
- `json`：完整 `ResultSet` 的 JSON 序列化。

导出包含全部历史 Attempt；聚合与任务摘要使用每个 Item 的最新 Attempt。

### 事件

`GET /api/v2/events` 参数：`after`（可选，`cur_` 开头的游标）、`limit`（默认 100，1 到 200）、`task_id`、`plan_run_id`。事件按 SQLite 自增 `sequence` 升序返回；`after` 严格返回游标之后的事件，`next_cursor` 原样传回，`has_more=true` 表示还有下一页。游标绑定用户与过滤条件，更换过滤条件复用旧游标返回 `cursor_invalid`。事件是变更通知，状态以任务与结果接口为准，载荷包含 `status` 与 `error_code`。

### 计划

| 方法 | 路径 | 说明 | 成功状态 |
| --- | --- | --- | --- |
| `GET` | `/api/v2/plans?page=1&page_size=20` | 计划分页列表 | 200 |
| `POST` | `/api/v2/plans` | 创建计划 | 201 |
| `GET` | `/api/v2/plans/{plan_id}` | 计划详情 | 200 |
| `PUT` / `PATCH` | `/api/v2/plans/{plan_id}` | 更新名称、启用状态、计划或计划项 | 200 |
| `DELETE` | `/api/v2/plans/{plan_id}` | 删除计划 | 200 |
| `POST` | `/api/v2/plans/{plan_id}/enable` | 启用计划 | 200 |
| `POST` | `/api/v2/plans/{plan_id}/disable` | 停用计划 | 200 |
| `GET` | `/api/v2/plans/{plan_id}/runs?page=1&page_size=20` | 运行记录分页 | 200 |
| `POST` | `/api/v2/plans/{plan_id}/runs` | 手动运行，请求体 `{"trigger":"manual"}` | 202 |
| `GET` | `/api/v2/runs/{plan_run_id}/results` | 运行结果 `ResultSet` | 200 |
| `GET` | `/api/v2/runs/{plan_run_id}/export?format=xlsx` | 运行结果导出，格式同任务导出 | 200 |
| `POST` | `/api/v2/runs/{plan_run_id}/cancel` | 取消运行 | 202 |

计划请求包含 `name`、`enabled`（默认 `true`）、`schedule`（`{"cron":"...","timezone":"Asia/Shanghai"}` 或 `null`）、`items`（至少一个，最多 1000 个）。计划项字段为 `task_type`、`mode`、`target`、`repeat_count`、`max_attempts`、`metric_ids`，默认值规则与创建任务一致。`cron` 接受 5、6 或 7 段表达式，5 段表达式按秒为 0 归一化；`timezone` 为 IANA 时区名。`schedule=null` 表示仅手动运行。

删除计划会一并清除该计划的历史运行记录、运行产生的任务，以及这些任务的 Item、Attempt、Sample、Artifact 与事件，操作不可恢复。计划仍有 `queued` 或 `running` 的运行或任务时返回 `conflict`，需要先取消并等待结束；已停用且运行已结束的计划可以直接删除。

计划编辑页的“批量添加”支持直接粘贴文本并展开为多个计划项。固定格式按 `site:`、`video:`、`download:`、`ping:` 分区，每行一个目标；也接受 `[site]` 等方括号写法、`website:` 和 `site：`，以 `#` 或 `//` 开头的行忽略，不写分区时按 `site` 处理。导入使用面板中选择的模式、重复次数与最多执行次数，自动补齐默认指标，跳过已有或重复的类型与目标组合；任意一行格式错误时整次导入不写入列表。导入后仍可逐项调整。

运行创建时会生成计划项快照与对应任务；同一计划同时只允许一个 `queued` 或 `running` 运行，手动运行冲突时返回 `conflict`，定时调度遇到活动运行时跳过本次触发。计划调度器校验 cron 并在到期时创建 `scheduled` 运行；取消运行会依次取消其任务。运行结果与任务结果共享 `ResultSet` 结构，汇总按任务计数累加并重算比率。

### 总览

`POST /api/v2/overview` 请求字段：

```json
{
  "from": "2026-01-01T00:00:00.000Z",
  "to": "2026-01-02T00:00:00.000Z",
  "timezone": "Asia/Shanghai",
  "granularity": "hour",
  "dimensions": ["task_type", "mode"],
  "metrics": [{ "metric_id": "website.lcp_ms", "aggregation": "mean" }],
  "filters": {},
  "comparison": "none",
  "anomaly_rule": null
}
```

时间窗为 UTC 半开区间 `[from,to)`；`timezone` 用于小时、日、周、月边界，周从周一开始。`granularity` 取 `total`、`hour`、`day`、`week`、`month`；`dimensions` 从 `target`、`task_type`、`mode`、`plan_id`、`platform` 中选择；`filters` 支持 `task_types`、`modes`、`plan_ids`、`targets`、`platforms`；`comparison` 取 `none` 或 `previous_period`；`anomaly_rule` 为 `{"minimum_denominator":2,"relative_change_threshold":0.2}` 或 `null`。

只有终态任务进入总览，并按 `finished_at` 归入时间桶；指标聚合按最新 Attempt 的 `Sample.observed_window.ended_at` 归桶，只统计最新 Attempt。聚合分母只包含 `observed` 样本；`blocked`、`collection_failed`、`not_collected`、`unsupported`、`nullable` 进入 `counts`。`success_ratio` 仅用于定义了 `success_when` 的指标，分子为 0 时比率为 0 且为有效值。分母为 0 时 `value=null`，聚合状态按 `collection_failed > blocked > not_collected > unsupported > nullable > no_data` 选择。`previous_period` 使用等长时间窗 `[from-(to-from), from)` 生成独立的 `comparison.series`。异常证据定位到 `task_id`、`item_id`、`attempt_id` 与可选 `sample_id`。

## 兼容接口与旧数据迁移

### v1 兼容接口

`/api/task` 与 `/api/plan` 作为 v1 兼容接口保留，新界面不调用它们的写接口；新任务与计划使用 `/api/v2`。旧 `PlanScheduler` 已停止启动，旧计划在启动时迁移到 v2，由 v2 计划调度器运行。

- `GET /api/task/list` 等旧任务读接口供旧任务页面使用；详情页通过 `GET /api/v2/legacy/tasks/{legacy_task_id}` 读取只读快照。
- `/api/plan` 属于兼容接口，不代表新的计划编辑入口；计划和运行记录使用 `/api/v2/plans` 与 `/api/v2/runs`。
- `/api/admin` 保留用户管理与旧视频 Cookie 存储接口。v2 视频采集通过 `video_browser.user_data_dir` 复用浏览器登录状态，不读取旧 `video_cookie_store`。
- `/api/dashboard/stats`、`/api/metrics`、`/api/task`、`/api/plan`、`/api/admin` 使用 v1 的 `{code,msg,data}` 响应结构；`/api/v2` 使用 `{request_id,data}` 与 `{request_id,error}` 结构。

### 旧数据库

SQLite 结构创建与增量迁移位于 `backend/src/database/mod.rs` 与 `contracts/sqlite/schema.sql`。启动时：

1. 创建或补充旧表结构。
2. 执行 `contracts/sqlite/schema.sql`，创建 `v2_plan`、`v2_plan_item`、`v2_plan_run`、`v2_task`、`v2_item`、`v2_attempt`、`v2_sample`、`v2_attempt_event`、`v2_artifact`、`v2_definition`、`v2_event` 等表，并同步指标定义。
3. 执行 `contracts/sqlite/legacy-migration.sql`，把旧 `test_task`、四类结果表与 `task_log` 的原始字段复制到 `v2_legacy_task_snapshot` 与 `v2_legacy_import`。快照只在新任务 ID 不存在时插入，旧表不改写、不删除；首次导入后再次启动不覆盖已有快照。

旧记录不转换为 v2 的 Item、Attempt、Sample，不补零、不推断缺失指标、不生成完整率、不还原重试历史。`GET /api/v2/legacy/tasks/{legacy_task_id}` 返回 `read_only=true`、`semantics.aggregation=legacy_preaggregated`、`retry_visible=false`；读取时通过 `test_task.user_id` 校验当前用户所有权，旧任务行删除后返回 `not_found`。旧 `config` 无法解析为 JSON 时以 `{"raw":"..."}` 返回。

### 旧计划

启动时 `plans::import_legacy_plans` 将 `task_plans` 与 `task_plan_items` 迁移到 v2：

- 计划 ID 为 `pln_<旧计划 ID>`，已存在的 v2 计划跳过。
- 计划项 ID 为 `pit_<旧项 ID>_<目标序号>`；`urls` 中每个目标生成一个计划项，`repeat_count` 保留，`max_attempts` 固定为 1。
- 旧 `cron_expression` 保留，时区按 UTC；无法解析或没有下次触发的 cron 跳过该计划；空名称、空计划项或没有可迁移项的计划跳过。
- 旧 `options.metrics` 按任务类型映射到 v2 指标 ID，无法映射的指标丢弃；`options.ping_count > 20` 时 Ping 项使用 `full` 模式，其余使用 `quick`；其余无法映射的选项丢弃。
- 计划描述不进入 v2 计划。跳过原因与丢弃项写入迁移日志（`tracing` warn），旧表保持不变。

## 持久目录与 Docker

### 本地目录

以默认配置在仓库根目录运行时：

| 路径 | 内容 |
| --- | --- |
| `config/config.toml` | 运行配置；首次启动生成，已被 `.gitignore` 忽略 |
| `data/netpulse.db`（含 `-wal`、`-shm`） | SQLite 数据库、旧任务快照、v2 记录 |
| `data/screenshots`、`data/excel` | v1 兼容截图与导出目录 |
| `logs/netpulse.log*` | 按天滚动日志 |
| `storage/` | `secure_dir`，旧 Cookie 加密密钥等本地敏感状态 |
| `video_browser.user_data_dir` | 可选的共享登录 profile 目录；内置登录资料存放在 `storage.secure_dir`，需要持久化 |

备份数据库时停止服务或同时复制数据库、`-wal` 与 `-shm` 文件。`storage/` 与数据库目录属于敏感运行数据，不提交到仓库。

### Docker Compose

```bash
docker compose up -d
docker compose logs -f
docker compose down
```

`docker-compose.yml` 使用 GHCR 镜像 `ghcr.io/syunss/netpulse-web:latest`，挂载相对路径 `./data`、`./logs`、`./config`、`./storage` 到容器 `/app/data`、`/app/logs`、`/app/config`、`/app/storage`。`docker compose up -d` 拉取镜像，不构建本地源码；本地构建使用仓库根目录的 `Dockerfile` 并写入同一标签后启动：

```bash
docker build -t ghcr.io/syunss/netpulse-web:latest .
docker compose up -d
```

容器内通过环境变量固定数据库与存储路径为 `/app/data`、`/app/storage`，并固定浏览器路径为 `/usr/bin/chromium`。`config/` 为空时首次启动会生成 `/app/config/config.toml` 并写入随机 JWT secret。Compose 不设置 `task.allow_private_targets`，测试用私网放行只在本地 fixture 场景通过 `NETPULSE__TASK__ALLOW_PRIVATE_TARGETS=true` 注入。

`Dockerfile` 为三阶段构建：Rust 1.101.0 编译后端、Node 24.23.0 与 pnpm 12.26.0 构建前端、Debian trixie 运行镜像。后端编译期嵌入 `contracts/metrics.json` 与 `contracts/sqlite/*.sql`，构建阶段将这些文件复制到 `/contracts`；运行镜像包含后端二进制、默认 `config.toml`、`frontend-dist/`、Chromium、CJK 字体、`wget` 与 `iputils-ping`。

`.dockerignore` 排除 `.tools/`、`**/node_modules/`、`**/target/`、`**/dist/`、`frontend/screenshots/`、`tests/`、`experiments/`、`benchmarks/`、`prototype/`、`config/`、`storage/`、`data/`、`logs/`、`tests/fixtures/.generated/`、`benchmarks/.local/`、`benchmarks/results/`、`benchmarks/v2-results/`、数据库文件、`.env*` 与 `.git/`。`contracts/` 保留，供构建阶段读取。

### 容器与 CI

- 镜像构建与推送工作流为 `.github/workflows/docker-build.yml`；`master` 分支推送且变更包含非 Markdown 文件时自动发布 `latest` 与提交标签，其他分支或按需可在 Actions 中手动触发 `workflow_dispatch`。
- 运行镜像需要 `data`、`logs`、`config`、`storage` 持久化；删除这些卷会丢失历史记录、配置、日志与视频登录状态。
- 容器内 Chrome 以 `--no-sandbox` 启动，运行镜像默认以 root 执行；需要其他用户时同时调整挂载目录权限与 Chrome 启动参数。

## 视频平台与访问限制

`[[video_platforms]]` 配置按 URL 小写包含关键词匹配，匹配结果写入 `v2_item.platform`。默认配置包含：

| 平台键 | 关键词 | 平台适配提示 | 默认 `detect_only` |
| --- | --- | --- | --- |
| `youtube` | `youtube.com`、`youtu.be` | 通用 HTML5 适配 | 否 |
| `bilibili` | `bilibili.com`、`b23.tv` | 播放按钮 `.bpx-player-ctrl-play`、主播放器 `.bpx-player-video-wrap`、登录提示“试看30秒” | 否 |
| `qq` | `v.qq.com`、`video.qq.com` | 广告层 `.txp-post-ad` | 否 |
| `youku` | `youku.com`、`tudou.com` | 广告层 `#youku-advertise`、登录提示“由于安全原因” | 否 |
| `mgtv` | `mgtv.com`、`hunantv.com` | 广告层 `mango-ad-layer` | 否 |
| `sohu` | `sohu.com` | 验证提示“拖动滑块完成拼图” | 否 |
| `pptv` | `pptv.com`、`pps.tv` | 主播放器 `#pplive-player` | 否 |
| `netflix` | `netflix.com` | 通用适配 | `true` |

直链媒体 URL（路径以 `.mp4`、`.m3u8`、`.mpd` 结尾）未匹配平台时标记为 `generic`，其余未匹配 URL 标记为 `unknown`。新增平台名称不匹配内置平台键时使用默认提示，不自动获得选择器；选择器与等待逻辑位于 `backend/src/platforms/profiles.rs` 与 `backend/src/capture/video/`，不通过 `config.toml` 配置。

采集能力与限制：

- 平台适配基于媒体元素（`video` / `audio`）与资源请求证据。页面把播放器渲染到 Canvas、没有可观测媒体元素时，必采样本为 `unsupported + not_exposed`，播放状态为 `not_started`。
- 登录提示或登录层命中平台提示文本时，Attempt 以 `blocked + auth_required` 结束；验证码或滑块提示命中时以 `blocked + anti_bot_blocked` 结束；平台配置 `detect_only=true` 时只加载页面并探测元素，不调用 `play()`，不产生起播成功结果。页面出现媒体元素但平台正片选择器在等待窗口内未就绪时，为 `not_collected + not_reached`。
- 自动播放被浏览器策略拒绝时，采集器可以尝试静音播放；仍被拒绝时 `playback.state=blocked`，`video.startup_ms` 为 `blocked + autoplay_blocked`。`video.full` 仅统计正常倍速下的有效播放时长。
- DRM 受保护媒体（存在 `mediaKeys`）不读取解密帧；帧率、丢帧与解码帧指标为 `unsupported + drm_protected`，其余网络与播放状态指标照常记录。采集器不包含 DRM 解密、密钥获取或授权绕过逻辑。
- 登录状态通过任务详情的内置登录浏览器保存，页面关闭时资料写入当前用户与平台对应的 profile，后续视频任务使用该 profile 的持久上下文。显式配置 `video_browser.user_data_dir` 时优先使用该共享目录。同一 profile 同时只允许一个 Chrome 实例；登录资料被其他会话占用时，登录窗口返回冲突，采集任务回退匿名上下文。登录与验证由操作者在窗口内完成，采集器不读取输入、不绕过验证码、地区与反爬拦截。
- 广告与正片的选择由平台提示和页面证据确定，广告层、预览层、主内容请求共享或无法归属时分别以 `ad`、`preview`、`secondary`、`unattributed` 记录在请求摘要中；只有主内容媒体载荷进入 `video.media_payload_bytes`。
- YouTube、Netflix 等平台的区域、账号与风控策略决定实际可播放内容；匿名采集可能得到登录墙、验证页、403 或网络错误。`experiments/platforms/README.md`、`experiments/platforms/summary.json` 与 `experiments/platforms/results/` 记录各平台在测试网络下的页面证据、登录需求与验证码路径。

## 性能测量

性能口径由 `benchmarks/compare-v2.mjs` 与 `benchmarks/COMPARISON.md` 定义：

- 每个场景分 `cold`、`warmup`、`warm` 三个阶段：`cold` 在重启服务进程后创建首个任务；`warmup` 执行同类型成功任务并等待空闲；`warm` 在空闲后创建任务。服务启动到健康检查的耗时单独记录，不计入任务延迟。
- 任务延迟使用服务端 `finished_at - created_at`；网页首屏取 `website.fcp_ms`，视频首帧取 `video.startup_ms`，并保留由 `first_frame` 事件推导的估计值。
- 完整率由结果接口的 Item 与最新 Attempt 独立重算，并与 `task.completeness` 对账；导出、事件与 SQLite 行数同时核对。
- 资源消耗每 200 ms 采样服务进程树（含 Chrome）的 `/proc` 数据，统计 CPU 秒数、进程树峰值 RSS、服务进程峰值 RSS、峰值进程数与 Chrome 进程数。进程树 RSS 为各进程 VmRSS 之和，Chrome 共享页重复计入。
- fixture 场景使用本地 `tests/fixtures` 服务并设置 `NETPULSE__TASK__ALLOW_PRIVATE_TARGETS=true`；external 场景使用公开 URL 且不开启私网放行。quick 与 full 只在新版内部比较；旧版 legacy 结果作为带条件下的外部参照，不计算跨口径倍率。
- `website.full` 的耗时包含条件达成后的 1000 ms 稳定等待与最高 30000 ms 窗口；`video.full` 按正常倍速有效播放 60000 ms 或 `ended` 结束，墙钟上限 90000 ms；`ping.full` 最多 100 个样本；`download.full` 完整下载且墙钟上限 60000 ms。完整模式的任务耗时由模式窗口与媒体时长决定。性能结论以基准记录为准，文档不承诺 100 倍或更高倍率的性能提升。

复现：

```bash
COMPARE_SUITES=fixture node benchmarks/compare-v2.mjs
COMPARE_SUITES=external COMPARE_NEW_BASE_URL=http://127.0.0.1:3010 node benchmarks/compare-v2.mjs
```

运行前准备 release 二进制、Chrome、Node 24 与 ffmpeg；目标地址已有服务时脚本会报错退出，不复用其他实例。最近结果、已知缺陷与运行条件见 `benchmarks/V2-RESULTS.md`。

## 技术栈

| 层 | 技术 |
| --- | --- |
| 后端 | Rust、Axum、Tokio、SQLx（SQLite）、rustls、hickory-resolver、cron、rust_xlsxwriter |
| 浏览器采集 | 自建 CDP 会话层（tokio-tungstenite）、Chrome/Chromium |
| 前端 | Vue 3、TypeScript、Vue Router、Pinia、Motion for Vue、VueUse、Vite |
| 数据与导出 | SQLite WAL、xlsx、csv、json |
| 容器与 CI | Docker 多阶段构建、docker compose、GitHub Actions → ghcr.io |

## License

MIT
