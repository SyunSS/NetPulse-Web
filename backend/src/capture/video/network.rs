use std::collections::HashMap;

use serde_json::Value;
use url::Url;

use crate::capture::browser::CdpEvent;

#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub(super) struct RedirectRecord {
    pub url: String,
    pub status: Option<u16>,
    pub encoded_data_length: Option<f64>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(super) struct RequestRecord {
    pub key: String,
    pub session_id: String,
    pub target_id: Option<String>,
    pub request_id: String,
    pub initial_url: Option<String>,
    pub url: Option<String>,
    pub method: Option<String>,
    pub resource_type: Option<String>,
    pub range: Option<String>,
    pub redirects: Vec<RedirectRecord>,
    pub status: Option<u16>,
    pub mime_type: Option<String>,
    pub content_type: Option<String>,
    pub response_url: Option<String>,
    pub from_disk_cache: bool,
    pub from_service_worker: bool,
    pub from_prefetch_cache: bool,
    pub served_from_cache: bool,
    pub data_bytes: u64,
    pub encoded_data_bytes: u64,
    pub final_encoded_data_length: Option<f64>,
    pub failed: bool,
    pub canceled: bool,
    pub error_text: Option<String>,
    pub blocked_reason: Option<String>,
    pub started_mono_ms: Option<f64>,
    pub first_byte_mono_ms: Option<f64>,
    pub last_byte_mono_ms: Option<f64>,
    pub finished_mono_ms: Option<f64>,
    pub failed_mono_ms: Option<f64>,
    pub started_wall_ms: Option<f64>,
    pub wall_offset_ms: Option<f64>,
}

impl RequestRecord {
    fn new(session_id: &str, request_id: &str, target_id: Option<&str>) -> Self {
        Self {
            key: format!("{session_id}|{request_id}"),
            session_id: session_id.to_string(),
            target_id: target_id.map(str::to_string),
            request_id: request_id.to_string(),
            initial_url: None,
            url: None,
            method: None,
            resource_type: None,
            range: None,
            redirects: Vec::new(),
            status: None,
            mime_type: None,
            content_type: None,
            response_url: None,
            from_disk_cache: false,
            from_service_worker: false,
            from_prefetch_cache: false,
            served_from_cache: false,
            data_bytes: 0,
            encoded_data_bytes: 0,
            final_encoded_data_length: None,
            failed: false,
            canceled: false,
            error_text: None,
            blocked_reason: None,
            started_mono_ms: None,
            first_byte_mono_ms: None,
            last_byte_mono_ms: None,
            finished_mono_ms: None,
            failed_mono_ms: None,
            started_wall_ms: None,
            wall_offset_ms: None,
        }
    }

    pub(super) fn urls(&self) -> Vec<String> {
        let mut urls = Vec::new();
        for value in [&self.initial_url, &self.url, &self.response_url] {
            if let Some(value) = value {
                if !urls.contains(value) {
                    urls.push(value.clone());
                }
            }
        }
        urls
    }

    pub(super) fn request_path(&self) -> String {
        for value in [&self.response_url, &self.url, &self.initial_url] {
            if let Some(value) = value {
                if let Ok(parsed) = Url::parse(value) {
                    return parsed.path().to_string();
                }
            }
        }
        String::new()
    }

    pub(super) fn scheme(&self) -> String {
        for value in [&self.initial_url, &self.url, &self.response_url] {
            if let Some(value) = value {
                if let Ok(parsed) = Url::parse(value) {
                    return parsed.scheme().to_string();
                }
            }
        }
        String::new()
    }

    pub(super) fn from_cache(&self) -> bool {
        self.from_disk_cache
            || self.from_service_worker
            || self.from_prefetch_cache
            || self.served_from_cache
    }

    pub(super) fn first_byte_wall_ms(&self) -> Option<f64> {
        self.first_byte_mono_ms.map(|first_byte| {
            self.started_wall_ms.unwrap_or(0.0)
                - self.started_mono_ms.unwrap_or(0.0)
                + first_byte
        })
    }

    pub(super) fn duration_ms(&self) -> Option<f64> {
        let start = self.started_mono_ms?;
        let end = self
            .finished_mono_ms
            .or(self.failed_mono_ms)
            .or(self.last_byte_mono_ms)
            .or(self.first_byte_mono_ms)?;
        Some((end - start).max(0.0))
    }
}

#[derive(Debug, Default)]
pub(super) struct NetworkLedger {
    requests: HashMap<String, RequestRecord>,
}

impl NetworkLedger {
    pub(super) fn handle(&mut self, event: &CdpEvent) {
        let Some(session_id) = event.session_id.as_deref() else {
            return;
        };
        let Some(params) = event.params.as_object() else {
            return;
        };
        let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
            return;
        };
        let timestamp = params
            .get("timestamp")
            .and_then(Value::as_f64)
            .map(|seconds| seconds * 1000.0);
        match event.method.as_str() {
            "Network.requestWillBeSent" => {
                let record = self.ensure(session_id, request_id, event.target_id.as_deref());
                if let Some(redirect) = params.get("redirectResponse") {
                    record.redirects.push(RedirectRecord {
                        url: redirect
                            .get("url")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        status: redirect
                            .get("status")
                            .and_then(Value::as_u64)
                            .map(|status| status as u16),
                        encoded_data_length: redirect.get("encodedDataLength").and_then(Value::as_f64),
                    });
                    record.data_bytes = 0;
                    record.encoded_data_bytes = 0;
                    record.first_byte_mono_ms = None;
                    record.last_byte_mono_ms = None;
                    record.status = None;
                    record.mime_type = None;
                    record.content_type = None;
                    record.response_url = None;
                    record.final_encoded_data_length = None;
                    record.finished_mono_ms = None;
                    record.failed = false;
                    record.canceled = false;
                    record.error_text = None;
                }
                let request = params.get("request");
                let url = request
                    .and_then(|value| value.get("url"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                if record.initial_url.is_none() {
                    record.initial_url = url.clone();
                }
                if url.is_some() {
                    record.url = url;
                }
                record.method = request
                    .and_then(|value| value.get("method"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or(record.method.take());
                record.resource_type = params
                    .get("type")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or(record.resource_type.take());
                record.range = request
                    .and_then(|value| value.get("headers"))
                    .and_then(|headers| headers.as_object())
                    .and_then(|headers| {
                        headers
                            .iter()
                            .find(|(name, _)| name.eq_ignore_ascii_case("range"))
                            .and_then(|(_, value)| value.as_str())
                            .map(str::to_string)
                    });
                if record.started_mono_ms.is_none() {
                    record.started_mono_ms = timestamp;
                }
                if record.started_wall_ms.is_none() {
                    record.started_wall_ms =
                        params.get("wallTime").and_then(Value::as_f64).map(|t| t * 1000.0);
                }
                if record.wall_offset_ms.is_none() {
                    if let (Some(wall), Some(mono)) = (record.started_wall_ms, record.started_mono_ms)
                    {
                        record.wall_offset_ms = Some(wall - mono);
                    }
                }
            }
            "Network.responseReceived" => {
                let record = self.ensure(session_id, request_id, event.target_id.as_deref());
                let Some(response) = params.get("response") else {
                    return;
                };
                record.status = response
                    .get("status")
                    .and_then(Value::as_u64)
                    .map(|status| status as u16);
                record.mime_type = response
                    .get("mimeType")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                record.content_type = response
                    .get("headers")
                    .and_then(|headers| headers.as_object())
                    .and_then(|headers| {
                        headers
                            .iter()
                            .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
                            .and_then(|(_, value)| value.as_str())
                            .map(str::to_string)
                    });
                record.response_url = response
                    .get("url")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or(record.url.clone());
                record.from_disk_cache = response
                    .get("fromDiskCache")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                record.from_service_worker = response
                    .get("fromServiceWorker")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                record.from_prefetch_cache = response
                    .get("fromPrefetchCache")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
            }
            "Network.dataReceived" => {
                let record = self.ensure(session_id, request_id, event.target_id.as_deref());
                let data_length = params
                    .get("dataLength")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let encoded_length = params
                    .get("encodedDataLength")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                record.data_bytes += data_length;
                record.encoded_data_bytes += encoded_length;
                if record.first_byte_mono_ms.is_none() {
                    record.first_byte_mono_ms = timestamp;
                }
                record.last_byte_mono_ms = timestamp.or(record.last_byte_mono_ms);
            }
            "Network.loadingFinished" => {
                let record = self.ensure(session_id, request_id, event.target_id.as_deref());
                // 大响应经 Blob 读取时 dataReceived 可能只给出 encodedDataLength，结束时补一次。
                if record.data_bytes == 0 && record.encoded_data_bytes > 0 {
                    record.data_bytes = record.encoded_data_bytes;
                }
                record.final_encoded_data_length =
                    params.get("encodedDataLength").and_then(Value::as_f64);
                record.finished_mono_ms = timestamp;
            }
            "Network.loadingFailed" => {
                let record = self.ensure(session_id, request_id, event.target_id.as_deref());
                record.failed = true;
                record.canceled = params
                    .get("canceled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                record.error_text = params
                    .get("errorText")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                record.blocked_reason = params
                    .get("blockedReason")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                record.failed_mono_ms = timestamp;
            }
            "Network.requestServedFromCache" => {
                let record = self.ensure(session_id, request_id, event.target_id.as_deref());
                record.served_from_cache = true;
            }
            _ => {}
        }
    }

    fn ensure(&mut self, session_id: &str, request_id: &str, target_id: Option<&str>) -> &mut RequestRecord {
        let key = format!("{session_id}|{request_id}");
        self.requests
            .entry(key)
            .or_insert_with(|| RequestRecord::new(session_id, request_id, target_id))
    }

    pub(super) fn records(&self) -> Vec<RequestRecord> {
        let mut records: Vec<RequestRecord> = self.requests.values().cloned().collect();
        records.sort_by(|left, right| {
            left.started_wall_ms
                .unwrap_or(0.0)
                .total_cmp(&right.started_wall_ms.unwrap_or(0.0))
                .then_with(|| left.key.cmp(&right.key))
        });
        records
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RequestClass {
    MediaPayload,
    Manifest,
    BlobLocal,
    License,
    NonMedia,
    Unknown,
}

impl RequestClass {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::MediaPayload => "media_payload",
            Self::Manifest => "manifest",
            Self::BlobLocal => "blob_local",
            Self::License => "license",
            Self::NonMedia => "non_media",
            Self::Unknown => "unknown",
        }
    }
}

pub(super) fn classify(record: &RequestRecord, mse_urls: &[String]) -> (RequestClass, Option<&'static str>) {
    if record.scheme() == "blob" {
        return (RequestClass::BlobLocal, Some("blob_scheme"));
    }
    let path = record.request_path();
    let lower_path = path.to_ascii_lowercase();
    let mime = record
        .mime_type
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let resource_type = record.resource_type.as_deref().unwrap_or_default();
    if lower_path.ends_with(".m3u8")
        || lower_path.ends_with(".mpd")
        || mime.contains("mpegurl")
        || mime.contains("dash+xml")
    {
        return (RequestClass::Manifest, Some("manifest"));
    }
    if lower_path.contains("license")
        || lower_path.contains("widevine")
        || lower_path.contains("playready")
        || lower_path.contains("fairplay")
        || lower_path.contains("clearkey")
    {
        return (RequestClass::License, Some("license_endpoint"));
    }
    let media_extension = [".mp4", ".webm", ".m4s", ".ts", ".flv", ".ogg", ".mov"]
        .iter()
        .any(|extension| lower_path.ends_with(extension));
    let mse_match = record
        .urls()
        .iter()
        .any(|url| mse_urls.iter().any(|candidate| candidate == url));
    if mime.starts_with("video/") || resource_type == "Media" || media_extension || mse_match {
        return (RequestClass::MediaPayload, None);
    }
    let static_type = matches!(
        resource_type,
        "Document" | "Stylesheet" | "Script" | "Image" | "Font" | "Manifest" | "TextTrack" | "Ping" | "CSPViolationReport"
    );
    if static_type || mime.starts_with("text/html") || lower_path == "/favicon.ico" {
        return (RequestClass::NonMedia, Some("document_or_asset"));
    }
    (RequestClass::Unknown, Some("unclassified"))
}

pub(super) fn normalize_url(base: &str, value: &str) -> Option<String> {
    if value.is_empty() {
        return None;
    }
    match Url::parse(value) {
        Ok(parsed) => Some(parsed.to_string()),
        Err(_) => Url::parse(base).ok().and_then(|base| base.join(value).ok()).map(|url| url.to_string()),
    }
}
