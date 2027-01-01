# NetPulse 基准采集

本目录包含两套脚本：

- `baseline.mjs`：旧版 d0f7686 行为基线，证据在 `results/`。
- `compare-v2.mjs`：新版 `/api/v2` 对比基准（fixture 对账、item/latest attempt、完整率、创建到终态与首屏/首帧、批量吞吐、资源采样、冷/预热分层），说明见 `COMPARISON.md`，真实运行结果见 `V2-RESULTS.md`；离线自检 `node benchmarks/compare-v2.mjs --selfcheck` 已通过。

`baseline.mjs` 针对旧版分支 `refactor/netpulse-v2` 的提交 `d0f7686`，通过真实 HTTP API 驱动后端，采集任务终态、结果行、导出文件、请求耗时与 SQLite 实际入库值。

## 运行

前置条件：

- 仓库根目录的 `config/config.toml` 已配置浏览器路径、SQLite 路径与端口；旧版默认端口为 `3100`。
- 已构建旧版二进制 `backend/target/release/netpulse-web`。
- 外部页面与媒体在本机网络下可访问。

直接运行：

```bash
node benchmarks/baseline.mjs
```

自动启动旧版服务（未运行时）：

```bash
benchmarks/run-baseline.sh
```

脚本首次运行会在 `.tools/baseline/netpulse.db` 为空时注册管理员账号，凭据保存在 `benchmarks/.local/credentials.json`（权限 0600，已被 `.gitignore` 忽略）。也可通过环境变量 `NETPULSE_USERNAME` 与 `NETPULSE_PASSWORD` 传入既有账号。脚本输出与证据中不写入 JWT 与密码。

## 采集场景与检查

| 场景 | 任务 | 关键检查 |
| --- | --- | --- |
| `website_single_1..N` | 网页任务，repeat_count=1，重复 N 次 | 任务执行时长不低于 5 秒；`page_open_time_ms` 低于 3 秒；`load_event_ms - page_open_time_ms` 不低于 4 秒 |
| `website_repeat` | 网页任务，repeat_count=3 | 仅 1 行结果，`test_count=3`，聚合值与三次独立单次均值接近且不呈求和形态 |
| `website_full` | 第二个公开页面，repeat_count=1 | 与快速页面共存时仍出现固定等待增量 |
| `website_error` | 私网/回环 URL，repeat_count=1 | 任务状态 `completed` 且任务级 `error_msg` 为 null，结果行 `error_msg` 非空、指标列为 null |
| `video_single` / `video_repeat` | 公开视频 URL，repeat_count=1 与 3 | 仅 1 行结果、`test_count` 为 null、日志仅 1 条视频测试、时长不呈三倍 |
| `browser_serialization` | 两个网页任务同时创建 | 任务 `started_at`/`finished_at` 区间重叠，总墙钟约为单任务两倍，服务日志出现槽位等待 |
| `fixture_rejection` | 对回环、私网、CGNAT 地址逐一尝试创建网页任务 | 全部返回 HTTP 200 + 业务码 1000「不允许访问内网地址」且不产生任务；与 `website_error` 的执行期拒绝共同构成 fixture 不可测证据 |

每个场景都会下载 `GET /api/task/:id/export?format=xlsx` 并记录字节数、SHA-256 与耗时。

## 证据文件

每次运行写入 `benchmarks/results/<runId>/`：

- `manifest.json`：运行时间、二进制哈希、Git 提交与测量参数。
- `requests.json`：每个 API 请求的方法、路径、状态码与耗时。
- `tasks/<label>.json`：任务详情、结果行、任务日志、导出元数据、SQLite 实际行、服务器浏览器槽位日志、API 耗时。
- `exports/<label>_<taskId>.xlsx`：导出文件原始字节。
- `summary.json`：各项检查的期望值、实测值、判定与不可测项。
- `benchmarks/results/latest.json`：最近一次运行的汇总路径。

## 环境变量

| 变量 | 默认值 | 说明 |
| --- | --- | --- |
| `NETPULSE_BASE_URL` | `http://127.0.0.1:3100` | 旧版服务地址 |
| `NETPULSE_BINARY` | `backend/target/release/netpulse-web` | 启动服务使用的二进制 |
| `NETPULSE_DB_PATH` | `.tools/baseline/netpulse.db` | SQLite 实际入库证据来源 |
| `NETPULSE_LOG_DIR` | `.tools/baseline/logs` | 浏览器槽位日志来源 |
| `NETPULSE_USERNAME` / `NETPULSE_PASSWORD` | 无 | 使用既有账号；未提供时读取 `.local/credentials.json` 或注册首个管理员 |
| `BASELINE_FAST_PAGE_URL` | `https://www.baidu.com/robots.txt` | 快速页面 |
| `BASELINE_FULL_PAGE_URL` | `https://www.baidu.com/` | 第二个页面 |
| `BASELINE_VIDEO_URL` | `https://interactive-examples.mdn.mozilla.net/media/cc0-videos/flower.mp4` | 视频页面 |
| `BASELINE_ERROR_URL` | `http://localhost:9/` | 触发执行期私网校验失败的 URL（hostname 通过创建校验，解析到回环地址后被拒绝） |
| `BASELINE_BLOCKED_URLS` | `http://127.0.0.1:4310/,http://192.168.1.4:4310/,http://10.10.10.2:4310/,http://100.87.50.110:4310/` | 创建期拒绝探测地址，逗号分隔 |
| `BASELINE_REPEAT_COUNT` | `3` | 重复次数 |
| `BASELINE_SINGLE_RUNS` | `3` | 单次网页任务重复次数 |
| `BASELINE_ONLY` | 空（全部） | 只运行指定场景，如 `video_single,video_repeat` |
| `BASELINE_TASK_TIMEOUT_MS` | `420000` | 单任务等待终态超时 |
| `BASELINE_STRICT` | `0` | 为 `1` 时存在未通过检查则退出码为 1 |

## 已知边界

- 旧版 API 的创建校验拒绝 IP 字面量的回环、私网与 CGNAT（100.64/10）地址，执行期的 `validate_url_safety` 还会拒绝解析到这些地址的主机名；fixture-lab 的本地服务无法通过旧 API 测试。本地精确采集由新版引擎与测试直接完成；本脚本只用公开页面采集旧版基线，并用 `website_error` 场景记录拒绝路径。
- 旧版视频任务未读取 `repeat_count`；视频结果行的 `test_count` 固定写入 null。
- 本脚本只输出旧版测量结果，不计算与新版之间的倍数。新旧比较需要 manager 以可复现的可比负载统一计算。
- 外部页面与视频依赖本机网络条件，本次运行的具体 URL 与实测值记录在 `manifest.json` 与 `summary.json`。
