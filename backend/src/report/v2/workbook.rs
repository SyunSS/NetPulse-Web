use std::collections::{BTreeSet, HashMap};

use super::labels::{
    aggregation_label, artifact_kind_label, attempt_kind_label, attempt_status_label,
    attempt_status_tone, code, conclusion_tone, error_code_label, event_kind_label,
    invalid_reason_label, metric_meaning, mode_key_label, mode_label, playback_state_label,
    playback_tone, reason_label, sample_status_label, sample_status_tone, source_kind_label,
    task_status_label, task_status_tone, task_type_label, unit_label, validity_label,
    visibility_label, window_event_label, with_code, Tone,
};
use crate::measurement::catalog::{catalog, definition, mode_policy};
use crate::measurement::model::{
    Aggregation, Artifact, ArtifactVisibility, Attempt, Item, MetricDefinition, Mode, ModeKey,
    ModePolicy, PlaybackState, ReasonCode, ResultSet, Sample, SampleStatus, Task, TaskResults,
    TaskType, Unit,
};

pub(crate) const SHEET_NAMES: [&str; 12] = [
    "开始阅读",
    "任务结论",
    "目标结果",
    "平均值汇总",
    "指标说明",
    "指标明细",
    "各次执行",
    "证据与产物",
    "请求摘要",
    "时间线事件",
    "附件-任务原始字段",
    "附件-定义版本",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum NumberFormat {
    Count,
    Decimal(u8),
    PlainDecimal(u8),
    Percent,
    StatusCode,
}

impl NumberFormat {
    pub(crate) fn code(self) -> String {
        match self {
            Self::Count => "#,##0".to_string(),
            Self::Decimal(digits) => decimal_pattern("#,##0", digits),
            Self::PlainDecimal(digits) => decimal_pattern("0", digits),
            Self::Percent => "0.00%".to_string(),
            Self::StatusCode => "0".to_string(),
        }
    }
}

fn decimal_pattern(base: &str, digits: u8) -> String {
    if digits == 0 {
        base.to_string()
    } else {
        format!("{base}.{}", "0".repeat(usize::from(digits)))
    }
}

#[derive(Debug, Clone)]
pub(crate) enum Value {
    Empty,
    Text(String),
    Tinted(String, Tone),
    Number(f64, NumberFormat),
    Integer(u64),
    Rate(f64),
    DateTime(String),
}

impl Value {
    pub(crate) fn text(&self) -> Option<&str> {
        match self {
            Self::Text(value) | Self::Tinted(value, _) => Some(value),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ColumnSpec {
    pub(crate) header: &'static str,
    pub(crate) width: f64,
    pub(crate) wrap: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct SheetData {
    pub(crate) name: &'static str,
    pub(crate) columns: Vec<ColumnSpec>,
    pub(crate) rows: Vec<Vec<Value>>,
}

pub(crate) fn build_sheets(result: &ResultSet) -> Vec<SheetData> {
    vec![
        cover_sheet(result),
        task_conclusion_sheet(result),
        target_result_sheet(result),
        average_sheet(result),
        metric_guide_sheet(result),
        metric_detail_sheet(result),
        attempt_sheet(result),
        evidence_sheet(result),
        request_sheet(result),
        event_sheet(result),
        task_raw_sheet(result),
        definition_sheet(result),
    ]
}

fn col(header: &'static str, width: f64, wrap: bool) -> ColumnSpec {
    ColumnSpec {
        header,
        width,
        wrap,
    }
}

fn text(value: impl Into<String>) -> Value {
    Value::Text(value.into())
}

fn tinted(value: impl Into<String>, tone: Tone) -> Value {
    Value::Tinted(value.into(), tone)
}

fn count(value: impl Into<u64>) -> Value {
    Value::Integer(value.into())
}

fn optional_count(value: Option<u64>) -> Value {
    value.map_or(Value::Empty, Value::Integer)
}

fn rate(value: Option<f64>) -> Value {
    value.map_or(Value::Empty, Value::Rate)
}

fn date(value: &str) -> Value {
    Value::DateTime(value.to_string())
}

fn optional_date(value: Option<&str>) -> Value {
    value.map_or(Value::Empty, date)
}

fn optional_text(value: Option<&str>) -> Value {
    value.map_or(Value::Empty, text)
}

fn dash_text(value: Option<&str>) -> Value {
    text(value.unwrap_or("—"))
}

fn number(value: f64, format: NumberFormat) -> Value {
    Value::Number(value, format)
}

fn sample_number_format(unit: Unit, precision: u8) -> NumberFormat {
    match unit {
        Unit::Ms => NumberFormat::Decimal(precision),
        Unit::Byte | Unit::Count | Unit::Px | Unit::BytePerSecond => NumberFormat::Count,
        Unit::StatusCode => NumberFormat::StatusCode,
        Unit::Ratio | Unit::Score | Unit::FramePerSecond => NumberFormat::PlainDecimal(precision),
    }
}

fn scope_label(scope: &str) -> &'static str {
    match scope {
        "task" => "任务",
        "run" => "计划运行",
        _ => "范围",
    }
}

fn format_decimal(value: f64, decimals: usize, thousands: bool) -> String {
    let formatted = format!("{value:.decimals$}");
    if !thousands {
        return formatted;
    }
    let (sign, rest) = match formatted.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", formatted.as_str()),
    };
    let (integer, fraction) = match rest.split_once('.') {
        Some((integer, fraction)) => (integer, Some(fraction)),
        None => (rest, None),
    };
    let mut grouped = String::new();
    for (index, character) in integer.chars().enumerate() {
        let remaining = integer.chars().count() - index;
        if index > 0 && remaining % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(character);
    }
    match fraction {
        Some(fraction) => format!("{sign}{grouped}.{fraction}"),
        None => format!("{sign}{grouped}"),
    }
}

fn format_bound(value: f64) -> String {
    if (value - value.round()).abs() < 1e-9 {
        format!("{}", value.round() as i64)
    } else {
        format_decimal(value, 2, false)
    }
}

fn format_value(value: f64, unit: Unit, precision: u8) -> String {
    let (decimals, thousands) = match unit {
        Unit::Ms => (usize::from(precision), true),
        Unit::Byte | Unit::Count | Unit::Px | Unit::BytePerSecond | Unit::StatusCode => (0, true),
        Unit::Ratio | Unit::Score | Unit::FramePerSecond => (usize::from(precision), false),
    };
    format_decimal(value, decimals, thousands)
}

fn rate_text(value: Option<f64>) -> String {
    match value {
        Some(value) => format!("{:.2}%", value * 100.0),
        None => "—".to_string(),
    }
}

fn latest_attempt(item: &Item) -> Option<&Attempt> {
    item.latest_attempt_id
        .as_ref()
        .and_then(|id| {
            item.attempts
                .iter()
                .find(|attempt| &attempt.attempt_id == id)
        })
        .or_else(|| item.attempts.last())
}

fn latest_samples<'a>(task_result: &'a TaskResults) -> Vec<&'a Sample> {
    task_result
        .items
        .iter()
        .filter_map(latest_attempt)
        .flat_map(|attempt| attempt.samples.iter())
        .collect()
}

fn latest_metric_samples<'a>(items: &'a [Item]) -> HashMap<String, Vec<&'a Sample>> {
    latest_metric_samples_for(items.iter())
}

fn latest_metric_samples_for<'a>(
    items: impl IntoIterator<Item = &'a Item>,
) -> HashMap<String, Vec<&'a Sample>> {
    let mut map: HashMap<String, Vec<&'a Sample>> = HashMap::new();
    for item in items {
        if let Some(attempt) = latest_attempt(item) {
            for sample in &attempt.samples {
                map.entry(sample.metric_id.clone())
                    .or_default()
                    .push(sample);
            }
        }
    }
    map
}

fn target_groups(items: &[Item]) -> Vec<Vec<&Item>> {
    let mut groups: Vec<Vec<&Item>> = Vec::new();
    for item in items {
        let group = groups.iter_mut().find(|group| {
            group
                .first()
                .is_some_and(|first| first.target == item.target && first.platform == item.platform)
        });
        match group {
            Some(group) => group.push(item),
            None => groups.push(vec![item]),
        }
    }
    groups
}

fn mean_of_samples(samples: &[&Sample]) -> Option<(f64, u32)> {
    let values: Vec<f64> = samples
        .iter()
        .filter(|sample| sample.status == SampleStatus::Observed)
        .filter_map(|sample| sample.value)
        .collect();
    if values.is_empty() {
        return None;
    }
    Some((
        values.iter().sum::<f64>() / values.len() as f64,
        values.len() as u32,
    ))
}

fn mean_metric_value(samples: &HashMap<String, Vec<&Sample>>, metric_id: &str) -> Option<f64> {
    mean_of_samples(samples.get(metric_id)?).map(|(value, _)| value)
}

fn mean_metric_display(definition: &MetricDefinition, samples: &[&Sample]) -> Option<String> {
    let (mean, count) = mean_of_samples(samples)?;
    let sample = samples
        .iter()
        .find(|sample| sample.status == SampleStatus::Observed && sample.value.is_some())?;
    Some(format!(
        "{} {} {}{}",
        definition.label,
        format_value(mean, sample.unit, sample.precision_digits),
        unit_label(sample.unit),
        format!("（{count} 次）")
    ))
}

#[derive(Debug, Default, Clone, Copy)]
struct SampleCounts {
    total: u64,
    observed: u64,
    nullable: u64,
    not_collected: u64,
    unsupported: u64,
    collection_failed: u64,
    blocked: u64,
}

impl SampleCounts {
    fn add(&mut self, sample: &Sample) {
        self.total += 1;
        match sample.status {
            SampleStatus::Observed => self.observed += 1,
            SampleStatus::Nullable => self.nullable += 1,
            SampleStatus::NotCollected => self.not_collected += 1,
            SampleStatus::Unsupported => self.unsupported += 1,
            SampleStatus::CollectionFailed => self.collection_failed += 1,
            SampleStatus::Blocked => self.blocked += 1,
        }
    }

    fn missing(&self) -> u64 {
        self.total - self.observed
    }
}

fn counts_of<'a>(samples: impl IntoIterator<Item = &'a Sample>) -> SampleCounts {
    let mut counts = SampleCounts::default();
    for sample in samples {
        counts.add(sample);
    }
    counts
}

fn issue_priority(status: SampleStatus) -> u8 {
    match status {
        SampleStatus::Blocked => 0,
        SampleStatus::CollectionFailed => 1,
        SampleStatus::NotCollected => 2,
        SampleStatus::Unsupported => 3,
        SampleStatus::Nullable => 4,
        SampleStatus::Observed => 5,
    }
}

fn issue_label(sample: &Sample) -> Option<String> {
    let reason = sample.reason.as_ref().map(|reason| reason.code);
    let label = match sample.status {
        SampleStatus::Observed => return None,
        SampleStatus::Blocked => match reason {
            Some(ReasonCode::AuthRequired) => "需要登录",
            Some(ReasonCode::AntiBotBlocked) => "反爬验证",
            Some(ReasonCode::PolicyBlocked) => "策略限制",
            Some(ReasonCode::RegionBlocked) => "地区限制",
            Some(ReasonCode::AutoplayBlocked) => "自动播放受限",
            Some(ReasonCode::PermissionDenied) => "权限受限",
            _ => "访问受限",
        },
        SampleStatus::CollectionFailed => match reason {
            Some(ReasonCode::Timeout) => "采集超时",
            Some(ReasonCode::NetworkFailure) => "网络故障",
            Some(ReasonCode::ProcessExit) => "采集进程退出",
            Some(ReasonCode::ProtocolError) => "协议错误",
            Some(ReasonCode::DecodeError) => "解码错误",
            Some(ReasonCode::StorageError) => "存储失败",
            Some(ReasonCode::EngineNotAvailable) => "引擎不可用",
            Some(ReasonCode::PolicyBlocked) => "策略限制",
            Some(ReasonCode::PermissionDenied) => "权限受限",
            Some(ReasonCode::Canceled) | Some(ReasonCode::CanceledPartial) => "采集已取消",
            _ => "采集失败",
        },
        SampleStatus::NotCollected => match reason {
            Some(ReasonCode::NotReached) => "未到达采集",
            Some(ReasonCode::CollectorNotScheduled) => "采集器未调度",
            Some(ReasonCode::Canceled) | Some(ReasonCode::CanceledPartial) => "采集已取消",
            Some(ReasonCode::WindowClosed) => "采集窗口结束",
            Some(ReasonCode::PolicyBlocked) => "策略限制",
            _ => "未采集",
        },
        SampleStatus::Unsupported => match reason {
            Some(ReasonCode::CodecUnsupported) => "编码不支持",
            Some(ReasonCode::DrmProtected) => "DRM 保护",
            Some(ReasonCode::NotExposed) => "接口未暴露",
            Some(ReasonCode::NotApplicable) => "不适用",
            _ => "不支持",
        },
        SampleStatus::Nullable => match reason {
            Some(ReasonCode::NoCandidates) => "无候选",
            Some(ReasonCode::NoPaint) => "无绘制",
            Some(ReasonCode::NoObservation) => "无观测数据",
            Some(ReasonCode::NotApplicable) => "不适用",
            Some(ReasonCode::ConnectReused) => "连接复用",
            Some(ReasonCode::BytesFromCache) => "来自缓存",
            Some(ReasonCode::BytesUnattributedMse) => "MSE 无法归因",
            Some(ReasonCode::BytesUnattributedBlob) => "Blob 无法归因",
            Some(ReasonCode::ResourceTimingUnavailable) => "资源计时不可用",
            Some(ReasonCode::WindowClosed) => "采集窗口结束",
            Some(ReasonCode::Timeout) => "采集超时",
            _ => "无数据",
        },
    };
    Some(label.to_string())
}

fn issue_summary<'a>(samples: impl IntoIterator<Item = &'a Sample>) -> Option<String> {
    let mut groups: Vec<(u8, String, u64)> = Vec::new();
    for sample in samples {
        let Some(label) = issue_label(sample) else {
            continue;
        };
        let priority = issue_priority(sample.status);
        if let Some(group) = groups
            .iter_mut()
            .find(|(existing, existing_label, _)| *existing == priority && *existing_label == label)
        {
            group.2 += 1;
        } else {
            groups.push((priority, label, 1));
        }
    }
    if groups.is_empty() {
        return None;
    }
    groups.sort_by_key(|group| group.0);
    Some(
        groups
            .iter()
            .map(|(_, label, count)| format!("{label}，{count} 项未采集"))
            .collect::<Vec<_>>()
            .join("；"),
    )
}

fn reason_text(
    issue: Option<&str>,
    error: Option<&crate::measurement::model::AttemptError>,
) -> String {
    match (issue, error) {
        (Some(issue), Some(error)) => format!("{issue}（{}）", error.message),
        (Some(issue), None) => issue.to_string(),
        (None, Some(error)) => error.message.clone(),
        (None, None) => "—".to_string(),
    }
}

fn observed_sample<'a>(attempt: &'a Attempt, metric_id: &str) -> Option<&'a Sample> {
    attempt.samples.iter().find(|sample| {
        sample.metric_id == metric_id
            && sample.status == SampleStatus::Observed
            && sample.value.is_some()
    })
}

fn sample_value(attempt: &Attempt, metric_id: &str) -> Option<f64> {
    observed_sample(attempt, metric_id).and_then(|sample| sample.value)
}

fn metric_display(attempt: &Attempt, metric_id: &str) -> Option<String> {
    let sample = observed_sample(attempt, metric_id)?;
    let value = sample.value?;
    let label = definition(metric_id)
        .map(|definition| definition.label.as_str())
        .unwrap_or(metric_id);
    Some(format!(
        "{label} {} {}",
        format_value(value, sample.unit, sample.precision_digits),
        unit_label(sample.unit)
    ))
}

fn resolution_text(attempt: &Attempt) -> Option<String> {
    let width = sample_value(attempt, "video.width_px")?;
    let height = sample_value(attempt, "video.height_px")?;
    Some(format!(
        "分辨率 {}×{} 像素",
        format_value(width, Unit::Px, 0),
        format_value(height, Unit::Px, 0)
    ))
}

fn key_metrics_text(task_type: TaskType, attempt: &Attempt) -> String {
    let mut parts: Vec<String> = Vec::new();
    match task_type {
        TaskType::Website => {
            for metric_id in [
                "website.fcp_ms",
                "website.lcp_ms",
                "website.ttfb_ms",
                "website.dom_content_loaded_ms",
                "website.cls",
                "website.long_task_count",
                "website.long_task_total_ms",
                "website.resource_count",
                "website.failed_resource_count",
            ] {
                if let Some(display) = metric_display(attempt, metric_id) {
                    parts.push(display);
                }
            }
        }
        TaskType::Video => {
            if let Some(display) = metric_display(attempt, "video.observed_fps") {
                parts.push(display);
            }
            if let Some(resolution) = resolution_text(attempt) {
                parts.push(resolution);
            }
            for metric_id in [
                "video.declared_bitrate_bytes_per_second",
                "video.rebuffer_ratio",
                "video.rebuffer_count",
                "video.rebuffer_ms",
                "video.media_payload_bytes",
                "video.manifest_bytes",
                "video.duration_ms",
                "video.dropped_frames",
                "video.decoded_frames",
                "video.segment_count",
            ] {
                if let Some(display) = metric_display(attempt, metric_id) {
                    parts.push(display);
                }
            }
        }
        TaskType::Download => {
            for metric_id in [
                "download.ttfb_ms",
                "download.dns_ms",
                "download.tcp_ms",
                "download.tls_ms",
                "download.transfer_bytes",
                "download.peak_rate_bytes_per_second",
            ] {
                if let Some(display) = metric_display(attempt, metric_id) {
                    parts.push(display);
                }
            }
        }
        TaskType::Ping => {
            for metric_id in [
                "ping.packet_loss_ratio",
                "ping.rtt_min_ms",
                "ping.rtt_max_ms",
                "ping.rtt_jitter_ms",
            ] {
                if let Some(display) = metric_display(attempt, metric_id) {
                    parts.push(display);
                }
            }
        }
    }
    if parts.is_empty() {
        "—".to_string()
    } else {
        parts.join("；")
    }
}

fn key_duration_metric(task_type: TaskType) -> (&'static str, &'static str) {
    match task_type {
        TaskType::Website => ("website.load_ms", "加载耗时"),
        TaskType::Video => ("video.active_play_ms", "有效播放"),
        TaskType::Download => ("download.duration_ms", "下载耗时"),
        TaskType::Ping => ("ping.rtt_mean_ms", "平均往返"),
    }
}

fn key_rate_value(task_type: TaskType, attempt: &Attempt) -> Option<f64> {
    key_rate_metric_id(task_type).and_then(|metric_id| sample_value(attempt, metric_id))
}

fn key_rate_metric_id(task_type: TaskType) -> Option<&'static str> {
    match task_type {
        TaskType::Video => Some("video.download_rate_bytes_per_second"),
        TaskType::Download => Some("download.rate_bytes_per_second"),
        TaskType::Website | TaskType::Ping => None,
    }
}

fn status_code_value(task_type: TaskType, attempt: &Attempt) -> Option<f64> {
    match task_type {
        TaskType::Website => sample_value(attempt, "website.response_status"),
        TaskType::Video => sample_value(attempt, "video.http_status"),
        TaskType::Download => sample_value(attempt, "download.response_status"),
        TaskType::Ping => None,
    }
}

fn retest_text(item: &Item) -> String {
    if item.attempts.is_empty() {
        return "无执行".to_string();
    }
    let retries = item
        .attempts
        .iter()
        .filter(|attempt| attempt.retry_of_attempt_id.is_some() || attempt.kind == "retry")
        .count();
    let latest = latest_attempt(item);
    let latest_text = match latest {
        Some(attempt) if attempt.kind == "retry" || attempt.retry_of_attempt_id.is_some() => {
            match attempt.retry_of_attempt_id.as_deref() {
                Some(previous) => format!("最新一次为重试（重试自 {previous}）"),
                None => "最新一次为重试".to_string(),
            }
        }
        Some(_) => "最新一次为首次执行".to_string(),
        None => "无执行".to_string(),
    };
    if retries == 0 {
        format!("共 {} 次执行，无重试；{latest_text}", item.attempts.len())
    } else {
        format!(
            "共 {} 次执行，{} 次重试；{latest_text}",
            item.attempts.len(),
            retries
        )
    }
}

fn target_conclusion(attempt: Option<&Attempt>, counts: SampleCounts) -> (String, Tone) {
    let Some(attempt) = attempt else {
        return ("未执行".to_string(), Tone::Neutral);
    };
    match attempt.status {
        crate::measurement::model::AttemptStatus::Running => {
            return ("执行中".to_string(), Tone::Info)
        }
        crate::measurement::model::AttemptStatus::Cancelled => {
            return ("已取消".to_string(), Tone::Warn)
        }
        _ => {}
    }
    if let Some(playback) = &attempt.playback {
        match playback.state {
            PlaybackState::Blocked => return ("访问受限".to_string(), Tone::Blocked),
            PlaybackState::Failed => return ("播放失败".to_string(), Tone::Fail),
            PlaybackState::NotStarted => return ("未开始播放".to_string(), Tone::Warn),
            PlaybackState::Played => {
                if counts.total > 0 && counts.missing() == 0 {
                    return ("播放成功，指标完整".to_string(), Tone::Ok);
                }
                if counts.observed > 0 {
                    return ("播放成功，部分指标未测得".to_string(), Tone::Warn);
                }
                return ("播放成功".to_string(), Tone::Ok);
            }
        }
    }
    if counts.total > 0 && counts.missing() == 0 {
        return ("成功".to_string(), Tone::Ok);
    }
    if counts.observed > 0 {
        return ("部分成功".to_string(), Tone::Warn);
    }
    if counts.total == 0 {
        return match attempt.status {
            crate::measurement::model::AttemptStatus::Failed => {
                ("执行失败".to_string(), Tone::Fail)
            }
            _ => ("无样本".to_string(), Tone::Neutral),
        };
    }
    if counts.blocked > 0 {
        ("访问受限".to_string(), Tone::Blocked)
    } else if counts.collection_failed > 0 {
        ("采集失败".to_string(), Tone::Fail)
    } else if counts.unsupported > 0 {
        ("不支持".to_string(), Tone::Warn)
    } else if counts.not_collected > 0 {
        ("未采集".to_string(), Tone::Warn)
    } else if counts.nullable > 0 {
        ("无数据".to_string(), Tone::Warn)
    } else {
        ("执行失败".to_string(), Tone::Fail)
    }
}

fn attempt_conclusion(attempt: &Attempt, counts: SampleCounts) -> (String, Tone) {
    match attempt.status {
        crate::measurement::model::AttemptStatus::Running => {
            return ("执行中".to_string(), Tone::Info)
        }
        crate::measurement::model::AttemptStatus::Cancelled => {
            return ("已取消".to_string(), Tone::Warn)
        }
        crate::measurement::model::AttemptStatus::Failed => {
            let label = attempt
                .error
                .as_ref()
                .map(|error| error_code_label(&error.code).to_string());
            let text = match label {
                Some(label) => format!("执行失败（{label}）"),
                None => "执行失败".to_string(),
            };
            return (text, Tone::Fail);
        }
        crate::measurement::model::AttemptStatus::Completed => {}
    }
    if let Some(playback) = &attempt.playback {
        return match playback.state {
            PlaybackState::Played => {
                if counts.total == 0 {
                    ("播放成功，无样本".to_string(), Tone::Ok)
                } else if counts.missing() == 0 {
                    ("播放成功，全部指标已测得".to_string(), Tone::Ok)
                } else if counts.observed > 0 {
                    ("播放成功，部分指标未测得".to_string(), Tone::Warn)
                } else {
                    ("播放成功，未测得指标".to_string(), Tone::Warn)
                }
            }
            PlaybackState::Failed => ("播放失败".to_string(), Tone::Fail),
            PlaybackState::Blocked => ("播放受限".to_string(), Tone::Blocked),
            PlaybackState::NotStarted => ("未开始播放".to_string(), Tone::Warn),
        };
    }
    if counts.total == 0 {
        ("无样本".to_string(), Tone::Neutral)
    } else if counts.missing() == 0 {
        ("全部指标已测得".to_string(), Tone::Ok)
    } else if counts.observed > 0 {
        ("部分指标未测得".to_string(), Tone::Warn)
    } else {
        ("未测得指标".to_string(), Tone::Warn)
    }
}

fn task_conclusion(task: &Task, issue: Option<&str>) -> String {
    match task.status {
        crate::measurement::model::TaskStatus::Queued => {
            format!("未开始：计划 {} 项尚未执行", task.execution.planned)
        }
        crate::measurement::model::TaskStatus::Running => format!(
            "执行中：已结束 {} 项，失败 {} 项",
            task.execution.completed, task.execution.failed
        ),
        crate::measurement::model::TaskStatus::Cancelled => format!(
            "已取消：完整 {}/{} 项",
            task.completeness.numerator, task.completeness.denominator
        ),
        crate::measurement::model::TaskStatus::Failed => format!(
            "执行失败：完整 {}/{} 项",
            task.completeness.numerator, task.completeness.denominator
        ),
        crate::measurement::model::TaskStatus::Completed => {
            let numerator = task.completeness.numerator;
            let denominator = task.completeness.denominator;
            if denominator == 0 {
                return "无计划项".to_string();
            }
            if numerator == denominator {
                if let Some(playback) = &task.playback {
                    if playback.blocked > 0 {
                        return format!(
                            "结果完整：{numerator}/{denominator} 项；播放受限 {} 项",
                            playback.blocked
                        );
                    }
                    if playback.failed > 0 {
                        return format!(
                            "结果完整：{numerator}/{denominator} 项；播放失败 {} 项",
                            playback.failed
                        );
                    }
                }
                return format!("结果完整：{numerator}/{denominator} 项");
            }
            if numerator == 0 {
                return match issue {
                    Some(issue) => format!("未取得结果：{issue}"),
                    None => "未取得结果：缺失原因见指标明细".to_string(),
                };
            }
            match issue {
                Some(issue) => {
                    format!("结果不完整：{numerator}/{denominator} 项完整；{issue}")
                }
                None => format!("结果不完整：{numerator}/{denominator} 项完整"),
            }
        }
    }
}

fn window_description(policy: &ModePolicy) -> String {
    let window = &policy.window;
    let mut parts = vec![format!(
        "窗口 {} → {}",
        window_event_label(&window.start_event),
        window_event_label(&window.stop_event)
    )];
    parts.push(format!(
        "停止延迟 {}",
        match window.stop_delay_ms {
            Some(value) => format!("{} 毫秒", format_decimal(value as f64, 0, true)),
            None => "无".to_string(),
        }
    ));
    if let Some(value) = window.effective_play_ms {
        parts.push(format!(
            "有效播放上限 {} 毫秒",
            format_decimal(value as f64, 0, true)
        ));
    }
    parts.push(format!(
        "最长 {}",
        match window.max_wall_ms {
            Some(value) => format!("{} 毫秒", format_decimal(value as f64, 0, true)),
            None => "不限".to_string(),
        }
    ));
    parts.push(format!(
        "最大字节 {}",
        match window.max_bytes {
            Some(value) => format!("{} 字节", format_decimal(value as f64, 0, true)),
            None => "不限".to_string(),
        }
    ));
    parts.push(format!(
        "最大样本 {}",
        match window.max_samples {
            Some(value) => format!("{value} 个"),
            None => "不限".to_string(),
        }
    ));
    parts.push(format!("窗口内指标 {} 项", policy.metric_ids.len()));
    parts.push(format!("延后指标 {} 项", policy.deferred_metric_ids.len()));
    parts.join("；")
}

fn overall_conclusion(result: &ResultSet) -> String {
    let mut parts = Vec::new();
    let multiple = result.tasks.len() > 1;
    for task_result in &result.tasks {
        let samples = latest_samples(task_result);
        let issue = issue_summary(samples.iter().copied());
        let conclusion = task_conclusion(&task_result.task, issue.as_deref());
        if multiple {
            parts.push(format!(
                "{}：{}",
                task_type_label(task_result.task.task_type),
                conclusion
            ));
        } else {
            parts.push(conclusion);
        }
    }
    if parts.is_empty() {
        "本工作簿没有任务结果。".to_string()
    } else {
        parts.join("；")
    }
}

fn problem_summary(result: &ResultSet) -> String {
    let mut groups: Vec<(String, String, u64)> = Vec::new();
    for task_result in &result.tasks {
        for item in &task_result.items {
            let attempt = latest_attempt(item);
            let counts = attempt.map_or_else(SampleCounts::default, |attempt| {
                counts_of(attempt.samples.iter())
            });
            let issue = attempt.and_then(|attempt| issue_summary(attempt.samples.iter()));
            let (conclusion, _) = target_conclusion(attempt, counts);
            if matches!(
                conclusion.as_str(),
                "成功" | "播放成功" | "播放成功，指标完整"
            ) {
                continue;
            }
            let reason = issue
                .or_else(|| {
                    attempt
                        .and_then(|attempt| attempt.error.as_ref())
                        .map(|error| error.message.clone())
                })
                .unwrap_or_else(|| "—".to_string());
            if let Some(group) =
                groups
                    .iter_mut()
                    .find(|(existing_conclusion, existing_reason, _)| {
                        *existing_conclusion == conclusion && *existing_reason == reason
                    })
            {
                group.2 += 1;
            } else {
                groups.push((conclusion, reason, 1));
            }
        }
    }
    if groups.is_empty() {
        return "未发现访问受限、采集失败或缺失目标。".to_string();
    }
    groups.sort_by_key(|group| std::cmp::Reverse(group.2));
    groups
        .iter()
        .map(|(conclusion, reason, count)| {
            if reason == "—" {
                format!("{count} 个目标{conclusion}")
            } else {
                format!("{count} 个目标{conclusion}：{reason}")
            }
        })
        .collect::<Vec<_>>()
        .join("；")
}

fn next_table_guidance(result: &ResultSet) -> String {
    if problem_summary(result) == "未发现访问受限、采集失败或缺失目标。" {
        "直接看“任务结论”和“目标结果”；需要核对时再看“指标明细”与“各次执行”，原始字段见两张附件表。"
            .to_string()
    } else {
        "先看“目标结果”定位未取得成功的目标，再用“指标明细”核对每个指标的数值或原因；执行过程看“各次执行”；证据与请求看“证据与产物”“请求摘要”；原始字段看两张附件表。".to_string()
    }
}

fn cover_sheet(result: &ResultSet) -> SheetData {
    let mut rows: Vec<Vec<Value>> = Vec::new();
    let mut push = |category: &str, item: &str, content: Value| {
        rows.push(vec![text(category), text(item), content]);
    };
    let summary = &result.summary;
    let scope_text = with_code(scope_label(&result.scope), &result.scope);
    let task_count = result.tasks.len();
    let item_count: usize = result.tasks.iter().map(|task| task.items.len()).sum();
    let playback_text = match &summary.playback {
        Some(playback) => format!(
            "已播放 {}；播放失败 {}；播放受限 {}；未开始 {}；播放成功率 {}",
            playback.played,
            playback.failed,
            playback.blocked,
            playback.not_started,
            rate_text(playback.rate)
        ),
        None => "本次范围不含视频播放结果".to_string(),
    };
    let sample_counts = summary_sample_counts(result);

    push(
        "快速判断",
        "这是什么",
        text(format!(
            "这是{scope_text} {} 的测量结果工作簿，共 {task_count} 个任务、{item_count} 个目标；生成时间 {}（UTC）。先看本页快速判断，再按需查看明细。",
            result.scope_id, result.generated_at
        )),
    );
    push("快速判断", "总体结论", text(overall_conclusion(result)));
    push("快速判断", "哪里有问题", text(problem_summary(result)));
    push(
        "快速判断",
        "接着看哪张表",
        text(next_table_guidance(result)),
    );
    push(
        "范围与时间",
        "范围与生成时间",
        text(format!(
            "{scope_text} {}；生成时间 {}（UTC）",
            result.scope_id, result.generated_at
        )),
    );
    push(
        "总体数据",
        "执行与完整率",
        text(format!(
            "计划 {} 项；已结束 {}；执行失败 {}；已取消 {}；未开始 {}；执行中 {}；完整 {}/{} 项，完整率 {}",
            summary.execution.planned,
            summary.execution.completed,
            summary.execution.failed,
            summary.execution.cancelled,
            summary.execution.not_started,
            summary.execution.running,
            summary.completeness.numerator,
            summary.completeness.denominator,
            rate_text(summary.completeness.rate)
        )),
    );
    push("总体数据", "视频播放结果", text(playback_text));
    push(
        "总体数据",
        "样本状态",
        text(format!(
            "已测得 {} 项；缺失 {} 项（按各目标最新一次执行统计）",
            sample_counts.observed,
            sample_counts.missing()
        )),
    );
    push(
        "四类任务结果",
        "网页打开",
        text("看主文档 TTFB、FCP、LCP、加载耗时与状态码；状态码 200–399 计为成功。"),
    );
    push(
        "四类任务结果",
        "视频播放",
        text("看首播耗时、有效播放时长、下载速率、帧率、分辨率与声明码率；播放状态分为已播放、播放失败、播放受限、未开始。"),
    );
    push(
        "四类任务结果",
        "文件下载",
        text("看下载耗时、平均速率、首字节耗时与状态码；快速窗口限制最大字节数，完整窗口不限。"),
    );
    push(
        "四类任务结果",
        "网络连通",
        text("看平均往返耗时、丢包率与抖动；丢包率与成功率按已测得样本计算。"),
    );
    push(
        "结果分类",
        "四类结果",
        text("成功（已测得，含合法零）；访问受限（blocked）；未获得数值（不支持、未采集、无数据）；采集失败（collection_failed）。"),
    );
    push(
        "采集窗口",
        "快速窗口",
        text("只采集窗口内核心指标，停止条件较早，用于快速判断。"),
    );
    push(
        "采集窗口",
        "完整窗口",
        text("在窗口内指标之外采集延后指标，停止条件更晚或时限更长，用于完整指标与横向比较。"),
    );
    let mut seen_modes: Vec<(TaskType, Mode)> = Vec::new();
    for task_result in &result.tasks {
        let key = (task_result.task.task_type, task_result.task.mode);
        if seen_modes.contains(&key) {
            continue;
        }
        seen_modes.push(key);
        let policy = mode_policy(key.0, key.1);
        push(
            "采集窗口",
            &format!("本结果 · {} {}", task_type_label(key.0), mode_label(key.1)),
            text(window_description(policy)),
        );
    }
    push(
        "成功率与完整率",
        "成功率分母（指标）",
        text("成功率 = 满足成功判定阈值的已测得样本数 ÷ 已测得样本数；访问受限、采集失败、不支持、未采集与无数据不计入分母；已测得样本为 0 时为空。"),
    );
    push(
        "成功率与完整率",
        "成功率分母（视频播放）",
        text("播放成功率 = 已播放项数 ÷（已播放 + 播放失败）；播放受限与未开始不计入分母；分母为 0 时为空。"),
    );
    push(
        "成功率与完整率",
        "完整率",
        text("完整率 = 完整项数 ÷ 计划项数；完整项要求最新一次尝试已结束、有效，且任务要求的每个指标都有已测得、无数据或不支持样本。"),
    );
    push(
        "成功率与完整率",
        "合法零",
        text("已测得样本的数值 0 是有效结果，计入已测得与完整项，不作为缺失。"),
    );
    push(
        "成功率与完整率",
        "缺失计数",
        text("缺失计数 = 样本总数 − 已测得数；访问受限、采集失败、不支持、未采集与无数据都计入缺失。"),
    );
    push(
        "状态说明",
        "已测得（observed）",
        text("取得数值；0 为合法测量结果。"),
    );
    push(
        "状态说明",
        "访问受限（blocked）",
        text("登录、反爬、策略、地区或自动播放限制导致未取得数值；原因列给出具体原因，例如“需要登录，19 项未采集”。"),
    );
    push(
        "状态说明",
        "采集失败（collection_failed）",
        text("超时、网络故障、进程退出、协议或解码错误导致未取得数值。"),
    );
    push(
        "状态说明",
        "不支持（unsupported）",
        text("目标或接口不提供该指标，如编码不支持、DRM 保护、接口未暴露。"),
    );
    push(
        "状态说明",
        "未采集（not_collected）",
        text("指标不在当前窗口、采集器未调度、未到达或采集被取消。"),
    );
    push(
        "状态说明",
        "无数据（nullable）",
        text("指标可空且本次没有可用观测，如无候选、无绘制、无观测。"),
    );
    push(
        "空单元格",
        "空单元格",
        text("空单元格表示没有数值或该项尚未发生：样本未测得、指标不适用于当前任务类型，或任务尚未开始/结束；具体原因看状态与原因列。文本列中的“—”表示无该项数据。"),
    );
    push(
        "空单元格",
        "原始状态",
        text("指标明细的“原始状态”与各次执行的“原始状态”保留 observed、blocked、failed 等原始代码供技术核对。"),
    );
    let purposes = [
        "本表：先回答这是什么、总体结论、哪里有问题、接着看哪张表，再给出口径与图例。",
        "每个任务一行：执行结果、完整率、播放成功率、样本状态计数与结论。",
        "每个目标一行，取最新一次执行：先给结论、原因、关键指标、状态码、耗时/速率与重试信息，再给目标标识。",
        "每个目标一行：按该目标各次测试的最新执行计算平均值，给出平均指标、参与平均的次数与关键耗时/速率。",
        "每个任务每个指标一行：中文名、单位、采集安排、样本计数、通俗释义与定义版本。",
        "每次尝试的每个样本一行：格式化数值、中文状态与原因、来源与采集窗口。",
        "每次尝试一行：状态、有效性、播放信息、错误与结论，不展开样本明细。",
        "每个产物一行：用户可见产物含存储引用；受限产物仅保留元数据与请求摘要。",
        "每个请求一行：状态码、字节数、耗时与资源类型。",
        "每个事件一行：相对时间、事件、来源与详情。",
        "任务与范围的原始字段、代码与汇总，供核对。",
        "结果引用的指标定义版本与目录释义。",
    ];
    for (name, purpose) in SHEET_NAMES.iter().zip(purposes) {
        push("工作表用途", name, text(purpose));
    }
    push(
        "追溯方式",
        "关联键",
        text("按任务 ID、目标、尝试 ID 与产物 ID 从结论表关联到指标明细、各次执行、证据与请求。"),
    );
    push(
        "追溯方式",
        "统计口径",
        text("任务结论、目标结果与指标说明按各目标最新一次执行统计；平均值汇总按每个目标下各次测试的最新执行计算平均值，仅使用已测得样本；指标明细与各次执行保留全部历史尝试。附件-任务原始字段保留全部原始任务字段。"),
    );
    SheetData {
        name: "开始阅读",
        columns: vec![
            col("类别", 14.0, true),
            col("项目", 26.0, true),
            col("内容", 76.0, true),
        ],
        rows,
    }
}

fn summary_sample_counts(result: &ResultSet) -> SampleCounts {
    let mut counts = SampleCounts::default();
    for task_result in &result.tasks {
        for sample in latest_samples(task_result) {
            counts.add(sample);
        }
    }
    counts
}

fn task_conclusion_sheet(result: &ResultSet) -> SheetData {
    let mut rows = Vec::new();
    for task_result in &result.tasks {
        let task = &task_result.task;
        let samples = latest_samples(task_result);
        let counts = counts_of(samples.iter().copied());
        let issue = issue_summary(samples.iter().copied());
        let first_error = task_result
            .items
            .iter()
            .filter_map(latest_attempt)
            .filter_map(|attempt| attempt.error.as_ref())
            .map(|error| error.message.clone())
            .next();
        let reason_summary = issue
            .clone()
            .or(first_error)
            .unwrap_or_else(|| "—".to_string());
        let conclusion = task_conclusion(task, issue.as_deref());
        let playback = task.playback.as_ref();
        let mut row = vec![
            text(task.task_id.clone()),
            text(task_type_label(task.task_type)),
            text(mode_label(task.mode)),
            tinted(
                task_status_label(task.status),
                task_status_tone(task.status),
            ),
            count(task.target_count),
            count(task.repeat_count),
            count(task.max_attempts),
            count(task.execution.planned),
            count(task.execution.completed),
            count(task.execution.failed),
            count(task.execution.cancelled),
            count(task.execution.not_started),
            count(task.execution.running),
            count(task.completeness.numerator),
            text(rate_text(task.completeness.rate)),
            count(counts.observed),
            count(counts.missing()),
            count(counts.blocked),
            count(counts.collection_failed),
            count(counts.not_collected),
            count(counts.unsupported),
            count(counts.nullable),
        ];
        match playback {
            Some(playback) => {
                row.push(count(playback.played));
                row.push(count(playback.failed));
                row.push(count(playback.blocked));
                row.push(count(playback.not_started));
                row.push(text(rate_text(playback.rate)));
            }
            None => {
                for _ in 0..5 {
                    row.push(text("—"));
                }
            }
        }
        row.push(tinted(conclusion.clone(), conclusion_tone(&conclusion)));
        row.push(text(reason_summary));
        row.push(optional_date(task.started_at.as_deref()));
        row.push(optional_date(task.finished_at.as_deref()));
        rows.push(row);
    }
    SheetData {
        name: "任务结论",
        columns: vec![
            col("任务ID", 32.0, false),
            col("任务类型", 12.0, false),
            col("模式", 8.0, false),
            col("状态", 12.0, false),
            col("目标数", 9.0, false),
            col("重复次数", 9.0, false),
            col("最大尝试次数", 12.0, false),
            col("计划项数", 9.0, false),
            col("已结束", 9.0, false),
            col("执行失败", 9.0, false),
            col("已取消", 9.0, false),
            col("未开始", 9.0, false),
            col("执行中", 9.0, false),
            col("完整项数", 9.0, false),
            col("完整率", 12.0, false),
            col("已测得样本", 11.0, false),
            col("缺失样本", 10.0, false),
            col("访问受限", 10.0, false),
            col("采集失败", 10.0, false),
            col("未采集", 9.0, false),
            col("不支持", 9.0, false),
            col("无数据", 9.0, false),
            col("播放成功", 9.0, false),
            col("播放失败", 9.0, false),
            col("播放受限", 9.0, false),
            col("播放未开始", 11.0, false),
            col("播放成功率", 13.0, false),
            col("结论", 52.0, true),
            col("原因摘要", 48.0, true),
            col("开始时间（UTC）", 22.0, false),
            col("结束时间（UTC）", 22.0, false),
        ],
        rows,
    }
}

fn target_result_sheet(result: &ResultSet) -> SheetData {
    let mut rows = Vec::new();
    for task_result in &result.tasks {
        let task = &task_result.task;
        let (duration_metric, duration_label) = key_duration_metric(task.task_type);
        for item in &task_result.items {
            let attempt = latest_attempt(item);
            let counts = attempt.map_or_else(SampleCounts::default, |attempt| {
                counts_of(attempt.samples.iter())
            });
            let issue = attempt.and_then(|attempt| issue_summary(attempt.samples.iter()));
            let reason = reason_text(
                issue.as_deref(),
                attempt.and_then(|attempt| attempt.error.as_ref()),
            );
            let (conclusion, tone) = target_conclusion(attempt, counts);
            let duration_value = attempt.and_then(|attempt| sample_value(attempt, duration_metric));
            let first_play = if task.task_type == TaskType::Video {
                attempt.and_then(|attempt| sample_value(attempt, "video.startup_ms"))
            } else {
                None
            };
            let key_rate = attempt.and_then(|attempt| key_rate_value(task.task_type, attempt));
            let status_code =
                attempt.and_then(|attempt| status_code_value(task.task_type, attempt));
            let other_metrics = attempt
                .map(|attempt| key_metrics_text(task.task_type, attempt))
                .unwrap_or_else(|| "—".to_string());
            rows.push(vec![
                tinted(conclusion.clone(), tone),
                text(reason),
                text(other_metrics),
                text(duration_label),
                match duration_value {
                    Some(value) => number(value, NumberFormat::Decimal(1)),
                    None => Value::Empty,
                },
                match first_play {
                    Some(value) => number(value, NumberFormat::Decimal(1)),
                    None => Value::Empty,
                },
                match key_rate {
                    Some(value) => number(value, NumberFormat::Count),
                    None => Value::Empty,
                },
                match status_code {
                    Some(value) => number(value, NumberFormat::StatusCode),
                    None => Value::Empty,
                },
                text(retest_text(item)),
                attempt.map_or_else(
                    || text("—"),
                    |attempt| {
                        tinted(
                            attempt_status_label(attempt.status),
                            attempt_status_tone(attempt.status),
                        )
                    },
                ),
                attempt.map_or_else(
                    || text("—"),
                    |attempt| text(validity_label(attempt.validity)),
                ),
                count(counts.observed),
                count(counts.missing()),
                text(item.target.clone()),
                dash_text(item.platform.as_deref()),
                count(item.repeat_index),
                text(task.task_id.clone()),
                text(item.item_id.clone()),
                optional_text(item.latest_attempt_id.as_deref()),
                attempt.map_or(Value::Empty, |attempt| date(&attempt.started_at)),
                optional_date(attempt.and_then(|attempt| attempt.finished_at.as_deref())),
            ]);
        }
    }
    SheetData {
        name: "目标结果",
        columns: vec![
            col("结论", 32.0, true),
            col("原因", 48.0, true),
            col("关键指标", 60.0, true),
            col("关键耗时指标", 12.0, false),
            col("关键耗时（毫秒）", 16.0, false),
            col("首播耗时（毫秒）", 16.0, false),
            col("关键速率（字节/秒）", 18.0, false),
            col("状态码", 9.0, false),
            col("复测信息", 44.0, true),
            col("尝试状态", 12.0, false),
            col("有效性", 10.0, false),
            col("已测得样本", 11.0, false),
            col("缺失样本", 10.0, false),
            col("目标", 46.0, true),
            col("平台", 12.0, false),
            col("重复序号", 9.0, false),
            col("任务ID", 32.0, false),
            col("目标ID", 34.0, false),
            col("最新尝试ID", 34.0, false),
            col("开始时间（UTC）", 22.0, false),
            col("结束时间（UTC）", 22.0, false),
        ],
        rows,
    }
}

fn average_sheet(result: &ResultSet) -> SheetData {
    let mut rows = Vec::new();
    for task_result in &result.tasks {
        let task = &task_result.task;
        let (duration_metric, duration_label) = key_duration_metric(task.task_type);
        for group in target_groups(&task_result.items) {
            let Some(first) = group.first() else {
                continue;
            };
            let attempts: Vec<&Attempt> = group
                .iter()
                .filter_map(|item| latest_attempt(item))
                .collect();
            let samples = latest_metric_samples_for(group.iter().copied());
            let mut average_parts = Vec::new();
            for metric_id in task_metric_ids(task, &samples) {
                let Some(definition) = definition(&metric_id) else {
                    continue;
                };
                if !definition.aggregations.contains(&Aggregation::Mean) {
                    continue;
                }
                let Some(metric_samples) = samples.get(&metric_id) else {
                    continue;
                };
                if let Some(display) = mean_metric_display(definition, metric_samples) {
                    average_parts.push(display);
                }
            }
            let average_text = if average_parts.is_empty() {
                "—".to_string()
            } else {
                average_parts.join("；")
            };
            let observed_attempts = attempts
                .iter()
                .filter(|attempt| counts_of(attempt.samples.iter()).observed > 0)
                .count();
            let (conclusion, tone) = if attempts.is_empty() {
                ("未执行".to_string(), Tone::Neutral)
            } else if observed_attempts == 0 {
                ("无可用结果".to_string(), Tone::Neutral)
            } else if observed_attempts == group.len() {
                (format!("已计算平均值（{observed_attempts} 次）"), Tone::Ok)
            } else {
                (
                    format!("部分平均（{observed_attempts} / {} 次有结果）", group.len()),
                    Tone::Warn,
                )
            };
            let duration_average = mean_metric_value(&samples, duration_metric);
            let first_play_average = if task.task_type == TaskType::Video {
                mean_metric_value(&samples, "video.startup_ms")
            } else {
                None
            };
            let key_rate_average = key_rate_metric_id(task.task_type)
                .and_then(|metric_id| mean_metric_value(&samples, metric_id));
            let average_observed = if attempts.is_empty() {
                None
            } else {
                Some(
                    attempts
                        .iter()
                        .map(|attempt| counts_of(attempt.samples.iter()).observed as f64)
                        .sum::<f64>()
                        / attempts.len() as f64,
                )
            };
            let average_missing = if attempts.is_empty() {
                None
            } else {
                Some(
                    attempts
                        .iter()
                        .map(|attempt| counts_of(attempt.samples.iter()).missing() as f64)
                        .sum::<f64>()
                        / attempts.len() as f64,
                )
            };
            rows.push(vec![
                tinted(conclusion, tone),
                text(average_text),
                text(duration_label),
                duration_average.map_or(Value::Empty, |value| {
                    number(value, NumberFormat::Decimal(1))
                }),
                first_play_average.map_or(Value::Empty, |value| {
                    number(value, NumberFormat::Decimal(1))
                }),
                key_rate_average.map_or(Value::Empty, |value| number(value, NumberFormat::Count)),
                count(observed_attempts as u64),
                count(group.len() as u64),
                average_observed.map_or(Value::Empty, |value| {
                    number(value, NumberFormat::Decimal(1))
                }),
                average_missing.map_or(Value::Empty, |value| {
                    number(value, NumberFormat::Decimal(1))
                }),
                text(first.target.clone()),
                dash_text(first.platform.as_deref()),
                text(task.task_id.clone()),
            ]);
        }
    }
    SheetData {
        name: "平均值汇总",
        columns: vec![
            col("平均值结论", 34.0, true),
            col("平均指标", 90.0, true),
            col("平均关键耗时指标", 14.0, false),
            col("平均关键耗时（毫秒）", 16.0, false),
            col("平均首播耗时（毫秒）", 16.0, false),
            col("平均关键速率（字节/秒）", 18.0, false),
            col("有结果的测试次数", 12.0, false),
            col("测试次数", 9.0, false),
            col("平均已测得样本", 12.0, false),
            col("平均缺失样本", 11.0, false),
            col("目标", 46.0, true),
            col("平台", 12.0, false),
            col("任务ID", 32.0, false),
        ],
        rows,
    }
}

fn task_metric_ids(task: &Task, latest_metrics: &HashMap<String, Vec<&Sample>>) -> Vec<String> {
    let mode_key = ModeKey::from_task(task.task_type, task.mode);
    let mut ids: Vec<String> = catalog()
        .metrics
        .iter()
        .filter(|metric| metric.modes.contains(&mode_key))
        .map(|metric| metric.metric_id.clone())
        .collect();
    for metric_id in &task.metric_ids {
        if !ids.contains(metric_id) {
            ids.push(metric_id.clone());
        }
    }
    let mut extra: Vec<&String> = latest_metrics.keys().collect();
    extra.sort();
    for metric_id in extra {
        if !ids.contains(metric_id) {
            ids.push(metric_id.clone());
        }
    }
    ids
}

fn metric_note(definition: &MetricDefinition) -> String {
    let meaning = metric_meaning(&definition.metric_id)
        .trim_end_matches('。')
        .to_string();
    let mut parts = vec![
        meaning,
        format!("单位 {}", unit_label(definition.unit)),
        format!("精度 {} 位", definition.precision_digits),
        format!("来源 {}", source_kind_label(definition.source_kind)),
        format!(
            "聚合 {}",
            definition
                .aggregations
                .iter()
                .map(|aggregation| aggregation_label(*aggregation))
                .collect::<Vec<_>>()
                .join("、")
        ),
        format!(
            "适用模式 {}",
            definition
                .modes
                .iter()
                .map(|mode| mode_key_label(*mode))
                .collect::<Vec<_>>()
                .join("、")
        ),
    ];
    if let Some(success) = &definition.success_when {
        parts.push(format!(
            "成功判定 {}～{}",
            format_bound(success.lower),
            format_bound(success.upper)
        ));
    }
    parts.join("；")
}

fn metric_status_summary(counts: SampleCounts, samples: &[&Sample]) -> String {
    if counts.total == 0 {
        return "本次无样本".to_string();
    }
    if counts.missing() == 0 {
        return "全部已测得".to_string();
    }
    issue_summary(samples.iter().copied()).unwrap_or_else(|| "存在缺失".to_string())
}

fn metric_status_tone(counts: SampleCounts) -> Tone {
    if counts.total == 0 {
        Tone::Neutral
    } else if counts.missing() == 0 {
        Tone::Ok
    } else if counts.collection_failed > 0 {
        Tone::Fail
    } else if counts.blocked > 0 {
        Tone::Blocked
    } else {
        Tone::Warn
    }
}

fn metric_guide_sheet(result: &ResultSet) -> SheetData {
    let mut rows = Vec::new();
    for task_result in &result.tasks {
        let task = &task_result.task;
        let policy = mode_policy(task.task_type, task.mode);
        let latest_metrics = latest_metric_samples(&task_result.items);
        for metric_id in task_metric_ids(task, &latest_metrics) {
            let samples = latest_metrics.get(&metric_id).cloned().unwrap_or_default();
            let counts = counts_of(samples.iter().copied());
            let definition = definition(&metric_id);
            let label = definition
                .map(|definition| definition.label.clone())
                .unwrap_or_else(|| metric_id.clone());
            let unit = definition
                .map(|definition| definition.unit)
                .or_else(|| samples.first().map(|sample| sample.unit));
            let unit_text = unit
                .map(|unit| with_code(unit_label(unit), &code(&unit)))
                .unwrap_or_else(|| "—".to_string());
            let precision = definition
                .map(|definition| u64::from(definition.precision_digits))
                .or_else(|| {
                    samples
                        .first()
                        .map(|sample| u64::from(sample.precision_digits))
                });
            let required = if task.metric_ids.contains(&metric_id) {
                "是"
            } else {
                "否"
            };
            let arrangement = if policy.metric_ids.contains(&metric_id) {
                "窗口内采集"
            } else if policy.deferred_metric_ids.contains(&metric_id) {
                "延后采集（不在本次窗口）"
            } else if task.metric_ids.contains(&metric_id) {
                "任务指定"
            } else {
                "未纳入"
            };
            let mut versions = BTreeSet::new();
            for reference in &result.definitions {
                if reference.metric_id == metric_id {
                    versions.insert(reference.version.clone());
                }
            }
            for sample in &samples {
                versions.insert(sample.definition_version.clone());
            }
            let version_text = if versions.is_empty() {
                "—".to_string()
            } else {
                versions.into_iter().collect::<Vec<_>>().join("、")
            };
            let note = definition
                .map(metric_note)
                .unwrap_or_else(|| "指标不在目录中，按结果字段展示".to_string());
            let summary = metric_status_summary(counts, &samples);
            rows.push(vec![
                text(task.task_id.clone()),
                text(metric_id.clone()),
                text(label),
                text(unit_text),
                optional_count(precision),
                text(required),
                text(arrangement),
                count(counts.total),
                count(counts.observed),
                count(counts.missing()),
                count(counts.blocked),
                count(counts.collection_failed),
                count(counts.unsupported),
                count(counts.not_collected),
                count(counts.nullable),
                tinted(summary, metric_status_tone(counts)),
                text(note),
                text(version_text),
            ]);
        }
    }
    SheetData {
        name: "指标说明",
        columns: vec![
            col("任务ID", 32.0, false),
            col("指标ID", 42.0, false),
            col("指标中文名", 28.0, true),
            col("单位", 16.0, false),
            col("精度", 7.0, false),
            col("本任务要求", 10.0, false),
            col("采集安排", 22.0, false),
            col("最新样本数", 10.0, false),
            col("已测得", 8.0, false),
            col("缺失计数", 9.0, false),
            col("访问受限", 9.0, false),
            col("采集失败", 9.0, false),
            col("不支持", 8.0, false),
            col("未采集", 8.0, false),
            col("无数据", 8.0, false),
            col("状态摘要", 44.0, true),
            col("指标释义", 60.0, true),
            col("定义版本", 14.0, false),
        ],
        rows,
    }
}

fn metric_detail_sheet(result: &ResultSet) -> SheetData {
    let mut rows = Vec::new();
    for task_result in &result.tasks {
        for item in &task_result.items {
            for attempt in &item.attempts {
                for sample in &attempt.samples {
                    let definition = definition(&sample.metric_id);
                    let label = definition
                        .map(|definition| definition.label.clone())
                        .unwrap_or_else(|| sample.metric_id.clone());
                    let value = match (sample.status, sample.value) {
                        (SampleStatus::Observed, Some(value)) => number(
                            value,
                            sample_number_format(sample.unit, sample.precision_digits),
                        ),
                        _ => Value::Empty,
                    };
                    let reason = sample.reason.as_ref();
                    let reason_label_text = reason
                        .map(|reason| reason_label(reason.code).to_string())
                        .unwrap_or_else(|| "—".to_string());
                    let reason_code = reason
                        .map(|reason| code(&reason.code))
                        .unwrap_or_else(|| "—".to_string());
                    let reason_message = reason
                        .and_then(|reason| reason.message.clone())
                        .unwrap_or_else(|| "—".to_string());
                    rows.push(vec![
                        text(task_result.task.task_id.clone()),
                        text(item.target.clone()),
                        text(attempt.attempt_id.clone()),
                        text(sample.sample_id.clone()),
                        text(label),
                        text(sample.metric_id.clone()),
                        tinted(
                            sample_status_label(sample.status),
                            sample_status_tone(sample.status),
                        ),
                        text(code(&sample.status)),
                        value,
                        text(with_code(unit_label(sample.unit), &code(&sample.unit))),
                        text(reason_label_text),
                        text(reason_code),
                        text(reason_message),
                        text(with_code(
                            source_kind_label(sample.source.kind),
                            &code(&sample.source.kind),
                        )),
                        text(sample.source.name.clone()),
                        dash_text(sample.source.version.as_deref()),
                        text(sample.definition_version.clone()),
                        count(u64::from(sample.precision_digits)),
                        date(&sample.observed_window.started_at),
                        date(&sample.observed_window.ended_at),
                    ]);
                }
            }
        }
    }
    SheetData {
        name: "指标明细",
        columns: vec![
            col("任务ID", 32.0, false),
            col("目标", 44.0, true),
            col("尝试ID", 34.0, false),
            col("样本ID", 34.0, false),
            col("指标中文名", 28.0, true),
            col("指标ID", 40.0, false),
            col("状态", 11.0, false),
            col("原始状态", 16.0, false),
            col("数值", 14.0, false),
            col("单位", 16.0, false),
            col("原因", 16.0, false),
            col("原因代码", 22.0, false),
            col("原因说明", 40.0, true),
            col("来源类型", 16.0, false),
            col("来源名称", 22.0, true),
            col("来源版本", 10.0, false),
            col("定义版本", 10.0, false),
            col("精度位数", 9.0, false),
            col("采集开始（UTC）", 22.0, false),
            col("采集结束（UTC）", 22.0, false),
        ],
        rows,
    }
}

fn invalid_reasons_text(attempt: &Attempt) -> String {
    if attempt.invalid_reasons.is_empty() {
        return "—".to_string();
    }
    attempt
        .invalid_reasons
        .iter()
        .map(|reason| with_code(invalid_reason_label(*reason), &code(reason)))
        .collect::<Vec<_>>()
        .join("、")
}

fn yes_no(value: bool) -> Value {
    text(if value { "是" } else { "否" })
}

fn attempt_sheet(result: &ResultSet) -> SheetData {
    let mut rows = Vec::new();
    for task_result in &result.tasks {
        for item in &task_result.items {
            for attempt in &item.attempts {
                let counts = counts_of(attempt.samples.iter());
                let issue = issue_summary(attempt.samples.iter());
                let reason = reason_text(issue.as_deref(), attempt.error.as_ref());
                let (conclusion, tone) = attempt_conclusion(attempt, counts);
                let (playback_state, play_success, playback_ended, playback_canceled, startup) =
                    match &attempt.playback {
                        Some(playback) => (
                            tinted(
                                with_code(
                                    playback_state_label(playback.state),
                                    &code(&playback.state),
                                ),
                                playback_tone(playback.state),
                            ),
                            yes_no(playback.play_success),
                            yes_no(playback.ended),
                            yes_no(playback.canceled),
                            text(
                                playback
                                    .startup_evidence
                                    .map(|evidence| code(&evidence))
                                    .unwrap_or_else(|| "—".to_string()),
                            ),
                        ),
                        None => (text("—"), text("—"), text("—"), text("—"), text("—")),
                    };
                rows.push(vec![
                    text(task_result.task.task_id.clone()),
                    text(item.target.clone()),
                    count(item.repeat_index),
                    count(attempt.sequence),
                    text(attempt.attempt_id.clone()),
                    text(with_code(attempt_kind_label(&attempt.kind), &attempt.kind)),
                    text(
                        attempt
                            .retry_of_attempt_id
                            .clone()
                            .unwrap_or_else(|| "—".to_string()),
                    ),
                    tinted(
                        attempt_status_label(attempt.status),
                        attempt_status_tone(attempt.status),
                    ),
                    text(code(&attempt.status)),
                    text(with_code(
                        validity_label(attempt.validity),
                        &code(&attempt.validity),
                    )),
                    text(invalid_reasons_text(attempt)),
                    count(counts.total),
                    count(counts.observed),
                    count(counts.missing()),
                    count(counts.blocked),
                    count(counts.collection_failed),
                    count(counts.not_collected),
                    count(counts.unsupported),
                    count(counts.nullable),
                    playback_state,
                    play_success,
                    playback_ended,
                    playback_canceled,
                    startup,
                    tinted(conclusion.clone(), tone),
                    text(reason),
                    dash_text(attempt.error.as_ref().map(|error| error.code.as_str())),
                    dash_text(attempt.error.as_ref().map(|error| error.message.as_str())),
                    date(&attempt.started_at),
                    optional_date(attempt.finished_at.as_deref()),
                ]);
            }
        }
    }
    SheetData {
        name: "各次执行",
        columns: vec![
            col("任务ID", 32.0, false),
            col("目标", 44.0, true),
            col("重复序号", 9.0, false),
            col("执行序号", 9.0, false),
            col("尝试ID", 34.0, false),
            col("类型", 18.0, false),
            col("重试自", 34.0, false),
            col("状态", 12.0, false),
            col("原始状态", 12.0, false),
            col("有效性", 14.0, false),
            col("无效原因", 34.0, true),
            col("样本总数", 9.0, false),
            col("已测得", 8.0, false),
            col("缺失", 8.0, false),
            col("访问受限", 9.0, false),
            col("采集失败", 9.0, false),
            col("未采集", 8.0, false),
            col("不支持", 8.0, false),
            col("无数据", 8.0, false),
            col("播放状态", 14.0, false),
            col("播放成功", 9.0, false),
            col("已播完", 9.0, false),
            col("已取消", 9.0, false),
            col("起播依据", 10.0, false),
            col("结论", 30.0, true),
            col("原因", 46.0, true),
            col("错误代码", 20.0, false),
            col("错误说明", 40.0, true),
            col("开始时间（UTC）", 22.0, false),
            col("结束时间（UTC）", 22.0, false),
        ],
        rows,
    }
}

fn artifact_note(artifact: &Artifact) -> &'static str {
    if artifact.visibility == ArtifactVisibility::Restricted {
        "受限产物：仅显示元数据与请求摘要"
    } else if artifact.requests.is_some() {
        "用户可见：含存储引用与请求摘要"
    } else {
        "用户可见：含存储引用"
    }
}

fn evidence_sheet(result: &ResultSet) -> SheetData {
    let mut rows = Vec::new();
    for task_result in &result.tasks {
        for item in &task_result.items {
            for attempt in &item.attempts {
                for artifact in &attempt.artifacts {
                    let restricted = artifact.visibility == ArtifactVisibility::Restricted;
                    let media_type = if restricted {
                        Value::Empty
                    } else {
                        optional_text(artifact.media_type.as_deref())
                    };
                    let storage_key = if restricted {
                        Value::Empty
                    } else {
                        optional_text(artifact.storage_key.as_deref())
                    };
                    let size_bytes = if restricted {
                        Value::Empty
                    } else {
                        optional_count(artifact.size_bytes)
                    };
                    let sha256 = if restricted {
                        Value::Empty
                    } else {
                        optional_text(artifact.sha256.as_deref())
                    };
                    let request_count = artifact
                        .requests
                        .as_ref()
                        .map_or(Value::Empty, |requests| count(requests.len() as u64));
                    rows.push(vec![
                        text(task_result.task.task_id.clone()),
                        text(item.target.clone()),
                        text(attempt.attempt_id.clone()),
                        text(artifact.artifact_id.clone()),
                        text(with_code(
                            artifact_kind_label(artifact.kind),
                            &code(&artifact.kind),
                        )),
                        text(with_code(
                            visibility_label(artifact.visibility),
                            &code(&artifact.visibility),
                        )),
                        date(&artifact.created_at),
                        date(&artifact.captured_window.started_at),
                        date(&artifact.captured_window.ended_at),
                        media_type,
                        storage_key,
                        size_bytes,
                        sha256,
                        request_count,
                        text(artifact_note(artifact)),
                    ]);
                }
            }
        }
    }
    SheetData {
        name: "证据与产物",
        columns: vec![
            col("任务ID", 32.0, false),
            col("目标", 44.0, true),
            col("尝试ID", 34.0, false),
            col("产物ID", 34.0, false),
            col("产物类型", 22.0, false),
            col("可见性", 18.0, false),
            col("创建时间（UTC）", 22.0, false),
            col("采集开始（UTC）", 22.0, false),
            col("采集结束（UTC）", 22.0, false),
            col("媒体类型", 14.0, false),
            col("存储引用", 36.0, true),
            col("大小（字节）", 16.0, false),
            col("SHA-256", 66.0, false),
            col("请求数", 9.0, false),
            col("说明", 38.0, true),
        ],
        rows,
    }
}

fn request_sheet(result: &ResultSet) -> SheetData {
    let mut rows = Vec::new();
    for task_result in &result.tasks {
        for item in &task_result.items {
            for attempt in &item.attempts {
                for artifact in &attempt.artifacts {
                    let Some(requests) = &artifact.requests else {
                        continue;
                    };
                    for request in requests {
                        rows.push(vec![
                            text(task_result.task.task_id.clone()),
                            text(item.target.clone()),
                            text(attempt.attempt_id.clone()),
                            text(artifact.artifact_id.clone()),
                            text(with_code(
                                visibility_label(artifact.visibility),
                                &code(&artifact.visibility),
                            )),
                            text(request.request_id.clone()),
                            match request.status {
                                Some(status) => number(f64::from(status), NumberFormat::StatusCode),
                                None => Value::Empty,
                            },
                            optional_count(request.bytes),
                            match request.duration_ms {
                                Some(duration) => number(duration, NumberFormat::Decimal(1)),
                                None => Value::Empty,
                            },
                            text(request.resource_type.clone()),
                        ]);
                    }
                }
            }
        }
    }
    SheetData {
        name: "请求摘要",
        columns: vec![
            col("任务ID", 32.0, false),
            col("目标", 44.0, true),
            col("尝试ID", 34.0, false),
            col("产物ID", 34.0, false),
            col("产物可见性", 18.0, false),
            col("请求ID", 46.0, false),
            col("状态码", 9.0, false),
            col("字节数", 14.0, false),
            col("耗时（毫秒）", 14.0, false),
            col("资源类型", 20.0, false),
        ],
        rows,
    }
}

fn event_tone(kind: crate::measurement::model::TimelineEventKind) -> Tone {
    use crate::measurement::model::TimelineEventKind;
    match kind {
        TimelineEventKind::AccessBlock => Tone::Blocked,
        TimelineEventKind::CollectTimeout => Tone::Fail,
        TimelineEventKind::Canceled => Tone::Warn,
        TimelineEventKind::BufferStart => Tone::Warn,
        TimelineEventKind::FirstFrame | TimelineEventKind::PlaybackEnd => Tone::Ok,
        TimelineEventKind::NavigateStart
        | TimelineEventKind::PlayerReady
        | TimelineEventKind::BufferEnd
        | TimelineEventKind::DownloadStart
        | TimelineEventKind::FirstByte
        | TimelineEventKind::PingStart => Tone::Info,
    }
}

fn event_sheet(result: &ResultSet) -> SheetData {
    let mut rows = Vec::new();
    for task_result in &result.tasks {
        for item in &task_result.items {
            for attempt in &item.attempts {
                for (index, event) in attempt.events.iter().enumerate() {
                    let metric_ids = if event.metric_ids.is_empty() {
                        "—".to_string()
                    } else {
                        event.metric_ids.join("、")
                    };
                    rows.push(vec![
                        text(task_result.task.task_id.clone()),
                        text(item.target.clone()),
                        text(attempt.attempt_id.clone()),
                        count(index as u64),
                        number(event.at_ms, NumberFormat::Decimal(1)),
                        tinted(event_kind_label(event.kind), event_tone(event.kind)),
                        text(code(&event.kind)),
                        text(with_code(
                            source_kind_label(event.source.kind),
                            &code(&event.source.kind),
                        )),
                        text(event.source.name.clone()),
                        dash_text(event.source.version.as_deref()),
                        dash_text(event.detail.as_deref()),
                        text(metric_ids),
                    ]);
                }
            }
        }
    }
    SheetData {
        name: "时间线事件",
        columns: vec![
            col("任务ID", 32.0, false),
            col("目标", 44.0, true),
            col("尝试ID", 34.0, false),
            col("事件序号", 9.0, false),
            col("相对时间（毫秒）", 16.0, false),
            col("事件", 14.0, false),
            col("事件代码", 18.0, false),
            col("来源类型", 16.0, false),
            col("来源名称", 22.0, true),
            col("来源版本", 10.0, false),
            col("详情", 46.0, true),
            col("相关指标", 40.0, true),
        ],
        rows,
    }
}

fn task_raw_sheet(result: &ResultSet) -> SheetData {
    let mut rows = Vec::new();
    for task_result in &result.tasks {
        let task = &task_result.task;
        let metric_ids = serde_json::to_string(&task.metric_ids).unwrap_or_default();
        let mut row = vec![
            text(result.scope.clone()),
            text(result.scope_id.clone()),
            text(task.task_id.clone()),
            text(code(&task.task_type)),
            text(code(&task.mode)),
            count(task.target_count),
            count(task.repeat_count),
            count(task.max_attempts),
            text(metric_ids),
            text(code(&task.status)),
            date(&task.created_at),
            optional_date(task.started_at.as_deref()),
            optional_date(task.finished_at.as_deref()),
            optional_text(task.plan_id.as_deref()),
            optional_text(task.plan_run_id.as_deref()),
            count(task.execution.planned),
            count(task.execution.not_started),
            count(task.execution.running),
            count(task.execution.completed),
            count(task.execution.failed),
            count(task.execution.cancelled),
            count(task.completeness.numerator),
            count(task.completeness.denominator),
            rate(task.completeness.rate),
        ];
        match &task.playback {
            Some(playback) => {
                row.push(count(playback.played));
                row.push(count(playback.failed));
                row.push(count(playback.blocked));
                row.push(count(playback.not_started));
                row.push(count(playback.denominator));
                row.push(rate(playback.rate));
            }
            None => {
                for _ in 0..6 {
                    row.push(Value::Empty);
                }
            }
        }
        rows.push(row);
    }
    SheetData {
        name: "附件-任务原始字段",
        columns: vec![
            col("范围", 8.0, false),
            col("范围ID", 32.0, false),
            col("任务ID", 32.0, false),
            col("任务类型代码", 12.0, false),
            col("模式代码", 8.0, false),
            col("目标数", 9.0, false),
            col("重复次数", 9.0, false),
            col("最大尝试次数", 12.0, false),
            col("指标ID列表", 70.0, true),
            col("状态代码", 12.0, false),
            col("创建时间（UTC）", 22.0, false),
            col("开始时间（UTC）", 22.0, false),
            col("结束时间（UTC）", 22.0, false),
            col("计划ID", 32.0, false),
            col("运行ID", 32.0, false),
            col("计划项数", 9.0, false),
            col("未开始", 9.0, false),
            col("执行中", 9.0, false),
            col("已结束", 9.0, false),
            col("失败", 9.0, false),
            col("已取消", 9.0, false),
            col("完整项数", 9.0, false),
            col("完整分母", 9.0, false),
            col("完整率", 12.0, false),
            col("播放成功", 9.0, false),
            col("播放失败", 9.0, false),
            col("播放受限", 9.0, false),
            col("播放未开始", 11.0, false),
            col("播放分母", 9.0, false),
            col("播放成功率", 13.0, false),
        ],
        rows,
    }
}

fn definition_sheet(result: &ResultSet) -> SheetData {
    let mut rows = Vec::new();
    for reference in &result.definitions {
        let definition = definition(&reference.metric_id);
        let label = definition
            .map(|definition| definition.label.clone())
            .unwrap_or_else(|| "—".to_string());
        let unit = definition
            .map(|definition| with_code(unit_label(definition.unit), &code(&definition.unit)))
            .unwrap_or_else(|| "—".to_string());
        let precision = definition.map(|definition| u64::from(definition.precision_digits));
        let source = definition
            .map(|definition| {
                with_code(
                    source_kind_label(definition.source_kind),
                    &code(&definition.source_kind),
                )
            })
            .unwrap_or_else(|| "—".to_string());
        let modes = definition
            .map(|definition| {
                definition
                    .modes
                    .iter()
                    .map(|mode| mode_key_label(*mode))
                    .collect::<Vec<_>>()
                    .join("、")
            })
            .unwrap_or_else(|| "—".to_string());
        let aggregations = definition
            .map(|definition| {
                definition
                    .aggregations
                    .iter()
                    .map(|aggregation| aggregation_label(*aggregation))
                    .collect::<Vec<_>>()
                    .join("、")
            })
            .unwrap_or_else(|| "—".to_string());
        let success = definition
            .and_then(|definition| definition.success_when.as_ref())
            .map(|success| {
                format!(
                    "{}～{}",
                    format_bound(success.lower),
                    format_bound(success.upper)
                )
            })
            .unwrap_or_else(|| "无".to_string());
        rows.push(vec![
            text(reference.metric_id.clone()),
            text(reference.version.clone()),
            text(label),
            text(unit),
            optional_count(precision),
            text(source),
            text(modes),
            text(aggregations),
            text(success),
        ]);
    }
    SheetData {
        name: "附件-定义版本",
        columns: vec![
            col("指标ID", 42.0, false),
            col("版本", 10.0, false),
            col("指标中文名", 28.0, true),
            col("单位", 16.0, false),
            col("精度", 7.0, false),
            col("来源类型", 16.0, false),
            col("适用模式", 32.0, true),
            col("聚合", 28.0, true),
            col("成功判定", 18.0, false),
        ],
        rows,
    }
}
