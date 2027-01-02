mod schema;

use axum::http::StatusCode;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};
use url::Url;

use crate::measurement::{
    catalog,
    model::{CreateTaskRequest, ResultSet},
    repository,
    rules::parse_timestamp,
};
use crate::plans::{self, model::PlanRunCreateRequest};
use crate::report::v2::{export_result_set, ExportFormat};
use crate::utils::response::AppState;
use crate::v2::{
    error::{ApiError, ErrorCode},
    lifecycle, now_utc, overview, queries,
};

const MAX_TARGETS: usize = 20;
const MAX_REPEATS: u32 = 5;
const MAX_PAGE_SIZE: u32 = 50;
const MAX_METRICS: usize = 12;
const MAX_REPORT_BYTES: usize = 512 * 1024;

fn allowed(name: &str, scope: &str) -> bool {
    match name {
        "run_plan" => scope == "plans",
        "create_task" | "cancel_task" => matches!(scope, "execute" | "plans"),
        "list_tasks" | "get_task" | "get_results" | "get_overview" | "compare_results"
        | "get_metrics" | "list_plans" | "get_run" | "export_report" => {
            matches!(scope, "read" | "execute" | "plans")
        }
        _ => false,
    }
}

pub fn list(scope: &str) -> Vec<Value> {
    schema::definitions()
        .into_iter()
        .filter(|tool| allowed(tool["name"].as_str().unwrap_or_default(), scope))
        .collect()
}

fn parse<T: DeserializeOwned>(value: Value) -> Result<T, ApiError> {
    serde_json::from_value(value).map_err(|e| ApiError::invalid_request(e.to_string()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    page: Option<u32>,
    page_size: Option<u32>,
}

impl Page {
    fn bounds(self) -> Result<(u32, u32), ApiError> {
        let (page, size) = queries::parse_page(self.page, self.page_size)?;
        if size > MAX_PAGE_SIZE || page.checked_mul(size).is_none() {
            return Err(ApiError::invalid_request("分页范围过大"));
        }
        Ok((page, size))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskId {
    task_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanId {
    plan_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunId {
    run_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Results {
    task_id: String,
    page: Option<u32>,
    page_size: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    task_id: Option<String>,
    run_id: Option<String>,
    format: Option<String>,
}

fn safe_target(target: &str) -> String {
    let Ok(mut url) = Url::parse(target) else {
        return target.to_owned();
    };
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_query(None);
    url.set_fragment(None);
    url.into()
}

fn redact(results: &mut ResultSet) {
    for item in results.tasks.iter_mut().flat_map(|task| &mut task.items) {
        item.target = safe_target(&item.target);
        for attempt in &mut item.attempts {
            attempt.artifacts.clear();
            attempt.events.clear();
            if let Some(error) = &mut attempt.error {
                error.message.clear();
            }
            for sample in &mut attempt.samples {
                if let Some(reason) = &mut sample.reason {
                    reason.message = None;
                }
            }
        }
    }
}

async fn report(state: &AppState, user: &str, args: Report) -> Result<Value, ApiError> {
    let format = match args.format.as_deref().unwrap_or("xlsx") {
        "xlsx" => ExportFormat::Xlsx,
        "csv" => ExportFormat::Csv,
        "json" => ExportFormat::Json,
        _ => return Err(ApiError::invalid_request("format 仅支持 xlsx、csv 或 json")),
    };
    let mut result = match (args.task_id, args.run_id) {
        (Some(id), None) => queries::task_results(&state.db, user, &id, &now_utc()).await?,
        (None, Some(id)) => {
            plans::repository::ensure_run_owned(&state.db, user, &id).await?;
            repository::read_run_results(&state.db, &id, &now_utc()).await?
        }
        _ => {
            return Err(ApiError::invalid_request(
                "task_id 和 run_id 必须且只能指定一个",
            ))
        }
    };
    let filename = format!("{}.{}", result.scope_id, format.extension());
    let bytes = tokio::task::spawn_blocking(move || {
        redact(&mut result);
        export_result_set(&result, format)
    })
    .await
    .map_err(|_| ApiError::internal("导出任务中断"))?
    .map_err(|_| ApiError::internal("生成报表失败"))?;
    if bytes.len() > MAX_REPORT_BYTES {
        return Err(ApiError::invalid_request(
            "报表超过 512 KiB，请通过网页导出或使用 get_results 分页查询",
        ));
    }
    Ok(
        json!({"filename":filename,"mime_type":format.content_type(),"size_bytes":bytes.len(),"base64":STANDARD.encode(bytes)}),
    )
}

async fn aggregate(
    state: &AppState,
    user: &str,
    mut args: Value,
    compare: bool,
) -> Result<Value, ApiError> {
    let fields = args
        .as_object_mut()
        .ok_or_else(|| ApiError::invalid_request("参数必须为对象"))?;
    if fields.contains_key("comparison") || fields.contains_key("anomaly_rule") {
        return Err(ApiError::invalid_request(
            "使用 compare_results 对比上一周期",
        ));
    }
    fields.entry("timezone").or_insert(json!("UTC"));
    fields.entry("granularity").or_insert(json!("total"));
    fields.entry("dimensions").or_insert(json!([]));
    fields.entry("filters").or_insert(json!({}));
    fields.insert(
        "comparison".into(),
        json!(if compare { "previous_period" } else { "none" }),
    );
    fields.insert("anomaly_rule".into(), Value::Null);
    let query: overview::OverviewQuery = parse(args)?;
    let duration = parse_timestamp(&query.to, "to")? - parse_timestamp(&query.from, "from")?;
    if duration > chrono::Duration::days(90) || query.metrics.len() > MAX_METRICS {
        return Err(ApiError::invalid_request("每次最多查询 90 天、12 个指标"));
    }
    let mut data = overview::overview(&state.db, user, query, &now_utc()).await?;
    let previous = data.comparison.iter_mut().flat_map(|c| &mut c.series);
    let dimensions = data
        .series
        .iter_mut()
        .chain(previous)
        .map(|row| &mut row.dimensions)
        .chain(data.anomalies.iter_mut().map(|row| &mut row.dimensions));
    for row in dimensions {
        if let Some(Value::String(target)) = row.get_mut("target") {
            *target = safe_target(target);
        }
    }
    if let Some(targets) = &mut data.query.filters.targets {
        for target in targets {
            *target = safe_target(target);
        }
    }
    Ok(json!(data))
}

pub async fn call(
    state: &AppState,
    user_id: &str,
    scope: &str,
    name: &str,
    args: Value,
) -> Result<Value, ApiError> {
    if !allowed(name, scope) {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "密钥无权调用该工具",
            StatusCode::FORBIDDEN,
            false,
        ));
    }
    let fields = args
        .as_object()
        .ok_or_else(|| ApiError::invalid_request("参数必须为对象"))?;
    for (key, value) in fields {
        if value.is_null()
            || (matches!(key.as_str(), "task_id" | "plan_id" | "run_id")
                && !value.as_str().is_some_and(|id| {
                    (1..=128).contains(&id.len())
                        && id
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                }))
        {
            return Err(ApiError::invalid_request(
                "参数不能为空，标识符仅允许字母、数字、下划线和连字符",
            ));
        }
    }
    let db = &state.db;
    let executor = state.task_executor.as_ref();
    let result = match name {
        "get_metrics" => {
            if !fields.is_empty() {
                return Err(ApiError::invalid_request("get_metrics 无参数"));
            }
            json!(catalog::catalog())
        }
        "list_tasks" => {
            let (page, size) = parse::<Page>(args)?.bounds()?;
            json!(queries::task_page(db, user_id, page, size).await?)
        }
        "get_task" => {
            let id = parse::<TaskId>(args)?.task_id;
            let detail = queries::task_detail(db, user_id, &id).await?;
            json!({"task":detail.task})
        }
        "get_results" => {
            let opts: Results = parse(args)?;
            let (page, size) = Page {
                page: opts.page,
                page_size: opts.page_size.or(Some(5)),
            }
            .bounds()?;
            let mut results = queries::task_results(db, user_id, &opts.task_id, &now_utc()).await?;
            let task = results
                .tasks
                .first_mut()
                .ok_or_else(|| ApiError::not_found("未找到任务结果"))?;
            let total = task.items.len();
            task.items = std::mem::take(&mut task.items)
                .into_iter()
                .skip(((page - 1) * size) as usize)
                .take(size as usize)
                .collect();
            for item in &mut task.items {
                item.attempts
                    .retain(|a| Some(&a.attempt_id) == item.latest_attempt_id.as_ref());
            }
            redact(&mut results);
            let mut data = json!(results);
            data["page"] = json!(page);
            data["page_size"] = json!(size);
            data["total"] = json!(total);
            data
        }
        "create_task" => {
            let request: CreateTaskRequest = parse(args)?;
            let targets = request.targets.as_deref().unwrap_or_default();
            if targets.len() > MAX_TARGETS
                || request.repeat_count.is_some_and(|v| v > MAX_REPEATS)
                || request.max_attempts.is_some_and(|v| v > MAX_REPEATS)
            {
                return Err(ApiError::invalid_request(
                    "每次最多 20 个目标，重复次数和执行次数上限均为 5",
                ));
            }
            if targets
                .iter()
                .filter_map(|t| Url::parse(t).ok())
                .any(|url| !url.username().is_empty() || url.password().is_some())
            {
                return Err(ApiError::invalid_request("目标地址不能包含用户凭据"));
            }
            let detail =
                lifecycle::create_task(db, executor, user_id, &request, &now_utc()).await?;
            json!({"task":detail.task})
        }
        "cancel_task" => {
            let id = parse::<TaskId>(args)?.task_id;
            let detail = lifecycle::cancel_task(db, executor, user_id, &id, &now_utc()).await?;
            json!({"task":detail.task})
        }
        "list_plans" => {
            let (page, size) = parse::<Page>(args)?.bounds()?;
            let plans = plans::repository::plan_page(db, user_id, page, size).await?;
            let items: Vec<_> = plans
                .items
                .into_iter()
                .map(|detail| json!({"plan":detail.plan,"item_count":detail.items.len()}))
                .collect();
            json!({"items":items,"total":plans.total,"page":page,"page_size":size})
        }
        "run_plan" => {
            let id = parse::<PlanId>(args)?.plan_id;
            let request = PlanRunCreateRequest {
                trigger: "manual".into(),
            };
            json!(
                plans::lifecycle::start_manual_run(
                    db,
                    executor,
                    user_id,
                    &id,
                    &request,
                    &now_utc()
                )
                .await?
            )
        }
        "get_run" => {
            let id = parse::<RunId>(args)?.run_id;
            json!(plans::repository::run_detail(db, user_id, &id).await?)
        }
        "get_overview" | "compare_results" => {
            aggregate(state, user_id, args, name == "compare_results").await?
        }
        "export_report" => return report(state, user_id, parse(args)?).await,
        _ => return Err(ApiError::not_found("未知工具")),
    };
    if result.to_string().len() > 512 * 1024 {
        return Err(ApiError::invalid_request(
            "返回数据过多，请减小 page_size 或缩短统计时段",
        ));
    }
    Ok(result)
}
