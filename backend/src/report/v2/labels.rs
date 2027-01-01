use serde::Serialize;

use crate::measurement::model::{
    Aggregation, ArtifactKind, ArtifactVisibility, AttemptStatus, InvalidReason, Mode, ModeKey,
    PlaybackState, ReasonCode, SampleStatus, SourceKind, TaskStatus, TaskType, TimelineEventKind,
    Unit, Validity,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    Ok,
    Warn,
    Fail,
    Blocked,
    Info,
    Neutral,
}

pub(crate) fn code<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| "unknown".to_string())
}

pub(crate) fn with_code(label: &str, code: &str) -> String {
    format!("{label}（{code}）")
}

pub(crate) fn task_type_label(value: TaskType) -> &'static str {
    match value {
        TaskType::Website => "网页打开",
        TaskType::Video => "视频播放",
        TaskType::Download => "文件下载",
        TaskType::Ping => "网络连通",
    }
}

pub(crate) fn task_status_label(value: TaskStatus) -> &'static str {
    match value {
        TaskStatus::Queued => "排队中",
        TaskStatus::Running => "执行中",
        TaskStatus::Completed => "已结束",
        TaskStatus::Failed => "执行失败",
        TaskStatus::Cancelled => "已取消",
    }
}

pub(crate) fn mode_label(value: Mode) -> &'static str {
    match value {
        Mode::Quick => "快速",
        Mode::Full => "完整",
    }
}

pub(crate) fn mode_key_label(value: ModeKey) -> &'static str {
    match value {
        ModeKey::WebsiteQuick => "网页快速",
        ModeKey::WebsiteFull => "网页完整",
        ModeKey::VideoQuick => "视频快速",
        ModeKey::VideoFull => "视频完整",
        ModeKey::DownloadQuick => "下载快速",
        ModeKey::DownloadFull => "下载完整",
        ModeKey::PingQuick => "Ping 快速",
        ModeKey::PingFull => "Ping 完整",
    }
}

pub(crate) fn attempt_status_label(value: AttemptStatus) -> &'static str {
    match value {
        AttemptStatus::Running => "执行中",
        AttemptStatus::Completed => "已结束",
        AttemptStatus::Failed => "执行失败",
        AttemptStatus::Cancelled => "已取消",
    }
}

pub(crate) fn validity_label(value: Validity) -> &'static str {
    match value {
        Validity::Valid => "有效",
        Validity::Invalid => "无效",
    }
}

pub(crate) fn playback_state_label(value: PlaybackState) -> &'static str {
    match value {
        PlaybackState::Played => "已播放",
        PlaybackState::Failed => "播放失败",
        PlaybackState::Blocked => "播放受限",
        PlaybackState::NotStarted => "未开始",
    }
}

pub(crate) fn sample_status_label(value: SampleStatus) -> &'static str {
    match value {
        SampleStatus::Observed => "已测得",
        SampleStatus::Nullable => "无数据",
        SampleStatus::NotCollected => "未采集",
        SampleStatus::Unsupported => "不支持",
        SampleStatus::CollectionFailed => "采集失败",
        SampleStatus::Blocked => "访问受限",
    }
}

pub(crate) fn attempt_kind_label(kind: &str) -> &'static str {
    match kind {
        "initial" => "首次执行",
        "retry" => "重试",
        _ => "其他",
    }
}

pub(crate) fn invalid_reason_label(value: InvalidReason) -> &'static str {
    match value {
        InvalidReason::DocumentHidden => "页面隐藏",
        InvalidReason::PlaybackRateChanged => "播放速率改变",
        InvalidReason::CanceledPartial => "取消时已产生部分观测",
        InvalidReason::ProbeConflict => "采集冲突",
    }
}

pub(crate) fn reason_label(value: ReasonCode) -> &'static str {
    match value {
        ReasonCode::NotApplicable => "不适用",
        ReasonCode::ConnectReused => "连接复用",
        ReasonCode::NoCandidates => "无候选",
        ReasonCode::NoPaint => "无绘制",
        ReasonCode::NoObservation => "无观测数据",
        ReasonCode::BytesFromCache => "来自缓存",
        ReasonCode::BytesUnattributedMse => "MSE 无法归因",
        ReasonCode::BytesUnattributedBlob => "Blob 无法归因",
        ReasonCode::ResourceTimingUnavailable => "资源计时不可用",
        ReasonCode::WindowClosed => "采集窗口结束",
        ReasonCode::CanceledPartial => "部分取消",
        ReasonCode::Canceled => "已取消",
        ReasonCode::CollectorNotScheduled => "采集器未调度",
        ReasonCode::NotReached => "未到达",
        ReasonCode::NotExposed => "接口未暴露",
        ReasonCode::CodecUnsupported => "编码不支持",
        ReasonCode::DrmProtected => "DRM 保护",
        ReasonCode::Timeout => "超时",
        ReasonCode::ProcessExit => "进程退出",
        ReasonCode::ProtocolError => "协议错误",
        ReasonCode::DecodeError => "解码错误",
        ReasonCode::StorageError => "存储错误",
        ReasonCode::EngineNotAvailable => "引擎不可用",
        ReasonCode::NetworkFailure => "网络故障",
        ReasonCode::PermissionDenied => "权限不足",
        ReasonCode::AuthRequired => "需要登录",
        ReasonCode::AntiBotBlocked => "反爬验证",
        ReasonCode::PolicyBlocked => "策略限制",
        ReasonCode::AutoplayBlocked => "自动播放受限",
        ReasonCode::RegionBlocked => "地区限制",
    }
}

pub(crate) fn error_code_label(code: &str) -> &'static str {
    match code {
        "not_applicable" => "不适用",
        "connect_reused" => "连接复用",
        "no_candidates" => "无候选",
        "no_paint" => "无绘制",
        "no_observation" => "无观测数据",
        "bytes_from_cache" => "来自缓存",
        "bytes_unattributed_mse" => "MSE 无法归因",
        "bytes_unattributed_blob" => "Blob 无法归因",
        "resource_timing_unavailable" => "资源计时不可用",
        "window_closed" => "采集窗口结束",
        "canceled_partial" => "部分取消",
        "canceled" => "已取消",
        "collector_not_scheduled" => "采集器未调度",
        "not_reached" => "未到达",
        "not_exposed" => "接口未暴露",
        "codec_unsupported" => "编码不支持",
        "drm_protected" => "DRM 保护",
        "timeout" => "超时",
        "process_exit" => "进程退出",
        "protocol_error" => "协议错误",
        "decode_error" => "解码错误",
        "storage_error" => "存储错误",
        "engine_not_available" => "引擎不可用",
        "network_failure" => "网络故障",
        "permission_denied" => "权限不足",
        "auth_required" => "需要登录",
        "anti_bot_blocked" => "反爬验证",
        "policy_blocked" => "策略限制",
        "autoplay_blocked" => "自动播放受限",
        "region_blocked" => "地区限制",
        other => {
            if other.is_empty() {
                "未提供"
            } else {
                "其他"
            }
        }
    }
}

pub(crate) fn unit_label(value: Unit) -> &'static str {
    match value {
        Unit::Ms => "毫秒",
        Unit::Byte => "字节",
        Unit::Count => "计数",
        Unit::Ratio => "比例",
        Unit::Score => "评分",
        Unit::Px => "像素",
        Unit::BytePerSecond => "字节/秒",
        Unit::FramePerSecond => "帧/秒",
        Unit::StatusCode => "状态码",
    }
}

pub(crate) fn metric_meaning(metric_id: &str) -> &'static str {
    match metric_id {
        "website.dns_ms" => "浏览器解析主文档域名所花的时间，越短表示域名解析越快。",
        "website.tcp_ms" => "与主文档服务器建立 TCP 连接所花的时间。",
        "website.tls_ms" => "与主文档服务器完成 TLS 握手的时间。",
        "website.response_status" => "主文档返回的 HTTP 状态码，200–399 表示正常响应。",
        "website.ttfb_ms" => "从发出请求到收到主文档第一个字节的时间。",
        "website.transfer_bytes" => "主文档传输的字节数。",
        "website.dom_content_loaded_ms" => "页面 HTML 解析完成、DOMContentLoaded 事件触发的时间。",
        "website.load_ms" => "页面 load 事件触发、主要资源加载完成的时间。",
        "website.fcp_ms" => "首次有内容绘制到屏幕的时间，反映用户多快看到页面内容。",
        "website.lcp_ms" => "页面最大内容元素完成绘制的时间，反映主要内容何时可见。",
        "website.cls" => "累计布局偏移，数值越小表示页面视觉越稳定。",
        "website.long_task_count" => "主线程上持续超过 50 毫秒的长任务数量。",
        "website.long_task_total_ms" => "长任务占用的总时长，越长表示页面越容易卡顿。",
        "website.resource_count" => "已关联到页面加载过程的资源请求数量。",
        "website.failed_resource_count" => "加载失败的资源请求数量。",
        "video.dns_ms" => "解析主内容域名所花的时间。",
        "video.tcp_ms" => "与主内容服务器建立 TCP 连接所花的时间。",
        "video.http_status" => "主内容返回的 HTTP 状态码。",
        "video.startup_ms" => "从发起播放到出现首个可呈现画面（首帧）的时间，也就是首播耗时。",
        "video.media_payload_bytes" => "视频媒体载荷传输的总字节数。",
        "video.manifest_bytes" => "媒体清单文件传输的字节数。",
        "video.segment_count" => "主内容媒体分段响应的数量。",
        "video.download_rate_bytes_per_second" => "媒体载荷的平均下载速率。",
        "video.rebuffer_count" => "首帧出现后再次发生缓冲的次数。",
        "video.rebuffer_ms" => "首帧出现后再次缓冲的总时长。",
        "video.active_play_ms" => "实际有效播放的时长。",
        "video.rebuffer_ratio" => "重缓冲时长占播放过程的比例，越低越流畅。",
        "video.observed_fps" => "实际呈现到屏幕的帧率。",
        "video.dropped_frames" => "播放过程中被丢弃的视频帧数量。",
        "video.decoded_frames" => "播放过程中已解码的视频帧数量。",
        "video.duration_ms" => "视频媒体的总时长。",
        "video.width_px" => "实际视频画面的宽度（像素）。",
        "video.height_px" => "实际视频画面的高度（像素）。",
        "video.declared_bitrate_bytes_per_second" => "媒体声明的码率，即每秒传输的媒体字节数。",
        "download.dns_ms" => "解析下载域名所花的时间。",
        "download.tcp_ms" => "与下载服务器建立 TCP 连接所花的时间。",
        "download.tls_ms" => "与下载服务器完成 TLS 握手的时间。",
        "download.response_status" => "下载请求返回的 HTTP 状态码。",
        "download.ttfb_ms" => "从发出下载请求到收到第一个字节的时间。",
        "download.transfer_bytes" => "下载实际收到的字节数。",
        "download.duration_ms" => "完成下载所花的总时间。",
        "download.rate_bytes_per_second" => "下载全过程的平均速率。",
        "download.peak_rate_bytes_per_second" => "下载过程中的最高瞬时速率。",
        "ping.packet_loss_ratio" => "网络探测中丢失数据包的比例，越低表示连通性越好。",
        "ping.rtt_mean_ms" => "网络往返耗时的平均值，越低表示响应越快。",
        "ping.rtt_min_ms" => "网络往返耗时的最小值。",
        "ping.rtt_max_ms" => "网络往返耗时的最大值。",
        "ping.rtt_jitter_ms" => "往返耗时的波动程度，越低表示网络越稳定。",
        _ => "该指标不在内置目录中，按采集结果展示。",
    }
}

pub(crate) fn source_kind_label(value: SourceKind) -> &'static str {
    match value {
        SourceKind::Dns => "DNS",
        SourceKind::Tcp => "TCP",
        SourceKind::Tls => "TLS",
        SourceKind::Http => "HTTP",
        SourceKind::Browser => "浏览器",
        SourceKind::Player => "播放器",
        SourceKind::Network => "网络",
        SourceKind::Derived => "推导",
        SourceKind::Import => "导入",
    }
}

pub(crate) fn artifact_kind_label(value: ArtifactKind) -> &'static str {
    match value {
        ArtifactKind::Screenshot => "截图",
        ArtifactKind::Trace => "跟踪记录",
        ArtifactKind::Har => "HAR 记录",
        ArtifactKind::RequestSummary => "请求摘要",
        ArtifactKind::Probe => "探测记录",
    }
}

pub(crate) fn visibility_label(value: ArtifactVisibility) -> &'static str {
    match value {
        ArtifactVisibility::User => "用户可见",
        ArtifactVisibility::Restricted => "受限",
    }
}

pub(crate) fn event_kind_label(value: TimelineEventKind) -> &'static str {
    match value {
        TimelineEventKind::NavigateStart => "开始导航",
        TimelineEventKind::PlayerReady => "播放器就绪",
        TimelineEventKind::FirstFrame => "首帧",
        TimelineEventKind::BufferStart => "开始缓冲",
        TimelineEventKind::BufferEnd => "缓冲结束",
        TimelineEventKind::PlaybackEnd => "播放结束",
        TimelineEventKind::AccessBlock => "访问受限",
        TimelineEventKind::CollectTimeout => "采集超时",
        TimelineEventKind::Canceled => "已取消",
        TimelineEventKind::DownloadStart => "开始下载",
        TimelineEventKind::FirstByte => "首个字节",
        TimelineEventKind::PingStart => "开始 Ping",
    }
}

pub(crate) fn aggregation_label(value: Aggregation) -> &'static str {
    match value {
        Aggregation::Mean => "均值",
        Aggregation::Sum => "求和",
        Aggregation::Min => "最小",
        Aggregation::Max => "最大",
        Aggregation::SuccessRatio => "成功率",
    }
}

pub(crate) fn window_event_label(event: &str) -> &'static str {
    match event {
        "navigation_start" => "导航开始",
        "navigation_settled" => "页面导航稳定",
        "navigation_observers_settled" => "导航与观察器稳定",
        "play_request" => "播放请求",
        "first_frame_or_ended" => "首帧或播放结束",
        "playback_target_or_ended" => "播放目标或播放结束",
        "download_start" => "下载开始",
        "byte_budget_or_complete" => "字节预算或下载完成",
        "ping_start" => "开始 Ping",
        "sample_budget_or_complete" => "样本预算或完成",
        _ => "其他",
    }
}

pub(crate) fn task_status_tone(value: TaskStatus) -> Tone {
    match value {
        TaskStatus::Queued => Tone::Neutral,
        TaskStatus::Running => Tone::Info,
        TaskStatus::Completed => Tone::Info,
        TaskStatus::Failed => Tone::Fail,
        TaskStatus::Cancelled => Tone::Warn,
    }
}

pub(crate) fn attempt_status_tone(value: AttemptStatus) -> Tone {
    match value {
        AttemptStatus::Running => Tone::Info,
        AttemptStatus::Completed => Tone::Info,
        AttemptStatus::Failed => Tone::Fail,
        AttemptStatus::Cancelled => Tone::Warn,
    }
}

pub(crate) fn sample_status_tone(value: SampleStatus) -> Tone {
    match value {
        SampleStatus::Observed => Tone::Ok,
        SampleStatus::Nullable => Tone::Neutral,
        SampleStatus::NotCollected => Tone::Neutral,
        SampleStatus::Unsupported => Tone::Warn,
        SampleStatus::CollectionFailed => Tone::Fail,
        SampleStatus::Blocked => Tone::Blocked,
    }
}

pub(crate) fn playback_tone(value: PlaybackState) -> Tone {
    match value {
        PlaybackState::Played => Tone::Ok,
        PlaybackState::Failed => Tone::Fail,
        PlaybackState::Blocked => Tone::Blocked,
        PlaybackState::NotStarted => Tone::Neutral,
    }
}

pub(crate) fn conclusion_tone(text: &str) -> Tone {
    if text.contains("未取得")
        || text.contains("采集失败")
        || text.contains("播放失败")
        || text.contains("执行失败")
    {
        Tone::Fail
    } else if text.contains("访问受限") {
        Tone::Blocked
    } else if text.contains("不完整")
        || text.contains("部分")
        || text.contains("未测得")
        || text.contains("不支持")
        || text.contains("未采集")
        || text.contains("无数据")
        || text.contains("未开始播放")
        || text.contains("已取消")
    {
        Tone::Warn
    } else if text.contains("完整") || text.starts_with("成功") || text.starts_with("播放成功")
    {
        Tone::Ok
    } else if text.contains("执行中") || text.starts_with("未开始：") {
        Tone::Info
    } else {
        Tone::Neutral
    }
}
