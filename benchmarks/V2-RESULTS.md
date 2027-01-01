# 新版基线对比结果

## 版本与条件

- 新版二进制：`backend/target/release/netpulse-web`，37,343,152 字节，SHA-256 `de21c6efdf4e055562d29b363b7a0f731623342fe5e8d2dac9930a7719b30076`，健康检查版本 `0.1.0`，构建时间 2027-01-01T18:39+08:00。
- 旧版二进制副本：`.tools/baseline/netpulse-web-d0f7686`，29,911,896 字节，SHA-256 `380f746f27cb601b855a014fc33763efbb843c61c59bef18ee29c3918c1fe31b`，对应提交 `d0f7686`。
- 仓库 HEAD：`d0f7686`（工作区含新版实现）；Node v24.23.0；Headless Chrome 131（`/home/fjgt/.local/bin/google-chrome`），同机、同浏览器配置。
- fixture：由 `tests/fixtures/fixture-process.mjs` 启动，动态端口；媒体清单 4 个片段（ad 4s、feature 12s、feature-b 8s、landing 6s），视频场景使用 `/video/landing.html` 与 `landing.mp4`。
- 新版进程：fixture 与 external 套件均使用 `127.0.0.1:3010`（避开其他进程占用的 3000），数据库 `.tools/baseline/compare-new.db`。仅 fixture 套件进程设置 `NETPULSE__TASK__ALLOW_PRIVATE_TARGETS=true`，external 套件为 false；`serviceLifecycle` 记录了每次启动的 `allowPrivateTargets`。
- 旧版进程：`127.0.0.1:3110`，数据库 `.tools/baseline/compare-old.db`；不设置 allow_private_targets。
- 证据：
  - 核心 fixture：`benchmarks/v2-results/2027-01-01T10-41-16-376Z/`（51.4 秒）
  - external 参照：`benchmarks/v2-results/2027-01-01T10-42-28-605Z/`（97.4 秒）

## 核心 fixture 结果（新版 quick/full）

场景定义：`website.quick` = `/site/standard.html`、repeat_count=2；`website.full` = `/site/metrics.html`、repeat_count=1；`video.quick` 与 `video.full` 均为 `/video/landing.html`、repeat_count=1。每个场景 3 个阶段：cold（新进程首个任务）、warmup（同场景成功一次）、warm（warmup 后空闲 2s）。

| 场景 | 阶段 | 创建到终态 ms | 首屏/首帧指标 ms | 有效完整率 | 进程树峰值 RSS MiB | 服务进程峰值 RSS MiB | 峰值进程(Chrome) | CPU 秒 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| website.quick | cold | 667 | fcp 31.7 | 2/2 | 885.1 | 23.7 | 11 (10) | 0.90 |
| website.quick | warmup | 452 | fcp 32.7 | 2/2 | 893.3 | 25.7 | 10 (9) | 0.37 |
| website.quick | warm | 445 | fcp 24.5 | 2/2 | 892.7 | 26.8 | 10 (9) | 0.45 |
| website.full | cold | 3361 | fcp 27.8 | 1/1 | 904.5 | 23.5 | 11 (10) | 1.43 |
| website.full | warmup | 3232 | fcp 26.8 | 1/1 | 920.1 | 25.7 | 10 (9) | 1.12 |
| website.full | warm | 3288 | fcp 17.9 | 1/1 | 919.2 | 26.0 | 10 (9) | 1.03 |
| video.quick | cold | 600 | startup 7.5（first_frame 事件推导 219.1） | 1/1 | 962.8 | 35.1 | 12 (10) | 0.85 |
| video.quick | warmup | 448 | startup 62.1（first_frame 事件推导 249.44） | 1/1 | 994.6 | 37.0 | 11 (10) | 0.48 |
| video.quick | warm | 401 | startup 65.3（first_frame 事件推导 211.6） | 1/1 | 1013.0 | 37.3 | 11 (10) | 0.39 |
| video.full | cold | 6795 | startup 1.6（first_frame 事件推导 214.59） | 1/1 | 1019.9 | 35.1 | 12 (11) | 2.44 |
| video.full | warmup | 6746 | startup 60.1（first_frame 事件推导 234.86） | 1/1 | 1026.9 | 37.3 | 11 (10) | 2.11 |
| video.full | warm | 6746 | startup 82.1（first_frame 事件推导 320.27） | 1/1 | 1029.0 | 37.6 | 11 (10) | 2.01 |

- 首屏/首帧：网页取 `website.fcp_ms`，视频取 `video.startup_ms`；括号内为 `created_at→attempt.started_at + first_frame.at_ms` 的事件推导值，不是 `startup_ms` 本身。
- `video.quick` 的契约窗口 `stop_event=first_frame_or_ended`、`stop_delay_ms=0`，任务在首帧后结束（约 0.4–0.6 秒）；`video.full` 的窗口为 `playback_target_or_ended`（`effective_play_ms=60000`、`max_wall_ms=90000`），6 秒的 landing 视频播放到结束（约 6.7 秒）。外部参照中 media 时长与网络条件不同，耗时随媒体与条件变化。
- 有效完整率：8 个非 warmup 任务（cold+warm）聚合为 10/10 = 1.0；计入 warmup 的 12 个场景任务共 15/15；批量任务不计入完整率汇总。完整项判定：latest attempt `status=completed`、`validity=valid`，且全部 `task.metric_ids` 为 `observed`/`nullable`/`unsupported`。
- 服务进程启动到健康检查：fixture 套件 5 次启动为 207.7–228.7 ms，单独记录在 `serviceLifecycle`，不计入任务延迟。
- 进程树 RSS 为服务与 Chrome 子孙进程 VmRSS 求和，共享页会重复计入，不等同于物理内存占用；服务进程自身峰值 RSS 为 23.5–37.6 MiB。
- 对账检查：**206 pass / 0 fail / 0 skip**。

### 修复验证（此前两个视频缺陷）

- `video.media_payload_bytes`：fixture 6 次视频任务均为 98,067 字节，fixture 服务端 `/media/landing.mp4` 单次 206 Range 响应 `bytesSent=98,067`，比值 1.000；检查 `video_media_bytes_match_fixture` 全部通过。此前该值为 196,134（2 倍）的问题已修复。
- `video.startup_ms`：fixture 6 次视频任务为 1.6–82.1 ms（此前 5/6 为 0），与 attempt 的 `first_frame` 事件口径一致；检查 `video_startup_consistent_with_first_frame_event` 全部通过。
- 网页 `website.transfer_bytes` 与 fixture 文档正文保持约 1.03 倍（含响应头）；状态码、导出、事件、SQLite 行数与 fixture 记录对账全部通过，无剩余失败项。

### 批量吞吐（fixture）

| 批量 | 任务数 | 墙钟 ms | 吞吐 tasks/min | 单任务创建到终态 ms | 峰值进程树 RSS MiB | 峰值进程(Chrome) | CPU 秒 | 平均 CPU% |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 默认 quick 批量 | 4 | 913.8 | 262.64 | 644/579/716/781（均值 680，p95 781） | 1888.8 | 21 (20) | 1.06 | 115.2 |
| 高并发 quick 扩展 | 8 | 1172.2 | 409.49 | 577/679/947/892/1018/690/1020/763（均值 823.25，p95 1020） | 1947.7 | 22 (21) | 1.45 | 123.4 |

- 高并发批量在 `summary.throughput.batches` 中标记 `taskClass=throughput-extension`、`defaultQualityMode=false`，仅用于吞吐扩展观测，不是默认质量模式，不替代 quick/full 的完整率与延迟口径；`COMPARE_HIGH_BATCH_SIZE` 默认 8，设为 0 可关闭。
- 批量场景使用 website.quick、repeat_count=1；有效完整率汇总与 `comparison.coreLatency` 均不包含批量任务。
- 服务进程自身峰值 RSS：默认批量 40.9 MiB，高并发扩展 41.4 MiB。

## external 参照（不混入核心延迟）

条件：同机、同浏览器；新版与旧版使用相同 URL；旧版为 `legacy`、无 quick/full；外部 URL 为 `https://www.baidu.com/robots.txt` 与 `https://interactive-examples.mdn.mozilla.net/media/cc0-videos/flower.mp4`。`comparison.coreLatency.scope=fixture`，`comparison.external.includedInLatencyComparison=false`；仅并列记录原始值，不计算跨窗口倍数。

| 版本/模式 | 场景 | cold ms | warmup ms | warm ms | 首屏/首帧指标（cold/warmup/warm ms） |
| --- | --- | --- | --- | --- | --- |
| 新版 quick | website | 556 | 387 | 444 | fcp 119.0 / 152.6 / 131.6 |
| 新版 full | website | 1621 | 1725 | 1567 | fcp 141.8 / 346.0 / 169.2 |
| 新版 quick | video | 1256 | 849 | 2321 | startup 322.2 / 194.8 / 1128.5 |
| 新版 full | video | 7829 | 7996 | 6209 | startup 1250.0 / 1278.2 / 189.7 |
| 旧版 legacy | website | 5827 | 5790 | 5796 | fcp_ms 142.9 / 158.5 / 139.5 |
| 旧版 legacy | video | 8819 | 7598 | 7629 | first_play_time_ms 553.22 / 554.28 / 569.33 |

- 新版 external 有效完整率：8/8 = 1.0（非 warmup 任务）。
- 旧版 completeness：不适用；6 个旧任务各产生 1 个 `old_item_attempt_semantics` skip，不参与完整率或核心延迟对比。
- 对账检查：**162 pass / 0 fail / 6 skip**。
- 外部服务进程启动到健康：新版 203.9–246.1 ms，旧版 207.0–215.9 ms。
- 资源（进程树峰值 RSS，VmRSS 求和）：新版 external 网页 847.2–910.8 MiB、视频 997.6–1054.8 MiB，10–12 进程；旧版网页 1014.4–1023.0 MiB、视频 1164.3–1171.6 MiB，11–12 进程。服务进程自身 RSS：新版 23.6–43.0 MiB，旧版 21.2–25.2 MiB。
- 外部 URL 依赖本机 DNS 与公网连通性；运行时间、URL、浏览器与环境记录在对应 `summary.json` 的 `comparison.external.conditions` 与任务证据中。

## 测试脚本侧修复（非应用缺陷）

- 只读 SQLite 看不到未 checkpoint 的 WAL 数据；脚本改为复制数据库、WAL、SHM 到 `.local` 快照后读取。
- 目标端口被其他服务占用时曾误连；脚本在启动前检测目标地址是否已被占用并失败报错，不再复用未知服务。
- 事件接口分页按源码上限使用 `limit=200`。

## 复现

```bash
# 核心 fixture（目标端口可覆盖；本次使用 3010）
COMPARE_SUITES=fixture COMPARE_NEW_BASE_URL=http://127.0.0.1:3010 node benchmarks/compare-v2.mjs

# external 参照
COMPARE_SUITES=external COMPARE_NEW_BASE_URL=http://127.0.0.1:3010 node benchmarks/compare-v2.mjs

# 离线自检
node benchmarks/compare-v2.mjs --selfcheck
```

fixture 套件默认只给新版进程注入 `NETPULSE__TASK__ALLOW_PRIVATE_TARGETS=true`；高并发 quick 批量由 `COMPARE_HIGH_BATCH_SIZE` 控制（默认 8，0 关闭）。
