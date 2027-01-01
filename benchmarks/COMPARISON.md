# 新版 `/api/v2` 对比基准

本文件说明 `benchmarks/compare-v2.mjs` 的测量口径、对账校验与运行方式。旧版基线保持原样，保存在 `benchmarks/results/`、`benchmarks/baseline.mjs` 与 `benchmarks/RESULTS.md`。

## 当前状态

- 脚本通过新版 `/api/v2` 路由执行真实测量，测试地址可以配置。
- 离线自检已通过：`node benchmarks/compare-v2.mjs --selfcheck` 校验契约样本的 execution/completeness/playback 汇总、`tests/fixtures` 启动与媒体清单、`/proc` 资源采样。
- 修后实测（2027-01-01，新版二进制 SHA-256 `de21c6ef…b30076`）：fixture `206 pass / 0 fail / 0 skip`，external `162 pass / 0 fail / 6 skip`（旧版语义跳过）；证据 `v2-results/2027-01-01T10-41-16-376Z/` 与 `v2-results/2027-01-01T10-42-28-605Z/`，完整结果与修复验证见 `V2-RESULTS.md`。旧版二进制已保留在 `.tools/baseline/netpulse-web-d0f7686`（SHA-256 `380f746f…c1fe31b`）。

## 运行

```bash
# 离线自检（不需要新版服务）
node benchmarks/compare-v2.mjs --selfcheck

# 本地 fixture 基准（新版专属；旧版对 fixture 不可比）
COMPARE_SUITES=fixture benchmarks/run-compare.sh

# 外部站点新旧并列（旧版会以独立端口和独立数据库启动）
COMPARE_SUITES=fixture,external benchmarks/run-compare.sh

# 仅旧版外部站点 cold/warmup/warm 参考（用于先验证旧路径或提供旧版参照）
COMPARE_SUITES=old-external benchmarks/run-compare.sh
```

脚本默认托管启动与停止两端服务：

- 新版：`http://127.0.0.1:3000`，独立数据库 `.tools/baseline/compare-new.db`。默认二进制 `backend/target/release/netpulse-web`。
- 旧版：`http://127.0.0.1:3110`，独立数据库 `.tools/baseline/compare-old.db`。默认二进制 `.tools/baseline/netpulse-web-d0f7686`。
- 两者的日志、截图、Excel、secure 目录均通过 `NETPULSE__...` 环境变量指向 `.tools/baseline/compare-*`，不改动根 `config/config.toml`。
- 仅在 fixture 套件启动新版进程时设置 `NETPULSE__TASK__ALLOW_PRIVATE_TARGETS=true`（`serviceLifecycle` 中记录每次启动的 `allowPrivateTargets`）；external 套件启动的新版进程与旧版进程都不设置该变量。若设置 `COMPARE_MANAGE_NEW=0` 复用外部进程，该变量无法由脚本注入，需自行确认。

若新版配置项名称不同，通过 `COMPARE_NEW_ENV='{"KEY":"VALUE"}'` 补充环境变量。若服务由外部启动，设置 `COMPARE_MANAGE_NEW=0` / `COMPARE_MANAGE_OLD=0` 与对应 `*_BASE_URL`；此时冷启动阶段标记为跳过并记录原因。

fixture 服务由 `tests/fixtures/fixture-process.mjs` 启动，端口 0 动态分配，控制接口来自 `tests/fixtures/fixture-control.mjs`。每个任务前调用 `/__control/reset`，任务后读取 `/__control/requests` 与 `/__control/media` 对账。

## 场景与分层

| 套件 | 任务 | 目标 |
| --- | --- | --- |
| fixture | `website.quick`、`website.full`、`video.quick`、`video.full` | fixture 本地页面与媒体；重复次数默认 webpage 2、video 1 |
| fixture | `batch-website-quick` | 同时创建 4 个 website.quick 任务，统计批量吞吐 |
| fixture | `batch-website-quick-high` | 默认 8 个 website.quick 并发的高并发吞吐扩展场景；`taskClass=throughput-extension`、`defaultQualityMode=false`，不是默认质量模式，`COMPARE_HIGH_BATCH_SIZE=0` 可关闭 |
| external | `website.quick`、`website.full`、`video.quick`、`video.full`（新版） | 同一公开 URL；旧版另跑 `website.legacy`、`video.legacy` |

每个场景默认三个阶段：

- `cold`：重启服务进程，健康检查通过后创建该进程的第一个任务。进程启动到 health 的耗时单独记入 `serviceLifecycle`，不混入任务延迟。
- `warmup`：同场景、同类型成功一次（最多 2 次），成功后空闲 `COMPARE_IDLE_MS`（默认 2000ms）。
- `warm`：空闲后创建的任务；按服务端 `finished_at` 与 `created_at` 计算空闲间隔并断言不低于阈值的 80%。

`quick`/`full` 仅在新版内部比较；旧版标记为 `legacy`，没有 mode、item、attempt、validity 概念。fixture 套件对旧版标注 `comparable:false`，不生成旧版 fixture 分母。

## 指标口径

- **有效完整率**：按 `contracts/validate.py` 的规则，从结果接口的 `items` 取每个 item 的 latest attempt；当 attempt `status=completed`、`validity=valid`，且该 attempt 中存在全部 `task.metric_ids` 且状态为 `observed`/`nullable`/`unsupported` 时，该 item 计入完整。完整率 = 完整 item 数 / item 总数。脚本独立重算并与 `task.completeness` 对账。
- **创建到终态**：`task.finished_at - task.created_at`（服务端时间戳）；另附客户端从创建请求到观察到终态的墙钟 `create_to_terminal_observed_ms`。
- **首屏/首帧**：网页首屏取 `website.fcp_ms`，视频首帧取 `video.startup_ms`。`create_to_first_screen_ms` 与 `create_to_first_frame_ms` 为 `created_at→attempt.started_at` 加上述指标值的下限估计，不含 attempt 内浏览器启动与导航前置时间；视频另有 `first_frame` 事件推导值。原始指标值与各 item 值单独保留。
- **批量吞吐**：默认 4 个 website.quick 任务同时创建，从创建请求开始到全部终态的墙钟，统计 tasks/min、items/min 以及各任务创建到终态时长的均值与 p95。批量场景不计入有效完整率汇总。
- **资源消耗**：200ms 采样 `/proc` 中服务进程及其子孙进程（含 Chrome），汇总 CPU 秒数、平均 CPU%、进程树峰值 RSS、服务进程峰值 RSS、峰值进程数与 Chrome 进程数。首次采样前已退出进程的 CPU 与采样间隙的峰值可能被低估；峰值 RSS 是对各进程 VmRSS 求和，Chrome 多进程共享页会被重复计入，不能视为物理内存占用。结果中明确标注。

## 对账校验

每任务根据可用接口执行以下检查（不可用则标 `skip` 并记录原因）：

1. `items` 数量等于 `target_count × repeat_count`，`latest_attempt_id` 等于最后一条 attempt。
2. 由 items/latest attempt 独立计算的 execution、completeness、playback 与 task 汇总一致。
3. `task.metric_ids` 被详情中的指标定义覆盖，并落在 `/api/v2/metrics` 对应 mode 的策略内。
4. 网页主文档状态码为 200；视频 HTTP 状态为 2xx/3xx，且每次 `playback.state=played` 的 latest attempt 都有 `video.startup_ms`。
5. fixture 套件：fixture 记录存在目标文档 200 请求；视频存在 media 请求且 `video.media_payload_bytes>0`；状态码与 fixture 记录一致；网页 `website.transfer_bytes` 与 fixture 文档正文在响应头误差范围内一致（0.95–1.25 倍）；视频 `video.media_payload_bytes` 总量与 fixture `bytesSent` 在 ±10% 内一致；`playback.state=played` 且 `first_frame` 事件大于 50ms 时 `video.startup_ms` 不应为 0。
6. 事件接口可用时，`task.created`/`task.finished`/`attempt.finished`/`sample.recorded` 数量与结果计数一致。
7. SQLite 可读时，`v2_task` 状态以及 `v2_item`/`v2_attempt`/`v2_sample`/`v2_artifact` 行数与结果接口一致。默认读取 `.tools/baseline/compare-new.db`；WAL 只读打开失败时复制到 `.local/` 快照再读。
8. 导出接口返回内容可解析：ndjson 校验 `export_header.task_ids` 含当前任务且 metric 行 context 指向当前任务；xlsx/csv/json 校验字节数与结构。
9. cold 任务创建时间晚于该服务进程启动时间；warm 任务在 warmup 成功结束并空闲后创建。

导出端点已实现（`/api/v2/tasks/{id}/export`，默认 xlsx，支持 xlsx/csv/json）；脚本按响应 content-type 解析并保存原始文件；导出不可用时记录 `available:false` 并使 `export_downloaded` 检查失败，不静默跳过。事件接口分页上限按源码限制使用 `limit=200`。

## 新旧对比边界

- 旧版 fixture：不可比。旧版 `validate_url_safety` 拒绝回环、私网与 CGNAT，fixture 无公网入口；拒绝证据保留在旧基线结果中。
- 旧版完整率：不可比。旧版没有 item/attempt/validity，旧分母不参与任何对比。
- quick/full：仅在新版内分层。旧版没有 mode；旧版外部运行标为 `legacy`。
- 外部站点：新旧只做共享指标的并列展示（字段与时间戳），不计算倍数；两者观察窗口与指标定义不同。外部 URL 结果不参与核心延迟对比（`comparison.coreLatency.scope=fixture`，`comparison.external.includedInLatencyComparison=false`），只作为带条件的外部参照；URL、运行时间、浏览器与环境记录在 `manifest.json`。
- 首屏/首帧：同时保留原始指标值与创建到可用时间的下限估计，避免把不同起点混为同一量。

## 证据目录

`benchmarks/v2-results/<runId>/`：

- `manifest.json`：环境、二进制 SHA-256、Git 提交、服务生命周期（含启动到 health 耗时）、fixture 媒体清单。
- `requests.json`：所有 API 请求的方法、路径、状态码、耗时与 request_id（不含 JWT）。
- `tasks/<label>.json`：任务、items/latest attempt、指标样本、时间戳、资源采样、fixture 对账、导出元数据与检查明细。
- `exports/<label>.<ext>`：导出原始字节。
- `summary.json`：检查结果、对比视图、有效完整率、吞吐与不可测项。
- `benchmarks/v2-results/latest.json`：最近一次运行的位置。

## 主要环境变量

| 变量 | 默认值 | 说明 |
| --- | --- | --- |
| `COMPARE_SUITES` | `fixture` | 逗号分隔：`fixture`、`external`、`old-external`（仅旧版外部） |
| `COMPARE_PHASES` | `cold,warmup,warm` | 场景阶段 |
| `COMPARE_NEW_BASE_URL` / `COMPARE_OLD_BASE_URL` | `http://127.0.0.1:3000` / `http://127.0.0.1:3110` | 服务地址 |
| `COMPARE_NEW_BIN` / `COMPARE_OLD_BIN` | 见上文 | 二进制路径 |
| `COMPARE_MANAGE_NEW` / `COMPARE_MANAGE_OLD` | `1` | 是否由脚本重启与托管 |
| `COMPARE_NEW_ENV` / `COMPARE_OLD_ENV` | `{}` | 额外环境变量 JSON |
| `COMPARE_FIXTURE_HOST_ALIAS` | 无 | fixture 目标主机别名（默认 127.0.0.1） |
| `COMPARE_FIXTURE_WEBSITE_QUICK_PATH` 等 | 见脚本 | fixture 目标路径 |
| `COMPARE_EXTERNAL_WEBSITE_URL` / `COMPARE_EXTERNAL_VIDEO_URL` | baidu robots / MDN flower.mp4 | 外部目标 |
| `COMPARE_V2_EXPORT_QUERY` | 空 | 追加到导出路径的查询串，如 `format=xlsx` |
| `COMPARE_V2_DB_PATH` | `.tools/baseline/compare-new.db` | SQLite 对账路径 |
| `COMPARE_BATCH_SIZE` | `4` | 默认 quick 批量任务数 |
| `COMPARE_HIGH_BATCH_SIZE` | `8` | 高并发 quick 吞吐扩展场景任务数；`0` 关闭；仅吞吐扩展，不替代 quick/full 质量口径 |
| `COMPARE_TASK_TIMEOUT_MS` | `240000` | 单任务等待终态超时 |
| `COMPARE_STRICT` | `0` | 为 1 时存在检查失败则退出码非零 |

所有端点路径均支持 `COMPARE_V2_*_PATH`、`COMPARE_OLD_*_PATH`、`COMPARE_AUTH_*_PATH` 覆盖；完整列表见脚本开头 `config.paths`。
