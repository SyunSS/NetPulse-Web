# NetPulse Web Agent Guide

## 工具链与命令

- 仓库没有根 workspace；后端命令在 `backend/` 或通过 `--manifest-path backend/Cargo.toml` 执行，前端命令在 `frontend/` 执行。
- 仓库内 Rust 工具链为 1.101.0，位于 `.tools/`，`cargo` 不在默认 PATH：

```bash
export RUSTUP_HOME="$PWD/.tools/rustup"
export CARGO_HOME="$PWD/.tools/cargo"
export PATH="$PWD/.tools/cargo/bin:$PATH"
```

- 后端：`cargo check`、`cargo test`、`cargo build --release`；定向测试使用模块前缀，例如 `cargo test measurement::`、`cargo test v2::`、`cargo test plans::`、`cargo test executor::`、`cargo test capture::web::`、`cargo test capture::video::`。
- 仓库整体未执行 rustfmt；避免 `cargo fmt --all`，只格式化本次修改的后端文件（`rustfmt --edition 2021 <files>`）。
- 前端使用 pnpm 12（当前 12.26.0）与 Node 24；在 `frontend/` 执行 `pnpm install --frozen-lockfile`、`pnpm build`、`pnpm dev`。`build` 为 `vue-tsc -b && vite build`，没有独立 test 脚本。
- Vite 开发服务监听 `:5173`，把 `/api` 代理到 `http://127.0.0.1:3000`；后端需要监听对应端口。
- 浏览器相关测试需要 Chrome/Chromium、Node 24 与 `ffmpeg`。Rust 测试读取 `NETPULSE_CHROME_PATH` 或 `CHROME_PATH`；Node 检查脚本使用 `CHROME_PATH`。fixture 测试会启动 `tests/fixtures/server.mjs`，媒体清单缺失时先生成 MP4。
- 契约校验：`python3 contracts/tools/build_fixtures.py`、`python3 contracts/validate.py`；类型检查：`pnpm --dir frontend exec tsc --ignoreConfig --noEmit --strict --target ES2022 --module ESNext --moduleResolution bundler ../contracts/types.ts`。
- fixture 自检：`node tests/fixtures/selfcheck.mjs`、`CHROME_PATH=/path/to/chrome node tests/fixtures/browser-check.mjs`；生成物在 `tests/fixtures/.generated/`。
- 基准：`node benchmarks/compare-v2.mjs --selfcheck`；`COMPARE_SUITES=fixture node benchmarks/compare-v2.mjs`。fixture 套件为新版进程注入 `NETPULSE__TASK__ALLOW_PRIVATE_TARGETS=true`。

## 结构

- Rust 后端 + Vue 3 前端，没有 workspace 级 manifest。
- 后端入口为 `backend/src/main.rs`：加载配置、创建默认配置、初始化 SQLite、导入旧任务快照与旧计划、启动 v1 兼容 `TaskWorker`、v2 `Executor`、v2 `plans::scheduler`、构建路由并可选托管 `frontend-dist/`。
- `backend/src/api/`：`v2.rs` 提供 `/api/v2/tasks`、`metrics`、`events`、`overview`、`legacy/tasks/{id}`；`plan_v2.rs` 提供 `/api/v2/plans` 与 `/api/v2/runs`；`auth.rs` 提供 `/api/auth/register|login`；`task.rs`、`plan.rs`、`admin.rs`、`metrics.rs`、`ws.rs` 属于 v1 兼容接口。
- `backend/src/measurement/`：契约模型、指标目录（编译期嵌入 `contracts/metrics.json`）、请求解析与校验、`v2_*` 表结构与 SQLite 仓储；`sqlite/schema.sql` 与 `sqlite/legacy-migration.sql` 通过 `include_str!` 嵌入。
- `backend/src/executor/`：v2 调度器与 Item 执行、私有地址校验、超时预算、重试、取消、网页/视频 host 池；任务内部按 Item 顺序执行，任务之间并行。
- `backend/src/capture/browser/`：自建 CDP 会话层，管理 Chrome 进程、profile 租约、BrowserContext、Page、session 与事件；v2 网页与视频采集不经过 `chromiumoxide`。
- `backend/src/capture/web|video|light/`：网页、视频、下载、Ping 采集器；`backend/src/platforms/` 维护平台注册表与适配提示。
- `backend/src/v2/`：任务生命周期、查询、事件游标、总览、API 错误；`backend/src/plans/`：计划、cron、运行快照、旧计划迁移。
- `backend/src/report/v2/`：`xlsx`、`csv`、`json` 导出；`/api/v2/tasks/{id}/export` 与 `/api/v2/runs/{id}/export` 默认 `format=xlsx`。
- 默认 `xlsx` 工作簿包含“平均值汇总”工作表：按目标对每个 Item 最新 Attempt 的 observed 样本计算平均值，仅汇总支持 `mean` 聚合的指标，并保留测试次数与参与平均的次数。
- `format=xlsx-legacy` 用于任务和计划运行导出：任务输出单张类型表，运行输出“任务概览”及按存在的类型生成的网站、视频、下载、Ping 分表；任务导出还支持 `DELETE /api/v2/tasks/{id}` 删除当前用户的终态任务及子记录。
- 任务与计划删除：`DELETE /api/v2/tasks/{id}` 与 `POST /api/v2/tasks/bulk-delete` 只删除当前用户的终态任务及子记录；`DELETE /api/v2/plans/{id}` 在没有排队或执行中运行时级联清除计划项、运行记录及其任务与子记录，存在活动运行时返回 `conflict`。
- `backend/src/login_browser/` 与 `backend/src/api/login_browser.rs`：网页内登录会话、CDP 画面与输入转发；`/api/v2/browser-sessions` 受用户认证保护，`/stream` 通过查询参数 JWT 认证。
- `backend/src/worker/`、`backend/src/engines/`、`backend/src/scheduler/`：v1 兼容链路，保留旧引擎与旧任务执行；旧 `PlanScheduler` 不再启动。新功能不得接入这些模块。
- 前端边界：页面在 `frontend/src/views/`，布局在 `frontend/src/layouts/`，组件在 `frontend/src/components/`，API 客户端在 `frontend/src/api/`（`v2.ts`、`http.ts`），Pinia store 在 `frontend/src/stores/`，路由在 `frontend/src/router/`，契约类型在 `frontend/src/types/contracts.ts`。
- 前端路由：`/login`、`/report`、`/`、`/tasks`、`/tasks/new`、`/tasks/:id`、`/plans`、`/plans/new`、`/plans/:id/edit`、`/plans/:id/runs`、`/runs/:id`、`/legacy`、`/legacy/:id`、`/settings`。设置页不写后端配置。
- 前端使用内存路由保存站内页面，不向浏览器地址栏和访问历史写入站内 URL；页面状态放在 `history.state` 以支持刷新恢复，顶部面包屑提供当前页面的可复制路由链接。
- 前端动效使用 `motion-v`，过渡令牌在 `frontend/src/utils/motion.ts`。页面、抽屉、弹窗和侧栏指示器使用 Motion 组件；为 Motion 组件设置模板引用时通过 `resolveMotionElement` 取得真实 DOM 节点，避免把组件实例当作元素调用 `focus` 或 `querySelectorAll`。根节点 `MotionConfig` 使用 `reduced-motion="user"`。
- 契约文件在 `contracts/`；`contracts/metrics.json` 与 `contracts/sqlite/*.sql` 是后端编译输入。当前导出按 `report/v2` 的 xlsx/csv/json 输出；`export.schema.json` 与 `samples/export.jsonl` 是未接入 API 的 NDJSON 投影草案。

## 运行时约束

- 后端按启动 cwd 解析 `config/config.toml`、`data/`、`logs/`、`storage/`；仓库根目录或任何包含所需配置与目录的 cwd 都可以作为运行目录。
- 首次启动时，若 cwd 下缺少 `config/config.toml`，会从 `backend/config.toml` 生成，并替换占位 JWT secret 为随机 UUID。手工复制默认配置后，占位 secret 会触发校验失败；secret 至少 32 字节。
- 配置先查 `config/config.toml`，再查 `config.toml`；`NETPULSE__<SECTION>__<KEY>` 环境变量覆盖文件值。
- `task.allow_private_targets` 默认 `false`，执行阶段拒绝解析到回环、私网、CGNAT、链路本地与保留地址的目标。fixture 测试、`benchmarks/compare-v2.mjs` 的 fixture 套件需要设置为 `true`；Docker Compose 不设置该变量。
- `[browser].path` 与 `[video_browser].path` 分别指定网页与视频采集的 Chrome/Chromium；`[video_browser].user_data_dir` 设置后复用持久 profile，同一目录不能同时被两个 Chrome 实例占用。
- `server.trusted_proxies` 仅用于认证限流读取转发客户端地址；CORS 中间件不反射任意 Origin。
- SQLite 结构创建与旧的列迁移在 `backend/src/database/mod.rs`；v2 表结构与旧任务快照 SQL 分别来自 `contracts/sqlite/schema.sql` 与 `contracts/sqlite/legacy-migration.sql`。新增列使用 `add_column_if_missing`，不要引入独立迁移目录。
- 后端只在 cwd 存在 `frontend-dist/` 时托管静态前端；否则只提供 API。Vite 构建产物位于 `frontend/dist/`，静态托管需要复制或链接为 `frontend-dist/`。
- `/api/v2` 使用 `{request_id,data}` 与 `{request_id,error}` 结构，所有路由要求 Bearer JWT 并按用户隔离。v1 的 `/api/task`、`/api/plan`、`/api/admin`、`/api/metrics`、`/api/dashboard/stats` 使用 `{code,msg,data}`，需要认证；`/api/health`、`/api/auth` 公开；`/api/ws` 通过查询参数 `token` 认证。
- 旧任务通过 `GET /api/v2/legacy/tasks/{id}` 只读访问；旧 `test_task` 结果在首次启动时复制到 `v2_legacy_task_snapshot`，旧表不改写。旧计划在启动时迁移为 `v2_plan`（ID 前缀 `pln_`），失败项会记录 warn 并跳过；`/api/plan` 只作为兼容接口保留，计划和运行记录使用 `/api/v2/plans`。

## 浏览器与视频

- v2 浏览器采集入口为 `backend/src/capture/browser/`；采集器只通过 `BrowserHost`、`BrowserContext`、`Page` 管理进程与 CDP，不直接管理 Chrome 进程或 session 编号。旧的 `backend/src/engines/chromium.rs` 属于 v1。
- `BrowserHost` 使用独立进程组启动 Chrome，参数包含 `--remote-debugging-port=0` 与 `--no-sandbox`；端口和 WebSocket 路径来自 profile 的 `DevToolsActivePort`。未设置 `user_data_dir` 时使用临时 profile，关闭后删除。
- 每次采集创建独立 `BrowserContext` 与 `Page`；网站与视频各维护一个 host 池，host 在采集间复用，失败或关闭后在下一次采集重新启动。自动附加覆盖跨站 iframe 与嵌套 OOPIF。
- 取消通过 `CancellationToken`；采集器关闭 Page 与 Context，Attempt 记为 `cancelled`、`invalid`，原因 `canceled_partial`。Chrome 崩溃后 host 回收，下一次采集重新启动，进行中的采集记为失败。
- 网页采集的模态窗口由 `contracts/metrics.json` 的 `ModePolicy` 决定（`quick`/`full` 的指标、`stop_delay_ms`、`max_wall_ms`、`max_bytes`、`max_samples`）；README 中的模式表来自该目录。修改口径时同步更新 `contracts/` 与测试。
- 视频平台配置只反序列化 `name`、`url_keywords`、`detect_only`；选择器、等待与登录/验证提示在 `backend/src/platforms/profiles.rs` 与 `backend/src/capture/video/`。平台键为小写，未知或空名称被忽略；直链媒体为 `generic`。
- 视频采集通过 `video_browser.user_data_dir` 复用显式登录 profile；未配置该目录时，按 `user_id` 与平台派生内置登录资料目录，存在则使用持久上下文，否则使用匿名上下文。内置资料目录位于 `storage.secure_dir/login-browser-profiles/`，不读取旧 `video_cookie_store`；`/api/admin/video-cookies` 属于 v1 兼容接口。
- 视频 `detect_only=true` 不触发 `play()`；登录提示记为 `blocked + auth_required`，验证提示记为 `blocked + anti_bot_blocked`，Canvas 播放器记为 `unsupported + not_exposed`，DRM 媒体不读解密帧。
- 视频平台适配与访问限制依赖真实页面证据；平台验收需要测试网络与人工准备登录 profile。不要绕过登录、验证码、地区或 DRM 限制。
- 网页与视频的 DNS、TCP 指标缺少 Resource Timing 时，由 `executor::dispatch` 调用 `capture::light::download::probe_target_transport` 独立探测回填，来源名 `netpulse-network-probe`；探测失败保持原未观测原因。

## Docker 与 CI

- `docker-compose.yml` 使用相对持久卷 `./data`、`./logs`、`./config`、`./storage`，不使用硬编码宿主路径；容器内通过环境变量固定 `/app/data`、`/app/storage` 与 `/usr/bin/chromium`。
- `docker compose up -d` 拉取 `ghcr.io/syunss/netpulse-web:latest`，不构建本地源码；本地构建使用 `Dockerfile`。Dockerfile 为三阶段构建：Rust 1.101.0、Node 24.23.0 + pnpm 12.26.0、Debian trixie 运行镜像。
- 后端源码通过 `include_str!` 引用 `contracts/metrics.json` 与 `contracts/sqlite/*.sql`；Dockerfile 在编译阶段把这两个路径复制到 `/contracts`。修改这些路径或目录结构时同步更新 Dockerfile 与 `.dockerignore`。
- `.dockerignore` 排除 `.tools/`、`**/node_modules/`、`**/target/`、`**/dist/`、`frontend/screenshots/`、`tests/`、`experiments/`、`benchmarks/`、`prototype/`、`config/`、`storage/`、`data/`、`logs/`、数据库文件与 `.env*`；`contracts/` 保留。
- 镜像构建与推送工作流为 `.github/workflows/docker-build.yml`；`master` 推送且包含非 Markdown 变更时发布 `latest` 与提交标签，其他分支通过 `workflow_dispatch` 触发。
- 运行镜像需要持久化 `data`、`logs`、`config`、`storage`；`storage.secure_dir` 保存旧 Cookie 加密密钥等敏感状态，`video_browser.user_data_dir` 保存视频登录 profile。

## 验证

- 前端改动以 `pnpm build` 通过为完成条件；`pnpm dev` 不执行 TypeScript 项目构建。
- 后端改动至少执行 `cargo check`；涉及 SQLite、契约、调度或采集的改动运行对应模块测试，条件允许时执行完整 `cargo test`。
- 浏览器、视频与 fixture 测试需要 Chrome、Node 24 与 ffmpeg；测试使用真实临时 SQLite、真实 fixture 服务与真实 Chrome，不使用 Mock。
- 修改指标口径、表结构、迁移或导出时，同步运行 `python3 contracts/validate.py` 与相关 Rust 测试。
- 性能变化用 `benchmarks/compare-v2.mjs` 记录，按 `cold/warmup/warm`、fixture/external 与 quick/full 分层报告；完整模式耗时受模式窗口与媒体时长约束。
- 环境没有 Docker 守护进程时，只能对 Dockerfile 与 compose 做静态检查；应用代码修改不需要改动 Dockerfile，除非构建输入、契约嵌入路径或运行时依赖发生变化。
