use std::collections::HashSet;

use rust_xlsxwriter::{Color, Format, FormatBorder, FormatUnderline, Workbook, Worksheet};

use super::ExportError;
use crate::measurement::model::{
    ArtifactKind, ArtifactVisibility, Attempt, AttemptStatus, Item, ResultSet, SampleStatus,
    TaskStatus, TaskType, Validity,
};

const HEADER_BACKGROUND: u32 = 0x4472C4;
const OK_COLOR: u32 = 0x008000;
const ERROR_COLOR: u32 = 0xFF0000;
const LINK_COLOR: u32 = 0x0563C1;

struct RowFormats {
    header: Format,
    ok: Format,
    error: Format,
    url: Format,
}

impl RowFormats {
    fn new() -> Self {
        let border = Format::new().set_border(FormatBorder::Thin);
        Self {
            header: Format::new()
                .set_bold()
                .set_font_color(Color::White)
                .set_background_color(Color::RGB(HEADER_BACKGROUND))
                .set_border(FormatBorder::Thin)
                .set_text_wrap(),
            ok: border.clone().set_font_color(Color::RGB(OK_COLOR)),
            error: border.set_font_color(Color::RGB(ERROR_COLOR)),
            url: Format::new()
                .set_border(FormatBorder::Thin)
                .set_font_color(Color::RGB(LINK_COLOR))
                .set_underline(FormatUnderline::Single),
        }
    }

    fn data(&self, success: bool) -> &Format {
        if success {
            &self.ok
        } else {
            &self.error
        }
    }
}

struct Resources {
    count: usize,
    total_bytes: u64,
    html_bytes: u64,
    css_bytes: u64,
    js_bytes: u64,
    image_bytes: u64,
    font_bytes: u64,
}

pub(crate) fn export_legacy_xlsx(result: &ResultSet) -> Result<Vec<u8>, ExportError> {
    let mut workbook = Workbook::new();
    let formats = RowFormats::new();
    match result.scope.as_str() {
        "task" if result.tasks.len() == 1 => {
            let task_result = &result.tasks[0];
            let sheet = workbook.add_worksheet();
            match task_result.task.task_type {
                TaskType::Website => write_website(sheet, &task_result.items, &formats)?,
                TaskType::Video => write_video(sheet, &task_result.items, &formats)?,
                TaskType::Download => write_download(sheet, &task_result.items, &formats)?,
                TaskType::Ping => write_ping(sheet, &task_result.items, &formats)?,
            }
        }
        "run" => write_run(&mut workbook, result, &formats)?,
        _ => return Err(ExportError::LegacyScopeUnsupported),
    }
    Ok(workbook.save_to_buffer()?)
}

fn latest_attempt(item: &Item) -> Option<&Attempt> {
    item.latest_attempt_id
        .as_deref()
        .and_then(|id| {
            item.attempts
                .iter()
                .find(|attempt| attempt.attempt_id == id)
        })
        .or_else(|| item.attempts.iter().max_by_key(|attempt| attempt.sequence))
}

fn observed(attempt: Option<&Attempt>, metric_id: &str) -> Option<f64> {
    attempt?.samples.iter().find_map(|sample| {
        (sample.metric_id == metric_id && sample.status == SampleStatus::Observed)
            .then_some(sample.value)
            .flatten()
    })
}

fn failure_message(attempt: Option<&Attempt>) -> String {
    let Some(attempt) = attempt else {
        return "尚未执行".to_string();
    };
    if let Some(error) = &attempt.error {
        return error.message.clone();
    }
    if attempt.status != AttemptStatus::Completed {
        if let Some(message) = attempt.samples.iter().find_map(|sample| {
            (sample.status != SampleStatus::Observed)
                .then(|| sample.reason.as_ref())
                .flatten()
                .and_then(|reason| reason.message.clone())
                .filter(|message| !message.is_empty())
        }) {
            return message;
        }
        return match attempt.status {
            AttemptStatus::Running => "正在执行".to_string(),
            AttemptStatus::Failed => "执行失败".to_string(),
            AttemptStatus::Cancelled => "执行已取消".to_string(),
            AttemptStatus::Completed => String::new(),
        };
    }
    attempt
        .samples
        .iter()
        .find_map(|sample| {
            matches!(
                sample.status,
                SampleStatus::Blocked | SampleStatus::CollectionFailed
            )
            .then(|| sample.reason.as_ref())
            .flatten()
            .and_then(|reason| reason.message.clone())
            .filter(|message| !message.is_empty())
        })
        .unwrap_or_default()
}

fn access_succeeded(attempt: Option<&Attempt>) -> bool {
    attempt.is_some_and(|attempt| {
        attempt.status == AttemptStatus::Completed
            && attempt.validity == Validity::Valid
            && attempt.error.is_none()
            && !attempt
                .samples
                .iter()
                .any(|sample| sample.status == SampleStatus::CollectionFailed)
    })
}

fn resource_totals(attempt: &Attempt) -> Option<Resources> {
    let mut seen = HashSet::new();
    let mut totals = Resources {
        count: 0,
        total_bytes: 0,
        html_bytes: 0,
        css_bytes: 0,
        js_bytes: 0,
        image_bytes: 0,
        font_bytes: 0,
    };
    for artifact in &attempt.artifacts {
        let Some(requests) = &artifact.requests else {
            continue;
        };
        for request in requests {
            if !seen.insert(request.request_id.as_str()) {
                continue;
            }
            totals.count += 1;
            let bytes = request.bytes.unwrap_or(0);
            totals.total_bytes = totals.total_bytes.saturating_add(bytes);
            match request.resource_type.as_str() {
                "Document" => totals.html_bytes = totals.html_bytes.saturating_add(bytes),
                "Stylesheet" => totals.css_bytes = totals.css_bytes.saturating_add(bytes),
                "Script" => totals.js_bytes = totals.js_bytes.saturating_add(bytes),
                "Image" => totals.image_bytes = totals.image_bytes.saturating_add(bytes),
                "Font" => totals.font_bytes = totals.font_bytes.saturating_add(bytes),
                _ => {}
            }
        }
    }
    (totals.count > 0).then_some(totals)
}

fn screenshot_path(attempt: Option<&Attempt>) -> Option<&str> {
    attempt?.artifacts.iter().find_map(|artifact| {
        (artifact.kind == ArtifactKind::Screenshot
            && artifact.visibility == ArtifactVisibility::User)
            .then_some(artifact.storage_key.as_deref())
            .flatten()
    })
}

fn write_headers(
    sheet: &mut Worksheet,
    headers: &[&str],
    formats: &RowFormats,
) -> Result<(), ExportError> {
    for (column, header) in headers.iter().enumerate() {
        sheet.write_string_with_format(0, column as u16, *header, &formats.header)?;
    }
    sheet.set_freeze_panes(1, 0)?;
    Ok(())
}

fn write_text(
    sheet: &mut Worksheet,
    row: u32,
    column: u16,
    value: Option<&str>,
    format: &Format,
) -> Result<(), ExportError> {
    sheet.write_string_with_format(row, column, value.unwrap_or("-"), format)?;
    Ok(())
}

fn write_number(
    sheet: &mut Worksheet,
    row: u32,
    column: u16,
    value: Option<f64>,
    format: &Format,
) -> Result<(), ExportError> {
    if let Some(value) = value.filter(|value| value.is_finite()) {
        sheet.write_number_with_format(row, column, value, format)?;
    } else {
        sheet.write_string_with_format(row, column, "-", format)?;
    }
    Ok(())
}

fn write_percent(
    sheet: &mut Worksheet,
    row: u32,
    column: u16,
    passed: bool,
    format: &Format,
) -> Result<(), ExportError> {
    sheet.write_string_with_format(row, column, if passed { "100" } else { "0" }, format)?;
    Ok(())
}

fn write_website(
    sheet: &mut Worksheet,
    items: &[Item],
    formats: &RowFormats,
) -> Result<(), ExportError> {
    let headers = [
        "序号",
        "URL",
        "DNS解析时延(ms)",
        "DNS解析成功率(%)",
        "TCP连接时延(ms)",
        "访问成功率(%)",
        "首包时延(ms)",
        "首屏时延(ms)",
        "首页时延(ms)",
        "最大内容绘制(ms)",
        "总请求",
        "总大小(KB)",
        "HTML(KB)",
        "CSS(KB)",
        "JS(KB)",
        "图片(KB)",
        "字体(KB)",
    ];
    write_headers(sheet, &headers, formats)?;
    for (column, width) in [
        (0, 7.0),
        (1, 48.0),
        (2, 18.0),
        (3, 18.0),
        (4, 18.0),
        (5, 16.0),
        (6, 16.0),
        (7, 16.0),
        (8, 16.0),
        (9, 20.0),
        (10, 11.0),
        (11, 14.0),
        (12, 12.0),
        (13, 12.0),
        (14, 12.0),
        (15, 12.0),
        (16, 12.0),
    ] {
        sheet.set_column_width(column, width)?;
    }
    for (index, item) in items.iter().enumerate() {
        let row = (index + 1) as u32;
        let attempt = latest_attempt(item);
        let success = access_succeeded(attempt);
        let format = formats.data(success);
        sheet.write_number_with_format(row, 0, index as f64 + 1.0, format)?;
        sheet.write_string_with_format(row, 1, &item.target, &formats.url)?;
        write_number(sheet, row, 2, observed(attempt, "website.dns_ms"), format)?;
        write_percent(
            sheet,
            row,
            3,
            observed(attempt, "website.dns_ms").is_some(),
            format,
        )?;
        write_number(sheet, row, 4, observed(attempt, "website.tcp_ms"), format)?;
        write_percent(sheet, row, 5, success, format)?;
        write_number(sheet, row, 6, observed(attempt, "website.ttfb_ms"), format)?;
        write_number(sheet, row, 7, observed(attempt, "website.fcp_ms"), format)?;
        write_number(sheet, row, 8, observed(attempt, "website.load_ms"), format)?;
        write_number(sheet, row, 9, observed(attempt, "website.lcp_ms"), format)?;
        let resources = attempt.and_then(resource_totals);
        let total_requests = resources
            .as_ref()
            .map(|resources| resources.count as f64)
            .or_else(|| observed(attempt, "website.resource_count"));
        write_number(sheet, row, 10, total_requests, format)?;
        let main_bytes = observed(attempt, "website.transfer_bytes");
        let (total_kb, html_kb, css_kb, js_kb, image_kb, font_kb) = match resources {
            Some(resources) => (
                Some(resources.total_bytes as f64 / 1024.0),
                Some(resources.html_bytes as f64 / 1024.0),
                Some(resources.css_bytes as f64 / 1024.0),
                Some(resources.js_bytes as f64 / 1024.0),
                Some(resources.image_bytes as f64 / 1024.0),
                Some(resources.font_bytes as f64 / 1024.0),
            ),
            None => (
                main_bytes.map(|bytes| bytes / 1024.0),
                main_bytes.map(|bytes| bytes / 1024.0),
                None,
                None,
                None,
                None,
            ),
        };
        for (column, value) in [
            (11, total_kb),
            (12, html_kb),
            (13, css_kb),
            (14, js_kb),
            (15, image_kb),
            (16, font_kb),
        ] {
            write_number(sheet, row, column, value, format)?;
        }
    }
    Ok(())
}

fn write_video(
    sheet: &mut Worksheet,
    items: &[Item],
    formats: &RowFormats,
) -> Result<(), ExportError> {
    let headers = [
        "序号",
        "URL",
        "平台",
        "首帧时延(ms)",
        "缓冲次数",
        "缓冲总时长(ms)",
        "播放成功",
        "下载速率(KB/s)",
        "视频大小(B)",
        "视频时长(ms)",
        "丢帧数",
        "解码帧数",
        "页面标题",
        "截图路径",
        "错误",
    ];
    write_headers(sheet, &headers, formats)?;
    for column in 0..headers.len() as u16 {
        sheet.set_column_width(column, 14.0)?;
    }
    sheet.set_column_width(1, 36.0)?;
    sheet.set_column_width(14, 28.0)?;
    for (index, item) in items.iter().enumerate() {
        let row = (index + 1) as u32;
        let attempt = latest_attempt(item);
        let success = attempt
            .and_then(|attempt| attempt.playback.as_ref())
            .is_some_and(|playback| playback.play_success);
        let format = formats.data(success);
        sheet.write_number_with_format(row, 0, index as f64 + 1.0, format)?;
        sheet.write_string_with_format(row, 1, &item.target, format)?;
        write_text(
            sheet,
            row,
            2,
            item.platform.as_deref().or(Some("通用")),
            format,
        )?;
        write_number(sheet, row, 3, observed(attempt, "video.startup_ms"), format)?;
        write_number(
            sheet,
            row,
            4,
            observed(attempt, "video.rebuffer_count"),
            format,
        )?;
        write_number(
            sheet,
            row,
            5,
            observed(attempt, "video.rebuffer_ms"),
            format,
        )?;
        sheet.write_string_with_format(row, 6, if success { "成功" } else { "失败" }, format)?;
        write_number(
            sheet,
            row,
            7,
            observed(attempt, "video.download_rate_bytes_per_second").map(|rate| rate / 1024.0),
            format,
        )?;
        write_number(
            sheet,
            row,
            8,
            observed(attempt, "video.media_payload_bytes"),
            format,
        )?;
        write_number(
            sheet,
            row,
            9,
            observed(attempt, "video.duration_ms"),
            format,
        )?;
        write_number(
            sheet,
            row,
            10,
            observed(attempt, "video.dropped_frames"),
            format,
        )?;
        write_number(
            sheet,
            row,
            11,
            observed(attempt, "video.decoded_frames"),
            format,
        )?;
        write_text(sheet, row, 12, None, format)?;
        write_text(sheet, row, 13, screenshot_path(attempt), format)?;
        sheet.write_string_with_format(row, 14, failure_message(attempt), format)?;
    }
    Ok(())
}

fn write_download(
    sheet: &mut Worksheet,
    items: &[Item],
    formats: &RowFormats,
) -> Result<(), ExportError> {
    let headers = [
        "序号",
        "URL",
        "文件DNS时延(ms)",
        "DNS解析成功率(%)",
        "文件TCP连接时延(ms)",
        "文件下载速率(Mbps)",
        "文件下载成功率(%)",
    ];
    write_headers(sheet, &headers, formats)?;
    for column in 0..headers.len() as u16 {
        sheet.set_column_width(column, 18.0)?;
    }
    for (index, item) in items.iter().enumerate() {
        let row = (index + 1) as u32;
        let attempt = latest_attempt(item);
        let success = access_succeeded(attempt);
        let format = formats.data(success);
        sheet.write_number_with_format(row, 0, index as f64 + 1.0, format)?;
        sheet.write_string_with_format(row, 1, &item.target, format)?;
        write_number(sheet, row, 2, observed(attempt, "download.dns_ms"), format)?;
        write_percent(
            sheet,
            row,
            3,
            observed(attempt, "download.dns_ms").is_some(),
            format,
        )?;
        write_number(sheet, row, 4, observed(attempt, "download.tcp_ms"), format)?;
        write_number(
            sheet,
            row,
            5,
            observed(attempt, "download.rate_bytes_per_second")
                .map(|rate| rate * 8.0 / 1_000_000.0),
            format,
        )?;
        write_percent(sheet, row, 6, success, format)?;
    }
    Ok(())
}

fn write_ping(
    sheet: &mut Worksheet,
    items: &[Item],
    formats: &RowFormats,
) -> Result<(), ExportError> {
    let headers = [
        "序号",
        "目标主机",
        "平均时延(ms)",
        "丢包率(%)",
        "抖动(ms)",
        "成功率(%)",
        "错误",
    ];
    write_headers(sheet, &headers, formats)?;
    for column in 0..headers.len() as u16 {
        sheet.set_column_width(column, 18.0)?;
    }
    for (index, item) in items.iter().enumerate() {
        let row = (index + 1) as u32;
        let attempt = latest_attempt(item);
        let loss = observed(attempt, "ping.packet_loss_ratio");
        let success = access_succeeded(attempt) && loss.is_some_and(|ratio| ratio < 1.0);
        let format = formats.data(success);
        sheet.write_number_with_format(row, 0, index as f64 + 1.0, format)?;
        sheet.write_string_with_format(row, 1, &item.target, format)?;
        write_number(sheet, row, 2, observed(attempt, "ping.rtt_mean_ms"), format)?;
        write_number(sheet, row, 3, loss.map(|ratio| ratio * 100.0), format)?;
        write_number(
            sheet,
            row,
            4,
            observed(attempt, "ping.rtt_jitter_ms"),
            format,
        )?;
        write_percent(sheet, row, 5, success, format)?;
        let message = failure_message(attempt);
        sheet.write_string_with_format(
            row,
            6,
            if message.is_empty() && !success {
                "未获得有效响应"
            } else {
                &message
            },
            format,
        )?;
    }
    Ok(())
}

fn write_run(
    workbook: &mut Workbook,
    result: &ResultSet,
    formats: &RowFormats,
) -> Result<(), ExportError> {
    let summary = workbook.add_worksheet();
    summary.set_name("任务概览")?;
    write_headers(summary, &["任务ID", "任务类型", "状态", "URL"], formats)?;
    for column in 0..4u16 {
        summary.set_column_width(column, 22.0)?;
    }
    for (index, task_result) in result.tasks.iter().enumerate() {
        let row = (index + 1) as u32;
        let task = &task_result.task;
        let format = if task.status == TaskStatus::Failed {
            formats.data(false)
        } else {
            formats.data(true)
        };
        let type_label = match task.task_type {
            TaskType::Website => "网站测试",
            TaskType::Video => "视频测试",
            TaskType::Download => "下载测试",
            TaskType::Ping => "Ping测试",
        };
        let url = task_result
            .items
            .first()
            .map_or("-", |item| item.target.as_str());
        summary.write_string_with_format(row, 0, &task.task_id, format)?;
        summary.write_string_with_format(row, 1, type_label, format)?;
        summary.write_string_with_format(row, 2, task_status_text(task.status), format)?;
        summary.write_string_with_format(row, 3, url, &formats.url)?;
    }
    write_run_website(workbook, result, formats)?;
    write_run_video(workbook, result, formats)?;
    write_run_download(workbook, result, formats)?;
    write_run_ping(workbook, result, formats)?;
    Ok(())
}

fn task_status_text(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Queued => "queued",
        TaskStatus::Running => "running",
        TaskStatus::Completed => "completed",
        TaskStatus::Failed => "failed",
        TaskStatus::Cancelled => "cancelled",
    }
}

fn items_for_type<'a>(result: &'a ResultSet, task_type: TaskType) -> Vec<&'a Item> {
    result
        .tasks
        .iter()
        .filter(|task_result| task_result.task.task_type == task_type)
        .flat_map(|task_result| task_result.items.iter())
        .collect()
}

fn write_run_website(
    workbook: &mut Workbook,
    result: &ResultSet,
    formats: &RowFormats,
) -> Result<(), ExportError> {
    let items = items_for_type(result, TaskType::Website);
    if items.is_empty() {
        return Ok(());
    }
    let sheet = workbook.add_worksheet();
    sheet.set_name("网站测试")?;
    let headers = [
        "URL",
        "DNS解析时延(ms)",
        "DNS解析成功率(%)",
        "TCP连接时延(ms)",
        "访问成功率(%)",
        "首包时延(ms)",
        "首屏时延(ms)",
        "首页时延(ms)",
        "最大内容绘制(ms)",
        "总请求",
        "总大小(KB)",
        "HTML(KB)",
        "CSS(KB)",
        "JS(KB)",
        "图片(KB)",
        "字体(KB)",
    ];
    write_headers(sheet, &headers, formats)?;
    for column in 0..headers.len() as u16 {
        sheet.set_column_width(column, 14.0)?;
    }
    for (index, item) in items.iter().enumerate() {
        let row = (index + 1) as u32;
        let attempt = latest_attempt(item);
        let success = access_succeeded(attempt);
        let format = formats.data(success);
        sheet.write_string_with_format(row, 0, &item.target, &formats.url)?;
        write_number(sheet, row, 1, observed(attempt, "website.dns_ms"), format)?;
        write_percent(
            sheet,
            row,
            2,
            observed(attempt, "website.dns_ms").is_some(),
            format,
        )?;
        write_number(sheet, row, 3, observed(attempt, "website.tcp_ms"), format)?;
        write_percent(sheet, row, 4, success, format)?;
        write_number(sheet, row, 5, observed(attempt, "website.ttfb_ms"), format)?;
        write_number(sheet, row, 6, observed(attempt, "website.fcp_ms"), format)?;
        write_number(sheet, row, 7, observed(attempt, "website.load_ms"), format)?;
        write_number(sheet, row, 8, observed(attempt, "website.lcp_ms"), format)?;
        let resources = attempt.and_then(resource_totals);
        let total_requests = resources
            .as_ref()
            .map(|resources| resources.count as f64)
            .or_else(|| observed(attempt, "website.resource_count"));
        write_number(sheet, row, 9, total_requests, format)?;
        let main_bytes = observed(attempt, "website.transfer_bytes");
        let (total_kb, html_kb, css_kb, js_kb, image_kb, font_kb) = match resources {
            Some(resources) => (
                Some(resources.total_bytes as f64 / 1024.0),
                Some(resources.html_bytes as f64 / 1024.0),
                Some(resources.css_bytes as f64 / 1024.0),
                Some(resources.js_bytes as f64 / 1024.0),
                Some(resources.image_bytes as f64 / 1024.0),
                Some(resources.font_bytes as f64 / 1024.0),
            ),
            None => (
                main_bytes.map(|bytes| bytes / 1024.0),
                main_bytes.map(|bytes| bytes / 1024.0),
                None,
                None,
                None,
                None,
            ),
        };
        for (column, value) in [
            (10, total_kb),
            (11, html_kb),
            (12, css_kb),
            (13, js_kb),
            (14, image_kb),
            (15, font_kb),
        ] {
            write_number(sheet, row, column, value, format)?;
        }
    }
    Ok(())
}

fn write_run_video(
    workbook: &mut Workbook,
    result: &ResultSet,
    formats: &RowFormats,
) -> Result<(), ExportError> {
    let items = items_for_type(result, TaskType::Video);
    if items.is_empty() {
        return Ok(());
    }
    let sheet = workbook.add_worksheet();
    sheet.set_name("视频测试")?;
    let headers = [
        "URL",
        "平台",
        "DNS(ms)",
        "DNS成功率(%)",
        "TCP(ms)",
        "HTTP响应(ms)",
        "首帧时延(ms)",
        "缓冲次数",
        "缓冲总时长(ms)",
        "缓冲率(%)",
        "下载速率(KB/s)",
        "视频大小(B)",
        "视频时长(ms)",
        "丢帧数",
        "解码帧数",
        "页面标题",
        "错误",
    ];
    write_headers(sheet, &headers, formats)?;
    for column in 0..headers.len() as u16 {
        sheet.set_column_width(column, 16.0)?;
    }
    for (index, item) in items.iter().enumerate() {
        let row = (index + 1) as u32;
        let attempt = latest_attempt(item);
        let success = attempt
            .and_then(|attempt| attempt.playback.as_ref())
            .is_some_and(|playback| playback.play_success);
        let format = formats.data(success);
        sheet.write_string_with_format(row, 0, &item.target, &formats.url)?;
        write_text(
            sheet,
            row,
            1,
            item.platform.as_deref().or(Some("通用")),
            format,
        )?;
        write_number(sheet, row, 2, observed(attempt, "video.dns_ms"), format)?;
        write_percent(
            sheet,
            row,
            3,
            observed(attempt, "video.dns_ms").is_some(),
            format,
        )?;
        write_number(sheet, row, 4, observed(attempt, "video.tcp_ms"), format)?;
        write_number(sheet, row, 5, None, format)?;
        write_number(sheet, row, 6, observed(attempt, "video.startup_ms"), format)?;
        write_number(
            sheet,
            row,
            7,
            observed(attempt, "video.rebuffer_count"),
            format,
        )?;
        write_number(
            sheet,
            row,
            8,
            observed(attempt, "video.rebuffer_ms"),
            format,
        )?;
        write_number(
            sheet,
            row,
            9,
            observed(attempt, "video.rebuffer_ratio").map(|ratio| ratio * 100.0),
            format,
        )?;
        write_number(
            sheet,
            row,
            10,
            observed(attempt, "video.download_rate_bytes_per_second").map(|rate| rate / 1024.0),
            format,
        )?;
        write_number(
            sheet,
            row,
            11,
            observed(attempt, "video.media_payload_bytes"),
            format,
        )?;
        write_number(
            sheet,
            row,
            12,
            observed(attempt, "video.duration_ms"),
            format,
        )?;
        write_number(
            sheet,
            row,
            13,
            observed(attempt, "video.dropped_frames"),
            format,
        )?;
        write_number(
            sheet,
            row,
            14,
            observed(attempt, "video.decoded_frames"),
            format,
        )?;
        write_text(sheet, row, 15, None, format)?;
        sheet.write_string_with_format(row, 16, failure_message(attempt), format)?;
    }
    Ok(())
}

fn write_run_download(
    workbook: &mut Workbook,
    result: &ResultSet,
    formats: &RowFormats,
) -> Result<(), ExportError> {
    let items = items_for_type(result, TaskType::Download);
    if items.is_empty() {
        return Ok(());
    }
    let sheet = workbook.add_worksheet();
    sheet.set_name("下载测试")?;
    let headers = [
        "URL",
        "文件DNS时延(ms)",
        "DNS解析成功率(%)",
        "文件TCP连接时延(ms)",
        "文件下载速率(Mbps)",
        "文件下载成功率(%)",
    ];
    write_headers(sheet, &headers, formats)?;
    for column in 0..headers.len() as u16 {
        sheet.set_column_width(column, 18.0)?;
    }
    for (index, item) in items.iter().enumerate() {
        let row = (index + 1) as u32;
        let attempt = latest_attempt(item);
        let success = access_succeeded(attempt);
        let format = formats.data(success);
        sheet.write_string_with_format(row, 0, &item.target, &formats.url)?;
        write_number(sheet, row, 1, observed(attempt, "download.dns_ms"), format)?;
        write_percent(
            sheet,
            row,
            2,
            observed(attempt, "download.dns_ms").is_some(),
            format,
        )?;
        write_number(sheet, row, 3, observed(attempt, "download.tcp_ms"), format)?;
        write_number(
            sheet,
            row,
            4,
            observed(attempt, "download.rate_bytes_per_second")
                .map(|rate| rate * 8.0 / 1_000_000.0),
            format,
        )?;
        write_percent(sheet, row, 5, success, format)?;
    }
    Ok(())
}

fn write_run_ping(
    workbook: &mut Workbook,
    result: &ResultSet,
    formats: &RowFormats,
) -> Result<(), ExportError> {
    let items = items_for_type(result, TaskType::Ping);
    if items.is_empty() {
        return Ok(());
    }
    let sheet = workbook.add_worksheet();
    sheet.set_name("Ping测试")?;
    let headers = [
        "目标主机",
        "平均时延(ms)",
        "丢包率(%)",
        "抖动(ms)",
        "结果",
        "错误",
    ];
    write_headers(sheet, &headers, formats)?;
    for column in 0..headers.len() as u16 {
        sheet.set_column_width(column, 18.0)?;
    }
    for (index, item) in items.iter().enumerate() {
        let row = (index + 1) as u32;
        let attempt = latest_attempt(item);
        let loss = observed(attempt, "ping.packet_loss_ratio");
        let success = access_succeeded(attempt) && loss.is_some_and(|ratio| ratio < 1.0);
        let format = formats.data(success);
        sheet.write_string_with_format(row, 0, &item.target, &formats.url)?;
        write_number(sheet, row, 1, observed(attempt, "ping.rtt_mean_ms"), format)?;
        write_number(sheet, row, 2, loss.map(|ratio| ratio * 100.0), format)?;
        write_number(
            sheet,
            row,
            3,
            observed(attempt, "ping.rtt_jitter_ms"),
            format,
        )?;
        sheet.write_string_with_format(row, 4, if success { "成功" } else { "失败" }, format)?;
        let message = failure_message(attempt);
        sheet.write_string_with_format(
            row,
            5,
            if message.is_empty() && !success {
                "未获得有效响应"
            } else {
                &message
            },
            format,
        )?;
    }
    Ok(())
}
