use serde_json::{json, Value};

use super::{allowed, MAX_METRICS, MAX_PAGE_SIZE, MAX_REPEATS, MAX_TARGETS};

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "name":name, "description":description,
        "inputSchema":{"type":"object", "properties":properties, "required":required,"additionalProperties":false},
        "annotations":{"readOnlyHint": allowed(name,"read"),"destructiveHint":name=="cancel_task", "openWorldHint":matches!(name,"run_plan"|"create_task")}
    })
}

pub(super) fn definitions() -> Vec<Value> {
    let id = json!({"type":"string","pattern":"^[A-Za-z0-9_-]{1,128}$"});
    let task = json!({"task_id":id});
    let page = json!({"type":"integer","minimum":1,"default":1});
    let page_size = json!({"type":"integer","minimum":1,"maximum":MAX_PAGE_SIZE,"default":20});
    let pages = json!({"page":page,"page_size":page_size});
    let task_type = json!({"type":"string","enum":["website","video","download","ping"]});
    let mode = json!({"type":"string","enum":["quick","full"]});
    let strings = json!({"type":"array","items":{"type":"string"},"minItems":1,"uniqueItems":true});
    let count = json!({"type":"integer","minimum":1,"maximum":MAX_REPEATS,"default":1});
    let create = json!({
        "task_type":task_type,"mode":mode,
        "targets":{"type":"array","minItems":1,"maxItems":MAX_TARGETS,"uniqueItems":true,"items":{"type":"string","maxLength":2048},"description":"经授权的 HTTP(S) 地址；ping 使用主机名或 IP。不得包含凭据。"},
        "repeat_count":count,"max_attempts":count,"metric_ids":strings
    });
    let timestamp =
        json!({"type":"string","format":"date-time","description":"使用 UTC，以 Z 结尾"});
    let selection = json!({
        "type":"object", "additionalProperties":false,"required":["metric_id","aggregation"],
        "properties":{"metric_id":{"type":"string"}, "aggregation":{"type":"string","enum":["mean","sum","min","max","success_ratio"]}}
    });
    let overview = json!({
        "from":timestamp,"to":timestamp,"timezone":{"type":"string","default":"UTC","description":"IANA 时区"},
        "granularity":{"type":"string","enum":["total","hour","day","week","month"],"default":"total"},
        "dimensions":{"type":"array","uniqueItems":true,"items":{"type":"string","enum":["target","task_type","mode","plan_id","platform"]}},
        "metrics":{"type":"array","minItems":1,"maxItems":MAX_METRICS,"items":selection},
        "filters":{"type":"object","additionalProperties":false,"properties":{
            "task_types":{"type":"array","items":task_type,"minItems":1,"uniqueItems":true},
            "modes":{"type":"array","items":mode,"minItems":1,"uniqueItems":true},
            "plan_ids":strings,"targets":strings,"platforms":strings
        }}
    });
    let range = &["from", "to", "metrics"];
    vec![
        tool("get_metrics", "查询测试模式支持的指标 ID、单位及聚合方式。",json!({}),&[]),
        tool("list_tasks", "分页查询当前账号的任务、状态和执行统计。",pages.clone(),&[]),
        tool("get_task", "按任务 ID 查询执行状态、进度与完整率。",task.clone(),&["task_id"]),
        tool("get_results", "按目标和重复序号分页查询最新一次尝试的指标与失败原因，汇总值覆盖整个任务。地址省略凭据、查询串和片段。",json!({"task_id":id,"page":page,"page_size":{"type":"integer","minimum":1,"maximum":MAX_PAGE_SIZE,"default":5}}),&["task_id"]),
        tool("get_overview", "按时间段统计质量指标，最长 90 天。可先用 get_metrics 查询指标。",overview.clone(),range),
        tool("compare_results", "对比指定时间段与前一等长时间段的指标，当前时间段最长 90 天。",overview,range),
        tool("list_plans", "分页查询计划、调度时间和测试项数。",pages,&[]),
        tool("get_run", "查询计划运行状态及对应任务 ID，再用 get_results 查询各任务结果。",json!({"run_id":id}),&["run_id"]),
        tool("export_report", "指定 task_id 或 run_id 之一，导出脱敏报表（Base64，原文件最多 512 KiB），省略地址参数、采集事件和附件。",json!({"task_id":id,"run_id":id,"format":{"type":"string","enum":["xlsx","csv","json"],"default":"xlsx"}}),&[]),
        tool("create_task", "创建并执行网络质量测试，仅测试已获授权的目标。用返回的 task.task_id 查询进度。",create,&["task_type","mode","targets"]),
        tool("cancel_task", "取消当前账号下排队或执行中的任务。",task,&["task_id"]),
        tool("run_plan", "立即运行当前账号的已有计划，使用返回的 run.plan_run_id 查询进度。",json!({"plan_id":id}),&["plan_id"]),
    ]
}
