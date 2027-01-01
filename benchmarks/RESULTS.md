# 旧版基线结果

- 运行：2027-01-01T07:13:57Z（北京时间 15:13），耗时 76.4 秒，174 个 API 请求，其中 4 个为预期的创建期拒绝。
- 版本：`refactor/netpulse-v2` 分支提交 `d0f7686dc88b984300f2c68729a56e4969f82cd5`；二进制 `backend/target/release/netpulse-web`，29,911,896 字节，SHA-256 `380f746f27cb601b855a014fc33763efbb843c61c59bef18ee29c3918c1fe31b`。
- 条件：旧版服务 `http://127.0.0.1:3100`，根目录 `config/config.toml`（`task.concurrency=5`、`timeout_seconds=120`），真实 Chrome `/home/fjgt/.local/bin/google-chrome` 无头模式。
- 外部页面：`https://www.baidu.com/robots.txt`（快速页面）、`https://www.baidu.com/`（完整页面）、`https://interactive-examples.mdn.mozilla.net/media/cc0-videos/flower.mp4`（视频）。
- 检查：7 项全部通过；明细见 `results/2027-01-01T07-13-57-030Z/summary.json`。

## 实测结果

### 网页固定等待

| 场景 | 任务执行时长 ms | page_open_time_ms | load_event_ms | load_event - page_open ms |
| --- | --- | --- | --- | --- |
| 快速页面第 1 次 | 5787 | 327.30 | 5106.84 | 4779.54 |
| 快速页面第 2 次 | 5937 | 372.10 | 5119.41 | 4747.31 |
| 快速页面第 3 次 | 5795 | 331.26 | 5111.83 | 4780.57 |
| 完整页面 | 6974 | 1212.40 | 6006.85 | 4794.44 |

快速页面导航到 load 约 0.3 秒，但任务执行约 5.8 秒；`load_event_ms` 在导航完成后固定 sleep 5 秒之后才写入，因此本身包含该等待。完整页面导航耗时增加到 1.2 秒，任务时长只相应增加到 7.0 秒，固定等待保持约 4.8 秒。

### 网页重复聚合

| 项 | 值 |
| --- | --- |
| repeat_count | 3 |
| 结果行数 | 1 |
| test_count | 3 |
| 任务执行时长 | 17428 ms（每次 5809 ms） |
| page_open_time_ms 聚合值 / 三次单次均值 | 327.21 / 343.55（偏差 4.8%） |
| load_event_ms 聚合值 / 三次单次均值 | 5118.18 / 5112.70（偏差 0.1%） |
| fcp_ms 聚合值 / 三次单次均值 | 131.30 / 130.40（偏差 0.7%） |
| 聚合字段是否呈求和形态 | 7 个对比字段均否 |

任务执行约 3 倍单次时长（17428 ms 对单次均值 5840 ms），结果只写 1 行，存储的是 3 次重复的均值；API 不返回重复内部单次样本。

### 视频重复次数

| 项 | repeat_count=1 | repeat_count=3 |
| --- | --- | --- |
| 任务执行时长 | 9551 ms | 7536 ms |
| 结果行数 | 1 | 1 |
| test_count | null | null |
| play_success | 1 | 1 |
| 视频测试日志条数 | 1 | 1 |

repeat_count=3 与 repeat_count=1 的时长比为 0.789，未出现三次执行；视频结果行的 `test_count` 固定为 null。

### 错误结果与缺失值

- `http://localhost:9/`：创建通过，执行期返回「不允许访问内网地址: localhost」。任务状态 `completed`，任务级 `error_msg` 为 null；结果行 `error_msg` 非空，31 个指标列为 null。
- 成功网页结果与 SQLite 实际行一致：`cls`、`tti_ms`、`total_speed_kbps`、`first_screen_ratio` 为 JSON null 且入库为 SQL NULL；`page_title` 在 robots.txt 场景为 null。
- 视频结果 `test_count` 在 API 与 SQLite 中均为 null。
- 创建期拒绝：`127.0.0.1`、`192.168.1.4`、`10.10.10.2`、`100.87.50.110` 返回 HTTP 200 + 业务码 1000 + 「不允许访问内网地址: …」，未创建任务。校验错误使用 HTTP 200 承载业务失败，调用方需要检查 `body.code`。

### 浏览器并发串行

- 两个网页任务同时创建，任务 `started_at` 相差 158 ms，运行区间重叠 5757 ms。
- 两个任务总墙钟 12978 ms，单任务平均执行 5839.67 ms，比值 2.222。
- 服务日志：浏览器槽位等待 0 ms 与 5347 ms，持有 5462 ms 与 6411 ms。任务级并发存在，浏览器槽位串行。

## 不可测项

- 旧版 API 无法测试 fixture-lab 本地服务：现有入口全部是回环、私网或 CGNAT 地址，创建期与执行期校验均拒绝；拒绝证据已保存。
- 旧版与新版之间的倍数比较未由本脚本计算；新旧比较需 manager 用可比负载统一计算。
- 固定 5 秒等待没有独立埋点，只能由 `load_event_ms` 与 `page_open_time_ms` 差值及任务墙钟佐证。
- 重复聚合的内部单次样本无法从 API 读取。
- 外部页面与媒体依赖本机网络条件；本次具体 URL 与实测值见 `manifest.json`。

## 文件

- 脚本：`baseline.mjs`，运行入口 `run-baseline.sh`，说明 `README.md`。
- 证据目录：`results/2027-01-01T07-13-57-030Z/`，包含 `manifest.json`、`requests.json`、`summary.json`、`tasks/*.json` 与 `exports/*.xlsx`。
- 复跑：`node benchmarks/baseline.mjs`，或 `benchmarks/run-baseline.sh` 自动启动旧版服务。
