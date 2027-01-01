# NetPulse v2 测量契约

版本：contract `1.0.0`，API `2.0.0`，指标目录 `1.0.0`。实现位于 `backend/src/measurement/`；本目录不依赖后端代码，JSON Schema 之间通过 `$id` 引用。

## 记录层次与标识

`PlanItem`（计划模板）→ `PlanRun` → `Task` → `Item` → `Attempt` → `Sample`、`Artifact`。

`Task` 保存一次测试请求，`Item` 是“目标 × repeat_index”。`repeat_count=2` 必须生成两个 Item，`repeat_index` 为 1、2；重复不能通过追加 Attempt 实现。`Item.platform` 是逐 Item 的平台元数据：视频由 URL 注册表确定并持久化到 `v2_item.platform_key`，明确匹配通用适配器时写 `generic`，未匹配写 `unknown`；网页、下载、Ping 为 `null`。同一任务的不同目标可以属于不同平台，API 只读该元数据，不重新抓取 URL 识别。`Attempt` 是同一 Item 的一次执行，`sequence` 从 1 连续递增；重试生成新的 Attempt，`kind=retry` 且 `retry_of_attempt_id` 指向紧邻的前一个 Attempt。旧 Attempt 永久保留。

ID 前缀固定：`tsk_`、`itm_`、`att_`、`smp_`、`art_`、`pln_`、`pit_`、`run_`。ID 在相应实体范围内全局唯一；`sample_id`、`artifact_id`、`attempt_id` 使用 UUID 生成器（`measurement::ids`）。

## 执行、业务结果与数据状态

| 字段 | 枚举 | 语义 |
|---|---|---|
| `Task.status` | `queued`、`running`、`completed`、`failed`、`cancelled` | 调度生命周期。`completed` 仅表示派发流程正常结束，不表示指标成功。`failed` 表示执行器或任务级流程失败。`completed` 要求每个 Item 的最新 Attempt 都已到终态。 |
| `Attempt.status` | `running`、`completed`、`failed`、`cancelled` | 采集流程生命周期。`completed` 仅表示采集窗口正常结束；采样失败、访问受限、播放失败由 Sample 与 playback 表达。`failed` 必须有 `error`，`completed` 不得有 `error`，`cancelled` 必须带 `canceled_by_user` 并保留 `canceled_partial` 的无效证据。 |
| `Attempt.validity` | `valid`、`invalid` | 观测是否可用于统计。`invalid` 必须给出 `invalid_reasons`（`document_hidden`、`playback_rate_changed`、`canceled_partial`、`probe_conflict`）。取消的 Attempt 为 `invalid`，其余通常为 `valid`。 |
| `Attempt.playback.state` | `played`、`failed`、`blocked`、`not_started` | 仅视频使用。运行中的视频 Attempt 可写 `playback=null`；终态视频必须提供 Playback 对象。`play_success` 只在 `played` 时为真。自动播放受限即使出现 rVFC 帧也属于 `blocked`，不据此判定起播成功。`ended` 与 `canceled` 独立记录，不可同时为真。 |
| `Attempt.playback.startup_evidence` | `rvfc`、`loadeddata`、`null` | 起播耗时证据。`played` 必须给出证据；`blocked`、`not_started` 必须为空。 |
| `Sample.status` | `observed`、`nullable`、`not_collected`、`unsupported`、`collection_failed`、`blocked` | 单指标状态。 |

`Sample.status=observed` 必须有有限数值且不带 `reason`；0 是有效观测。其余状态 `value=null` 且必须有 `reason`。`nullable` 仅允许用于定义为可空的指标。原因码与状态分组：

| 状态 | 允许原因码 |
|---|---|
| `nullable` | `not_applicable`、`connect_reused`、`no_candidates`、`no_paint`、`no_observation`、`bytes_from_cache`、`bytes_unattributed_mse`、`bytes_unattributed_blob`、`resource_timing_unavailable` |
| `not_collected` | `window_closed`、`canceled_partial`、`canceled`、`collector_not_scheduled`、`not_reached` |
| `unsupported` | `not_exposed`、`codec_unsupported`、`drm_protected` |
| `collection_failed` | `timeout`、`process_exit`、`protocol_error`、`decode_error`、`storage_error`、`engine_not_available`、`network_failure` |
| `blocked` | `permission_denied`、`auth_required`、`anti_bot_blocked`、`policy_blocked`、`autoplay_blocked`、`region_blocked` |

`collection_failed`、`blocked` 不进入成功率或质量均值分母，也不推导为网络故障。原因码是稳定枚举，界面映射不修改存储值。

## 指标定义、单位与时间

`metrics.json` 定义全部指标：`metric_id`、`version`、中文标签、值类型、单位、`precision_digits`、可空性、范围、来源类型、允许聚合、`success_when` 与适用模式。时间戳统一为 UTC RFC3339、毫秒或微秒小数并以 `Z` 结尾。指标时间单位为毫秒，字节为整数，速率为 `byte_per_second`，帧率为 `frame_per_second`，状态码为整数，比率为 0 到 1，`score` 为无量纲值。字节与计数在 JSON 中接受 `0..9007199254740991`，超界必须拒绝，不能静默损失精度。比率前端可显示为百分比，存储与接口保持 0 到 1。

数值在写入时按定义精度取整（半值远离零），聚合值使用相同精度。观测窗口为 `{started_at, ended_at}`，开始包含、结束包含用于值确认，统计时间窗使用 `[from,to)`。Sample 的窗口是实际证据窗口，不等同于任务起止。

模式策略：

| 模式 | 必采指标 | 延后指标 | 窗口 |
|---|---|---|---|
| `website.quick` | 基础导航 8 项 + `website.fcp_ms`、`website.lcp_ms`、`website.cls` | 无 | 导航开始，至 `navigation_settled`；硬上限 15000 ms |
| `website.full` | `website.quick` 全部 + 长任务 2 项 + 资源计数 2 项 | 无 | 导航开始，至 `navigation_observers_settled`，条件达成后稳定等待 1000 ms；硬上限 30000 ms |
| `video.quick` | `dns_ms`、`tcp_ms`、`http_status`、`startup_ms`、`media_payload_bytes`、`manifest_bytes`、`segment_count` | 速率、重缓冲 4 项、FPS、帧计数 2 项、媒体时长 | `play()` 调用开始，至首帧或 ended，首帧确认后立即返回；无模式级墙钟上限 |
| `video.full` | 视频全部 19 项，含实际宽高与声明码率 | 无 | `play()` 调用开始，至 ended 或正常倍速有效播放达到 60000 ms；墙钟硬上限 90000 ms |
| `download.quick` | 9 项下载指标 | 无 | 字节预算 1 MiB 或完成；硬上限 30000 ms |
| `download.full` | 9 项下载指标 | 无 | 完整下载；硬上限 60000 ms |
| `ping.quick` | 5 项连通指标 | 无 | 20 个样本或完成；硬上限 15000 ms |
| `ping.full` | 5 项连通指标 | 无 | 100 个样本或完成；硬上限 60000 ms |

`stop_delay_ms` 只在 `stop_event` 条件达成后开始计时，不从窗口起点无条件等待；稳定等待不得越过 `max_wall_ms`。`max_wall_ms` 是硬截断。`effective_play_ms` 按正常倍速的有效播放时间计算，暂停、重缓冲和速率改变不计入有效播放目标；卡顿导致墙钟超过 90000 ms 时终止并标记窗口截断，不能宣称完成了 60000 ms 有效播放。`max_wall_ms=null` 表示模式不附加墙钟上限，执行器运行预算仍由任务运行配置约束。

`video.quick` 的延后指标不是必采指标，`Task.metric_ids` 不包含它们。采集器可以在快速结果中为它们写入 `status=not_collected`、`reason=window_closed`，也可以不写；两种情况在完整率计算中一致。`CreateTaskRequest.metric_ids` 只能选择当前模式的必采指标，不能通过请求把延后指标变成必采。

关键口径：

- 网页 `lcp_ms` 取观测窗口截止时的最后候选，不发送合成输入；`observed_window` 明确截止时点。无候选使用 `nullable` 加 `no_candidates`，硬截止前无法确认使用 `not_collected` 加 `window_closed`。FCP 存在条目即可报告；CLS 只统计 `hadRecentInput=false` 的会话窗口最大累计值，0 是有效值。连接复用与无连接使用 `nullable` 加 `connect_reused`，跨源无 Timing-Allow-Origin 且 CDP 无证据使用 `nullable` 加 `resource_timing_unavailable`。HTTP 404 仍是 `response_status=observed`，资源失败另计。
- 视频 `startup_ms` 从实际发起播放到其后首个 rVFC；没有 rVFC 时可用 `loadeddata`，`startup_evidence` 记录来源。自动播放没有可靠起点时使用 `nullable + no_observation`，不得倒推为 0。自动播放受限时 `startup_ms` 为 `blocked` 样本（原因 `autoplay_blocked`），即使 rVFC 已呈现首帧也不得据此判定起播。
- 视频 `media_payload_bytes` 仅统计主内容媒体载荷；Blob 场景无法归因时为 `nullable` 加 `bytes_unattributed_blob`；缓存命中可观测为 0 加 `bytes_from_cache`。MSE 通过 fetch/appendBuffer 归属。`manifest_bytes` 单列清单，不计入媒体载荷。`download_rate_bytes_per_second = media_payload_bytes * 1000 / (末字节时间 - 首字节时间)`，时间差为毫秒。
- 视频 `rebuffer_ratio = rebuffer_ms / (active_play_ms + rebuffer_ms)`；`active_play_ms` 排除暂停与重缓冲；首帧前等待属于起播。`observed_fps` 使用呈现帧增量除以有效播放时长；`duration_ms` 为媒体元素 `duration*1000`，与播放窗口分开。DRM 只观测状态与网络元数据，不读取解密帧；相关指标使用 `unsupported`。
- 视频 `dns_ms`、`tcp_ms` 取首个主内容媒体载荷请求的 Resource Timing；`http_status` 取该请求首个 CDP 响应状态码。Blob 媒体源产生的本地请求排除在主内容载荷外。

## Attempt、Sample 与汇总不变量

一次 Attempt 中每个必采指标恰好一个 Sample，`sample_id` 与 `metric_id` 在 Attempt 内唯一；`sample_id` 在数据库中全局唯一。延后指标只允许 `not_collected + window_closed`。终态 Attempt 必须覆盖全部必采指标；运行中 Attempt 只能保存生命周期，不得提前写入 Sample、Artifact 或时间线事件。终态 Attempt 的样本、Artifact、事件在单个事务内一次提交。

重试只追加 Attempt；取消保留旧 Attempt。`POST /api/v2/tasks/{id}/retry` 的 `item_ids` 为空时选择最新 Attempt 为 `failed` 或 `cancelled` 的 Item；显式列表可选择任意终态 Item。重试受 `max_attempts` 限制，已耗尽时返回 `409 conflict`。重试不修改目标、重复次数或既有样本。

汇总只取每个 Item 的最新 Attempt。原始结果接口和导出保留全部 Attempt。任务状态转移为 `queued→running`，`running→completed|failed|cancelled`；`queued` 可取消或失败。终态不可逆，同状态调用幂等。状态推进在 `BEGIN IMMEDIATE` 事务内读取当前状态并按旧状态条件更新，影响行数不为 1 时返回冲突；并发终态请求只有一个生效。任务取消在同一事务内把全部 `running` Attempt 改为 `cancelled`、`validity=invalid`、`invalid_reasons=["canceled_partial"]`、错误码 `canceled_by_user`，补齐必采样本为 `not_collected + canceled_partial`，必要时把视频播放占位写为 `not_started + canceled=true`，并追加 `canceled` 时间线事件、`attempt.finished` 与 `sample.recorded` 事件。状态写入后 `save_attempt` 拒绝任何新尝试。

- `execution`：按 Item 的最新 Attempt 状态计数：`planned=not_started+running+completed+failed+cancelled`。`completed` 只表示流程结束。
- `completeness={numerator,denominator,rate}`：分母是全部计划 Item（`target_count*repeat_count`）；分子是满足“最新 Attempt 状态为 completed、`validity=valid`、全部必采指标状态为 observed/nullable/unsupported”的 Item。blocked、collection_failed、not_collected、取消、执行失败均计入分母但不计入分子。延后指标不影响分子。`denominator=0` 时 `rate=null`。
- `playback={played,failed,blocked,not_started,denominator,rate}`：仅视频有；只统计 `validity=valid` 的最新 Attempt，无效 Attempt 仅保留原始证据和执行计数。分母是 `played+failed`，blocked 与 not_started 不计入可用播放分母。rate 在分母为 0 时为 null。
- 质量均值、成功率等指标聚合的分母只包含 `observed` 样本；blocked、collection_failed、not_collected、unsupported、nullable 分别进入 `counts`，不计入质量分母。数值 0 属于 observed，不得丢弃。
- ResultSet 顶层汇总累加各任务计数并按同一公式重算比率。混合任务类型的 Run 中，playback 只汇总视频任务；没有视频任务时为 null。

## /api/v2

所有路由要求 `Authorization: Bearer <JWT>` 并按所有者隔离；成功响应 `{request_id,data}`，错误响应 `{request_id,error:{code,message,retryable}}`。错误码：`invalid_request`、`not_found`、`forbidden`、`conflict`、`cursor_invalid`、`unsupported_mode`、`rate_limited`、`internal`。

| 方法与路径 | 请求/响应 | 成功状态 |
|---|---|---|
| `POST /api/v2/tasks` | `CreateTaskRequest` → `TaskDetail` | 201 |
| `GET /api/v2/tasks?page=1&page_size=20` | `TaskPage`，`page_size` 1..100，按 `created_at DESC,id DESC` | 200 |
| `GET /api/v2/tasks/{task_id}` | `TaskDetail` | 200 |
| `GET /api/v2/tasks/{task_id}/results` | `ResultSet`，`scope=task` | 200 |
| `POST /api/v2/tasks/{task_id}/retry` | `RetryTaskRequest` → `TaskDetail` | 202 |
| `POST /api/v2/tasks/{task_id}/cancel` | 无请求体 → `TaskDetail` | 202 |
| `GET /api/v2/tasks/{task_id}/export` | `?format=xlsx\|csv\|json`，默认 XLSX；二进制附件 | 200 |
| `GET /api/v2/metrics` | `{catalog_version,modes,metrics}` | 200 |
| `GET /api/v2/plans?page=1&page_size=20` | Plan 列表分页 | 200 |
| `POST /api/v2/plans` | `PlanCreateRequest` → `PlanDetail` | 201 |
| `GET /api/v2/plans/{plan_id}` | `PlanDetail` | 200 |
| `POST /api/v2/plans/{plan_id}/runs` | `{trigger:"manual"}` → `PlanRunDetail` | 202 |
| `GET /api/v2/plans/{plan_id}/runs?page=1&page_size=20` | PlanRun 分页 | 200 |
| `GET /api/v2/runs/{plan_run_id}/results` | `ResultSet`，`scope=run` | 200 |
| `GET /api/v2/runs/{plan_run_id}/export` | `?format=xlsx\|csv\|json`，默认 XLSX；二进制附件 | 200 |
| `POST /api/v2/overview` | `OverviewQuery` → `Overview` | 200 |
| `GET /api/v2/events` | 事件游标页 | 200 |
| `GET /api/v2/legacy/tasks/{legacy_task_id}` | 只读 `LegacyTask` | 200 |

创建任务时 `repeat_count` 默认 1，`max_attempts` 默认 1，`metric_ids` 默认取模式全部必采指标。`repeat_count` 与 `max_attempts` 为 1..100；`targets` 必须唯一且非空，最多 1000 个；`target_count * repeat_count` 使用带溢出检查的乘法并限制在 5000 以内。需要重复同一目标时使用 `repeat_count`。计划项沿用同样默认值；`enabled` 默认 true，`schedule=null` 表示手工运行。计划创建至少一个 Item。

`TaskDetail.items` 提供 Item 状态与 `attempt_ids`；完整样本、事件、Artifact 通过结果接口获取。`ResultSet.definitions` 列出该任务或 Run 的指标定义版本；读取旧结果时不改写版本。任务详情、任务结果与 Run 结果分别在单事务快照内读取，避免任务状态、Attempt、Sample 与 Artifact 混入不同提交时点。分页任务摘要通过批量查询任务、Item、最新 Attempt 与最新样本生成，不逐任务读取完整历史；分页摘要与单任务结果接口的汇总保持一致。

### 事件游标

`GET /api/v2/events` 参数：`after`（可选，不透明 `cur_` 游标）、`limit`（默认 100，1..200）、`task_id`、`plan_run_id`。事件按 SQLite 自增 `sequence` 升序；`after` 严格返回游标之后的事件。无 `after` 从保留区起点开始。`next_cursor` 始终非空，指向本页最后扫描位置，客户端原样传回；`has_more=true` 表示当前还有下一页。游标绑定任务/运行过滤条件，改变过滤条件复用旧游标返回 `cursor_invalid`。事件是变更通知，状态以任务/结果接口为准；事件载荷只含 `status` 与 `error_code`。

## 总览

`OverviewQuery` 的时间窗为 UTC 半开 `[from,to)`，`timezone` 为 IANA 时区，用于小时、日、周、月边界；周从周一开始。`granularity=total` 时 `bucket_start=null`。只纳入终态任务，且 `Task.finished_at` 位于时间窗内；`filters` 对任务类型、模式、计划、目标过滤。没有数据的桶/维度不生成系列，界面显示“无数据”。

时间归属：execution、completeness、playback 按任务 `finished_at` 所在桶；指标聚合按最新 Attempt 的 `Sample.observed_window.ended_at` 所在桶。只有最新 Attempt 进入总览，所有旧 Attempt 仍在结果与导出中。

`dimensions` 从 `target`、`task_type`、`mode`、`plan_id`、`platform` 选择，响应只包含选中键；`platform` 取 Item 元数据。`filters.platforms` 按 Item 平台过滤，任务内只有匹配 Item 进入系列。`metrics` 每项包含 `{metric_id,aggregation}`；`aggregation` 必须在该指标定义允许列表中。系列只为适用于该系列任务类型的指标生成聚合项。execution、completeness、playback 与聚合都按命中的 Item 及其最新 Attempt 统计，因此按平台或目标筛选不会把未命中的 Item 计入分母。`validity=invalid` 的最新 Attempt 只进入 execution 与原始证据，不进入指标聚合、completeness 分子或 playback 计数。

聚合规则：

- 分母是该系列该指标最新 Attempt 的 `observed` 样本数；blocked、collection_failed、not_collected、unsupported、nullable 只进入 `counts`。
- `mean`：`numerator=Σvalue`，`value=numerator/denominator`；`sum`：`value=numerator`；`min`、`max`：取观测极值，`numerator` 仍为 Σvalue。
- `success_ratio`：仅当定义有 `success_when` 时允许；`numerator` 是满足区间的 observed 样本数，`denominator` 是 observed 样本数，`value=numerator/denominator`，聚合结果 `unit=ratio` 且固定保留 4 位小数，不沿用状态码等源指标的精度。0/denominator 是有效零值。
- 分母为 0 时 `value=null`、`numerator=0`；`status` 按 `collection_failed > blocked > not_collected > unsupported > nullable > no_data` 选择首个存在的状态。分母大于 0 时 `status=observed`。

`comparison=previous_period` 时，基线窗口为 `[from-(to-from),from)`，使用相同时区、粒度、维度和过滤条件，输出独立的 `comparison.series`；桶标签使用绝对时间。`comparison=none` 时为 null。

异常定位：

- 聚合状态为 collection_failed、blocked、not_collected 且该指标有样本时输出对应异常；有非观测状态但无观测值时按 no_data 输出。证据取当前系列该指标首个匹配样本。
- 任务完整率未达到 1 时输出 `kind=no_data`、`metric_id=null` 的完整率异常，证据定位到未完成 Item 的最新 Attempt，`sample_id=null`。
- `value_shift` 只在 `anomaly_rule` 非空、基线与当前值均非空、两侧分母均不小于 `minimum_denominator` 时计算；`relative_change=abs(current-baseline)/abs(baseline)`，基线为 0 时当前值非 0 即触发。证据最多 20 条，按 task、item、attempt、sample 排序。
- 每条证据包含 `task_id`、`item_id`、`attempt_id` 与可选 `sample_id`，可由结果接口直接定位。

## SQLite 增量迁移与旧记录

新表全部使用 `v2_` 前缀。`sqlite/schema.sql` 创建 `v2_plan`、`v2_plan_item`、`v2_plan_run`、`v2_task`、`v2_item`、`v2_attempt`、`v2_sample`、`v2_attempt_event`、`v2_artifact`、`v2_definition`、`v2_event`；约束包含状态枚举、重复/重试关系、单 Attempt 单指标、终态时间、JSON 有效性与外键。`ensure_schema` 使用事务并同步指标定义，可重复执行。

`sqlite/legacy-migration.sql` 只新增 `v2_legacy_task_snapshot` 与 `v2_legacy_import`，从旧 `test_task`、四类旧结果表和 `task_log` 复制原始字段到 JSON，不修改旧表、不删除旧行、不添加外键。首次导入后再次运行不覆盖快照；旧表后续变更保留在原表，快照保持首次导入内容。旧任务、旧聚合均值、重复次数、视频首次失败被覆盖的事实全部按原字段保留。

旧记录不转换为 v2 Item/Attempt/Sample，不推断缺失指标、不补零、不生成完整率、不还原重试历史。`LegacyTask.read_only=true`，`semantics.aggregation=legacy_preaggregated`、`retry_visible=false`。旧 `config` 无法解析为 JSON 时在只读响应中放入 `{"raw":"..."}`。旧记录接口不提供更新、删除、重试或导出到 v2 统计。读取旧记录必须 `JOIN test_task` 并用当前用户 `user_id` 校验所有权；快照本身不承担授权。旧任务行被删除后，快照仍保留，但该接口不再返回记录。

## 统一导出投影

当前实现支持三种格式。`xlsx` 为默认格式，固定输出 11 张中文工作表，依次为“开始阅读”“任务结论”“目标结果”“指标说明”“指标明细”“各次执行”“证据与产物”“请求摘要”“时间线事件”“附件-任务原始字段”“附件-定义版本”；`csv` 使用单一文件的固定并集列和 `record_type`，所有行具有相同列数；`json` 返回与结果接口相同的完整 `ResultSet`，保留每次 Attempt、非观测状态与合法零值。三种格式的数值、状态、单位、来源、精度、定义版本、观测窗口和原因必须与结果接口逐字段一致。截图与受限产物不嵌入导出，仅保留可公开的引用与请求摘要。导出不按最新 Attempt 去重，任务汇总仍采用最新 Attempt。

任务与计划运行导出均支持 `format=xlsx-legacy`。单任务按原项目单表中文格式输出：网站 17 列、视频 15 列、下载 7 列、Ping 7 列；计划运行输出“任务概览”以及对应类型存在的“网站测试”“视频测试”“下载测试”“Ping测试”分表，每个 Item 使用最近一次 Attempt 生成一行。所有表首行冻结，DNS 成功率按是否取得 DNS 耗时样本输出 `100` 或 `0`；浏览器未提供 Resource Timing 时，由独立网络探测回填 DNS/TCP 耗时。该格式不包含历史 Attempt 的逐条记录，完整历史使用默认 `xlsx`、`csv` 或 `json`。

`export.schema.json` 与 `samples/export.jsonl` 描述可选的 NDJSON 投影草案，供后续流式导出使用；当前 `/api/v2` 导出接口不生成该格式。

字段对账规则：每条 Sample 的 `(task_id,item_id,attempt_id,repeat_index,target,sample_id,metric_id,definition_version,status,value,unit,source,precision_digits,observed_window,reason)` 必须与结果接口一致；Artifact 全部字段一致；任务汇总与结果接口一致；表头计数与行数一致；表头指标版本集合与 metric 行一致。任务、计划、Run 的标识在导出中保持原值。

## 引擎与前端接口

引擎调用者使用 `measurement::ids` 生成 ID，使用 `rules::resolve_task_request` 解析默认值、1000 目标上限、5000 计划 Item 上限与模式校验，使用 `repository::create_task` 建立 Item，使用 `repository::set_task_status` 推进任务生命周期，使用 `repository::set_item_platform` 写入注册表解析后的 Item 平台（视频初始 `unknown`），使用 `repository::save_attempt` 写入 Attempt。`save_attempt` 只接受 `status=running` 的任务。运行中的视频 Attempt 可省略 Playback，终态视频必须提供 Playback；运行中的 Attempt 只写生命周期，终态 Attempt 一次提交全部 Sample、Artifact、事件。`save_attempt` 在 `BEGIN IMMEDIATE` 事务中只读取任务元数据和目标 Item 的 Attempt 序号，不加载其他 Item 或样本，因此单任务多次写入保持线性；事务失败回滚 Attempt、样本与事件。`repository::read_task_detail`、`read_task_results`、`read_run_results` 返回契约对象并重算汇总；`repository::read_task_page` 返回按用户隔离的分页摘要。`repository::read_legacy_task` 接收当前用户 ID 并校验旧任务所有权。

前端直接使用 `types.ts`。Task/Attempt 的 `completed` 不得渲染为业务成功；业务成功读取指定指标的 `success_ratio` 或视频 `playback.rate`。Sample 是非判别联合：只有 `observed` 有数值，其他状态显示未采集、目标不支持、采集失败或访问受限。比率分子分母位于总览 `Aggregate`、`Coverage` 与 `PlaybackSummary`，不放在原子 Sample。`blocked` 在任务、Attempt、Sample、Playback 中是不同字段，不能互相替代。完整 URL、账号与原始日志默认隐藏；截图与请求摘要通过 Artifact 展示，请求摘要仅含 `request_id`、`status`、`bytes`、`duration_ms`、`resource_type`。

## 校验与样例

`samples/tasks.json` 包含网页快速、网页完整、视频快速、视频完整四个任务，覆盖 0 值、nullable、not_collected、unsupported、collection_failed、blocked、同目标 repeat、失败重试、取消、DRM 受限、成功与失败播放，以及 2 个 Attempt 的历史保留。`samples/overview.json` 包含时间窗、维度、聚合、同期比较与异常证据；`samples/export.jsonl` 包含 105 行统一导出；`samples/api.json` 包含请求与响应样例。

执行：

```sh
python3 contracts/tools/build_fixtures.py
python3 contracts/validate.py
cd backend && cargo test measurement::tests::
pnpm --dir frontend exec tsc --ignoreConfig --noEmit --strict --target ES2022 --module ESNext --moduleResolution bundler ../contracts/types.ts
```

`validate.py` 校验 8 个 schema、指标目录模式约束、全部 Sample 字段与状态/原因对应、汇总重算、总览聚合/比较/异常证据、导出逐字段对账与 API 样例。Rust 集成测试使用真实临时 SQLite 文件，不使用 Mock，验证旧表不被改写、快照只导入一次、重试/重复语义、终态 Attempt 不可变、样本全局唯一、事务失败完整回滚、并发终态不覆盖、取消原子终止、取消后拒绝写入、1000 与 5000 上限，以及分页摘要与完整结果对账。
