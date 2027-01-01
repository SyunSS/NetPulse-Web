use std::collections::HashMap;

use crate::measurement::model::{
    InvalidReason, PlaybackState, StartupEvidence,
};

use super::container::{self, RequestEvidence, VariantMatch};
use super::network::{normalize_url, RequestClass, RequestRecord};
use super::report::{ProbeDoc, ProbeElement, ProbeReport};

#[derive(Debug, Clone)]
pub(super) struct ReportEnvelope {
    pub report: ProbeReport,
    pub session_id: String,
    pub target_id: Option<String>,
    pub frame_id: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct ElementView<'a> {
    pub key: String,
    pub element: &'a ProbeElement,
    pub doc: &'a ProbeDoc,
    pub report: &'a ProbeReport,
}

#[derive(Debug, Clone)]
pub(super) struct RankedElement {
    pub key: String,
    pub label: Option<String>,
    pub score: f64,
}

#[derive(Debug, Clone)]
pub(super) struct ExcludedElement {
    pub key: String,
    pub label: Option<String>,
    pub reason: &'static str,
}

#[derive(Debug, Clone)]
pub(super) struct SelectionSummary {
    pub primary_key: Option<String>,
    pub primary_label: Option<String>,
    pub ranked: Vec<RankedElement>,
    pub excluded: Vec<ExcludedElement>,
    pub no_evidence: Vec<ExcludedElement>,
    pub ambiguous: bool,
    pub confirmed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AttributionMethod {
    DirectUrl,
    MseFetchHook,
    BlobDownloadTotal,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Confidence {
    High,
    Medium,
    Low,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(super) struct Attribution {
    pub element_key: Option<String>,
    pub method: AttributionMethod,
    pub confidence: Confidence,
    pub shared: bool,
}

impl Attribution {
    fn none() -> Self {
        Self {
            element_key: None,
            method: AttributionMethod::None,
            confidence: Confidence::Low,
            shared: false,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct AttributedRequest {
    pub record: RequestRecord,
    pub class: RequestClass,
    pub attribution: Attribution,
    pub exclude_reason: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct TimelineSummary {
    pub active_play_ms: f64,
    pub rebuffer_ms: f64,
    pub rebuffer_count: u32,
    pub intervals: Vec<(f64, f64)>,
    pub ended_event_ms: Option<f64>,
    pub cancel_event_ms: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StartupAnchor {
    PlayCall,
    PlayEvent,
    Playable,
}

impl StartupAnchor {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::PlayCall => "play_call",
            Self::PlayEvent => "play_event",
            Self::Playable => "playable",
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct ElementAnalysis {
    pub key: String,
    pub ad_marked: bool,
    pub preview_marked: bool,
    pub current_src: String,
    pub doc_time_origin_ms: f64,
    pub state: PlaybackState,
    pub ended: bool,
    pub canceled: bool,
    pub startup_evidence: Option<StartupEvidence>,
    pub startup_ms: Option<f64>,
    pub media_payload_bytes: Option<f64>,
    pub manifest_bytes: f64,
    pub segment_count: f64,
    pub download_rate: Option<f64>,
    pub rebuffer_count: f64,
    pub rebuffer_ms: f64,
    pub active_play_ms: f64,
    pub rebuffer_ratio: f64,
    pub observed_fps: Option<f64>,
    pub dropped_frames: Option<f64>,
    pub decoded_frames: Option<f64>,
    pub duration_ms: Option<f64>,
    pub video_width_px: Option<f64>,
    pub video_height_px: Option<f64>,
    pub dimension_source: Option<&'static str>,
    pub video_codec: Option<String>,
    pub mse_video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub codec_source: Option<&'static str>,
    pub audio_codec_source: Option<&'static str>,
    pub declared_bitrate: Option<f64>,
    pub declared_bitrate_source: Option<&'static str>,
    pub declared_bitrate_note: Option<&'static str>,
    pub dns_ms: Option<f64>,
    pub tcp_ms: Option<f64>,
    pub http_status: Option<f64>,
    pub blob_backed: bool,
    pub bytes_from_cache: bool,
    pub mse_unattributed: bool,
    pub rvfc_unavailable: bool,
    pub has_media_keys: bool,
    pub media_error_code: Option<i32>,
    pub media_error_message: Option<String>,
    pub invalid_reasons: Vec<InvalidReason>,
    pub timeline: TimelineSummary,
    pub startup_anchor: Option<StartupAnchor>,
    pub content_start_ms: f64,
    pub play_request_ms: Option<f64>,
    pub first_frame_ms: Option<f64>,
    pub download_start_wall_ms: Option<f64>,
    pub first_byte_wall_ms: Option<f64>,
}

#[derive(Debug, Clone)]
pub(super) struct ScenarioAnalysis {
    pub elements: Vec<ElementAnalysis>,
    pub requests: Vec<AttributedRequest>,
    pub selection: SelectionSummary,
    pub primary_index: Option<usize>,
    pub fallback_index: Option<usize>,
}

impl ScenarioAnalysis {
    pub(super) fn primary(&self) -> Option<&ElementAnalysis> {
        self.primary_index.and_then(|index| self.elements.get(index))
    }

    pub(super) fn chosen(&self) -> Option<&ElementAnalysis> {
        self.primary().or_else(|| self.fallback_index.and_then(|index| self.elements.get(index)))
    }

    pub(super) fn element(&self, key: &str) -> Option<&ElementAnalysis> {
        self.elements.iter().find(|element| element.key == key)
    }
}

pub(super) fn collect_elements<'a>(reports: &'a [ReportEnvelope]) -> Vec<ElementView<'a>> {
    let mut elements = Vec::new();
    for envelope in reports {
        for element in &envelope.report.elements {
            elements.push(ElementView {
                key: format!("{}:{}", envelope.report.instance, element.id),
                element,
                doc: &envelope.report.doc,
                report: &envelope.report,
            });
        }
    }
    elements
}

pub(super) fn is_ad_marked(element: &ProbeElement) -> bool {
    if element.hint_main {
        return false;
    }
    if element.hint_ad || element.hint_preview {
        return true;
    }
    let mut parts: Vec<&str> = Vec::new();
    if let Some(label) = &element.label {
        parts.push(label);
    }
    parts.push(&element.current_src);
    if let Some(src) = &element.src_attr {
        parts.push(src);
    }
    for ancestor in &element.ancestors {
        if let Some(value) = ancestor.attrs.get("data-ad") {
            if value != "false" {
                return true;
            }
        }
        for value in ancestor.attrs.values() {
            parts.push(value);
        }
    }
    parts.iter().any(|part| contains_ad_token(part))
}

pub(super) fn is_main_marked(element: &ProbeElement) -> bool {
    element.hint_main
}

fn contains_ad_token(value: &str) -> bool {
    const TOKENS: [&str; 8] = [
        "ad",
        "ads",
        "advert",
        "advertisement",
        "sponsor",
        "sponsored",
        "promo",
        "preview",
    ];
    value
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .any(|token| TOKENS.iter().any(|candidate| token.eq_ignore_ascii_case(candidate)))
}

pub(super) fn playback_started(element: &ProbeElement) -> bool {
    let attempt = &element.playback;
    if attempt.playing_at_ms.is_none() {
        return false;
    }
    if attempt.first_playback_frame_ms().is_some() {
        return true;
    }
    let first_current_time = element
        .events
        .iter()
        .filter(|event| event.kind == "playing" && event.at_ms >= attempt.start_at_ms - 0.5)
        .map(|event| event.current_time)
        .next()
        .unwrap_or(0.0);
    element.current_time > first_current_time + 0.005
}

pub(super) fn has_playback_evidence(element: &ProbeElement) -> bool {
    playback_started(element)
}

fn area(element: &ProbeElement) -> f64 {
    element.rect.width.max(0.0) * element.rect.height.max(0.0)
}

fn score(element: &ProbeElement) -> f64 {
    let frames = f64::from(element.rvfc.count) / 30.0;
    area(element) * (0.25 + element.max_intersection_ratio) * (0.5 + 0.5 * frames.min(1.0))
}

pub(super) fn select_primary(elements: &[ElementView<'_>]) -> (SelectionSummary, Option<usize>, Option<usize>) {
    let mut candidates: Vec<usize> = Vec::new();
    let mut no_evidence = Vec::new();
    for (index, view) in elements.iter().enumerate() {
        let element = view.element;
        if has_playback_evidence(element) {
            if area(element) > 0.0 && element.max_intersection_ratio > 0.0 {
                candidates.push(index);
            } else {
                no_evidence.push(ExcludedElement {
                    key: view.key.clone(),
                    label: element.label.clone(),
                    reason: "not_visible",
                });
            }
        } else {
            no_evidence.push(ExcludedElement {
                key: view.key.clone(),
                label: element.label.clone(),
                reason: if area(element) > 0.0 {
                    "no_playback_evidence"
                } else {
                    "not_visible"
                },
            });
        }
    }
    let mut excluded = Vec::new();
    let mut scored: Vec<(usize, f64)> = Vec::new();
    for index in candidates {
        let element = elements[index].element;
        if is_ad_marked(element) {
            excluded.push(ExcludedElement {
                key: elements[index].key.clone(),
                label: element.label.clone(),
                reason: "ad_marked",
            });
            continue;
        }
        scored.push((index, score(element)));
    }
    if scored
        .iter()
        .any(|(index, _)| is_main_marked(elements[*index].element))
    {
        scored.retain(|(index, _)| is_main_marked(elements[*index].element));
    }
    scored.sort_by(|left, right| {
        right
            .1
            .total_cmp(&left.1)
            .then_with(|| {
                elements[right.0]
                    .element
                    .rvfc
                    .count
                    .cmp(&elements[left.0].element.rvfc.count)
            })
            .then_with(|| elements[left.0].key.cmp(&elements[right.0].key))
    });
    let ranked = scored
        .iter()
        .map(|(index, value)| RankedElement {
            key: elements[*index].key.clone(),
            label: elements[*index].element.label.clone(),
            score: *value,
        })
        .collect();
    let ambiguous = scored.len() > 1
        && (scored[0].1 - scored[1].1).abs() <= scored[0].1 * 0.05;
    let primary = scored.first().map(|(index, _)| *index);

    let mut visible: Vec<(usize, f64)> = elements
        .iter()
        .enumerate()
        .filter(|(_, view)| area(view.element) > 0.0 && view.element.max_intersection_ratio > 0.0)
        .map(|(index, view)| {
            let element = view.element;
            (
                index,
                area(element) * (0.25 + element.max_intersection_ratio),
            )
        })
        .collect();
    visible.sort_by(|left, right| {
        let left_main = is_main_marked(elements[left.0].element);
        let right_main = is_main_marked(elements[right.0].element);
        let left_ad = is_ad_marked(elements[left.0].element);
        let right_ad = is_ad_marked(elements[right.0].element);
        right_main
            .cmp(&left_main)
            .then_with(|| left_ad.cmp(&right_ad))
            .then_with(|| right.1.total_cmp(&left.1))
            .then_with(|| elements[left.0].key.cmp(&elements[right.0].key))
    });
    let fallback = visible.first().map(|(index, _)| *index);

    let summary = SelectionSummary {
        primary_key: primary.map(|index| elements[index].key.clone()),
        primary_label: primary.and_then(|index| elements[index].element.label.clone()),
        ranked,
        excluded,
        no_evidence,
        ambiguous,
        confirmed: primary.is_some(),
    };
    (summary, primary, fallback)
}

fn element_urls(element: &ProbeElement, doc: &ProbeDoc) -> Vec<String> {
    let mut urls = Vec::new();
    for value in [Some(element.current_src.as_str()), element.src_attr.as_deref()] {
        if let Some(value) = value {
            if let Some(normalized) = normalize_url(&doc.url, value) {
                if !urls.contains(&normalized) {
                    urls.push(normalized);
                }
            }
        }
    }
    urls
}

pub(super) fn probe_fetch_urls(reports: &[ReportEnvelope]) -> Vec<String> {
    let mut urls = Vec::new();
    for envelope in reports {
        let doc_url = &envelope.report.doc.url;
        for fetch in &envelope.report.fetches {
            if let Some(normalized) = normalize_url(doc_url, &fetch.url) {
                if !urls.contains(&normalized) {
                    urls.push(normalized);
                }
            }
            if let Some(response) = &fetch.response_url {
                if let Some(normalized) = normalize_url(doc_url, response) {
                    if !urls.contains(&normalized) {
                        urls.push(normalized);
                    }
                }
            }
        }
        for xhr in &envelope.report.xhrs {
            if let Some(normalized) = normalize_url(doc_url, &xhr.url) {
                if !urls.contains(&normalized) {
                    urls.push(normalized);
                }
            }
        }
    }
    urls
}

fn mse_element_keys(report: &ProbeReport) -> Vec<String> {
    let mut keys = Vec::new();
    for source in &report.media_sources {
        if source.element_ids.is_empty() {
            continue;
        }
        for element_id in &source.element_ids {
            let key = format!("{}:{}", report.instance, element_id);
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
    }
    keys
}

fn report_fetch_hit(report: &ProbeReport, request_urls: &[String]) -> bool {
    let doc_url = &report.doc.url;
    report
        .fetches
        .iter()
        .map(|fetch| normalize_url(doc_url, &fetch.url))
        .chain(
            report
                .xhrs
                .iter()
                .map(|xhr| normalize_url(doc_url, &xhr.url)),
        )
        .flatten()
        .any(|url| request_urls.iter().any(|candidate| candidate == &url))
}

fn blob_matches(
    elements: &[ElementView<'_>],
    request: &RequestRecord,
) -> Vec<usize> {
    if request.data_bytes == 0 {
        return Vec::new();
    }
    let mut matches = Vec::new();
    for (index, view) in elements.iter().enumerate() {
        if !view.element.current_src.starts_with("blob:") {
            continue;
        }
        let blob = view
            .report
            .blobs
            .iter()
            .find(|blob| blob.url == view.element.current_src);
        if let Some(blob) = blob {
            let difference = blob.size.abs_diff(request.data_bytes);
            if difference <= 1 {
                matches.push(index);
            }
        }
    }
    matches
}

pub(super) fn attribute_requests(
    records: Vec<RequestRecord>,
    elements: &[ElementView<'_>],
    reports: &[ReportEnvelope],
    mse_urls: &[String],
) -> Vec<AttributedRequest> {
    let element_url_sets: Vec<Vec<String>> = elements
        .iter()
        .map(|view| element_urls(view.element, view.doc))
        .collect();
    let registered: Vec<f64> = elements
        .iter()
        .map(|view| view.doc.time_origin + view.element.registered_at)
        .collect();

    records
        .into_iter()
        .map(|record| {
            let (class, class_reason) = super::network::classify(&record, mse_urls);
            let request_urls: Vec<String> = record
                .urls()
                .iter()
                .filter_map(|url| normalize_url(url, url))
                .collect();
            let mut result = AttributedRequest {
                record,
                class,
                attribution: Attribution::none(),
                exclude_reason: class_reason.map(str::to_string),
            };
            if matches!(
                class,
                RequestClass::NonMedia | RequestClass::Unknown | RequestClass::License
            ) {
                return result;
            }
            let request = &result.record;
            let direct: Vec<usize> = elements
                .iter()
                .enumerate()
                .filter(|(index, _)| {
                    element_url_sets[*index]
                        .iter()
                        .any(|url| request_urls.iter().any(|candidate| candidate == url))
                        && match request.started_wall_ms {
                            Some(started) => registered[*index] <= started + 50.0,
                            None => true,
                        }
                })
                .map(|(index, _)| index)
                .collect();
            let direct_with_evidence: Vec<usize> = direct
                .iter()
                .copied()
                .filter(|index| has_playback_evidence(elements[*index].element))
                .collect();
            let fetch_hit = request_urls
                .iter()
                .any(|url| mse_urls.iter().any(|candidate| candidate == url));
            let mut mse_keys: Vec<String> = Vec::new();
            if fetch_hit {
                for envelope in reports {
                    if report_fetch_hit(&envelope.report, &request_urls) {
                        for key in mse_element_keys(&envelope.report) {
                            if !mse_keys.contains(&key) {
                                mse_keys.push(key);
                            }
                        }
                    }
                }
                if mse_keys.is_empty() {
                    for envelope in reports {
                        for key in mse_element_keys(&envelope.report) {
                            if !mse_keys.contains(&key) {
                                mse_keys.push(key);
                            }
                        }
                    }
                }
            }
            let blob_hits = if fetch_hit {
                blob_matches(elements, &result.record)
            } else {
                Vec::new()
            };
            match class {
                RequestClass::MediaPayload => {
                    if direct_with_evidence.len() == 1 {
                        result.attribution = Attribution {
                            element_key: Some(elements[direct_with_evidence[0]].key.clone()),
                            method: AttributionMethod::DirectUrl,
                            confidence: Confidence::High,
                            shared: false,
                        };
                    } else if direct_with_evidence.len() > 1 {
                        let chosen = direct_with_evidence
                            .iter()
                            .copied()
                            .find(|index| elements[*index].element.label.as_deref() == Some("main"))
                            .unwrap_or(direct_with_evidence[0]);
                        result.attribution = Attribution {
                            element_key: Some(elements[chosen].key.clone()),
                            method: AttributionMethod::DirectUrl,
                            confidence: Confidence::Low,
                            shared: true,
                        };
                    } else if direct.len() == 1 {
                        result.attribution = Attribution {
                            element_key: Some(elements[direct[0]].key.clone()),
                            method: AttributionMethod::DirectUrl,
                            confidence: Confidence::Medium,
                            shared: false,
                        };
                    } else if mse_keys.len() == 1 {
                        result.attribution = Attribution {
                            element_key: Some(mse_keys[0].clone()),
                            method: AttributionMethod::MseFetchHook,
                            confidence: Confidence::High,
                            shared: false,
                        };
                    } else if mse_keys.len() > 1 {
                        result.attribution = Attribution {
                            element_key: Some(mse_keys[0].clone()),
                            method: AttributionMethod::MseFetchHook,
                            confidence: Confidence::Low,
                            shared: true,
                        };
                    } else if blob_hits.len() == 1 {
                        result.attribution = Attribution {
                            element_key: Some(elements[blob_hits[0]].key.clone()),
                            method: AttributionMethod::BlobDownloadTotal,
                            confidence: Confidence::Medium,
                            shared: false,
                        };
                    } else if blob_hits.len() > 1 {
                        result.attribution = Attribution {
                            element_key: Some(elements[blob_hits[0]].key.clone()),
                            method: AttributionMethod::BlobDownloadTotal,
                            confidence: Confidence::Low,
                            shared: true,
                        };
                    } else {
                        result.exclude_reason = Some("unattributed_media_request".to_string());
                    }
                }
                RequestClass::Manifest => {
                    if fetch_hit && mse_keys.len() == 1 {
                        result.attribution = Attribution {
                            element_key: Some(mse_keys[0].clone()),
                            method: AttributionMethod::MseFetchHook,
                            confidence: Confidence::High,
                            shared: false,
                        };
                    } else if fetch_hit && mse_keys.len() > 1 {
                        result.attribution = Attribution {
                            element_key: Some(mse_keys[0].clone()),
                            method: AttributionMethod::MseFetchHook,
                            confidence: Confidence::Low,
                            shared: true,
                        };
                    } else if direct_with_evidence.len() == 1 {
                        result.attribution = Attribution {
                            element_key: Some(elements[direct_with_evidence[0]].key.clone()),
                            method: AttributionMethod::DirectUrl,
                            confidence: Confidence::Medium,
                            shared: false,
                        };
                    }
                }
                RequestClass::BlobLocal => {
                    if direct.len() == 1 {
                        result.attribution = Attribution {
                            element_key: Some(elements[direct[0]].key.clone()),
                            method: AttributionMethod::DirectUrl,
                            confidence: Confidence::High,
                            shared: false,
                        };
                    }
                }
                _ => {}
            }
            result
        })
        .collect()
}

fn timeline_of(
    element: &ProbeElement,
    observation_end_doc_ms: f64,
    attempt_start_ms: f64,
) -> TimelineSummary {
    let mut events: Vec<&super::report::ProbeEvent> = element
        .events
        .iter()
        .filter(|event| event.at_ms >= attempt_start_ms - 0.5)
        .collect();
    events.sort_by(|left, right| left.at_ms.total_cmp(&right.at_ms));
    let mut active_start: Option<f64> = None;
    let mut active_ms = 0.0;
    let mut rebuffer_start: Option<f64> = None;
    let mut rebuffer_ms = 0.0;
    let mut rebuffer_count = 0u32;
    let mut has_played = false;
    let mut ended_seen = false;
    let mut ended_event_ms: Option<f64> = None;
    let mut cancel_event_ms: Option<f64> = None;
    let mut intervals = Vec::new();
    let last_event = events.iter().map(|event| event.at_ms).fold(0.0, f64::max);
    let end_at = last_event
        .max(attempt_start_ms)
        .max(element.rvfc.last_at_ms.unwrap_or(0.0))
        .max(observation_end_doc_ms);

    for event in &events {
        match event.kind.as_str() {
            "playing" => {
                if let Some(start) = rebuffer_start.take() {
                    rebuffer_ms += (event.at_ms - start).max(0.0);
                    intervals.push((start, event.at_ms));
                }
                active_start = Some(event.at_ms);
                has_played = true;
            }
            "waiting" => {
                if let Some(start) = active_start.take() {
                    active_ms += (event.at_ms - start).max(0.0);
                }
                if has_played && !event.paused && !event.seeking && !ended_seen && rebuffer_start.is_none() {
                    rebuffer_start = Some(event.at_ms);
                    rebuffer_count += 1;
                }
            }
            "pause" | "seeking" | "ended" | "emptied" | "abort" | "error" => {
                if let Some(start) = active_start.take() {
                    active_ms += (event.at_ms - start).max(0.0);
                }
                if let Some(start) = rebuffer_start.take() {
                    rebuffer_ms += (event.at_ms - start).max(0.0);
                    intervals.push((start, event.at_ms));
                }
                if event.kind == "ended" {
                    ended_seen = true;
                    if ended_event_ms.is_none() {
                        ended_event_ms = Some(event.at_ms);
                    }
                }
                if (event.kind == "abort" || event.kind == "emptied")
                    && has_played
                    && cancel_event_ms.is_none()
                {
                    cancel_event_ms = Some(event.at_ms);
                }
            }
            _ => {}
        }
    }
    if let Some(start) = active_start.take() {
        active_ms += (end_at - start).max(0.0);
    }
    if let Some(start) = rebuffer_start.take() {
        rebuffer_ms += (end_at - start).max(0.0);
        intervals.push((start, end_at));
    }
    TimelineSummary {
        active_play_ms: active_ms,
        rebuffer_ms,
        rebuffer_count,
        intervals,
        ended_event_ms,
        cancel_event_ms,
    }
}

fn startup_anchor(element: &ProbeElement) -> Option<(f64, StartupAnchor)> {
    let attempt = &element.playback;
    let frame = attempt.first_playback_frame_ms()?;
    let lower = attempt.start_at_ms - 1.0;
    let upper = frame + 0.5;
    let valid = |time: f64| time >= lower && time <= upper;
    if let Some(time) = attempt.play_call_at_ms.filter(|time| valid(*time)) {
        if frame - time > 0.0 {
            return Some((time, StartupAnchor::PlayCall));
        }
    }
    if let Some(time) = attempt.play_event_at_ms.filter(|time| valid(*time)) {
        if frame - time > 0.0 {
            return Some((time, StartupAnchor::PlayEvent));
        }
    }
    let candidates = [
        attempt.loaded_data_at_ms,
        attempt.can_play_at_ms,
        attempt.playing_at_ms,
    ];
    let mut times: Vec<f64> = candidates
        .into_iter()
        .flatten()
        .filter(|time| valid(*time) && frame - *time > 0.0)
        .collect();
    times.sort_by(|left, right| left.total_cmp(right));
    times
        .first()
        .map(|time| (*time, StartupAnchor::Playable))
}

fn resource_timing(reports: &[ReportEnvelope], urls: &[String]) -> Option<(f64, f64)> {
    for envelope in reports {
        for entry in &envelope.report.resources {
            if !urls.iter().any(|url| url == &entry.name) {
                continue;
            }
            let dns = if entry.domain_lookup_start > 0.0 && entry.domain_lookup_end > 0.0 {
                (entry.domain_lookup_end - entry.domain_lookup_start).max(0.0)
            } else {
                0.0
            };
            let tcp = if entry.connect_start > 0.0 && entry.connect_end > 0.0 {
                (entry.connect_end - entry.connect_start).max(0.0)
            } else {
                0.0
            };
            return Some((dns, tcp));
        }
    }
    None
}

struct MediaMetadata {
    width_px: Option<f64>,
    height_px: Option<f64>,
    dimension_source: Option<&'static str>,
    video_codec: Option<String>,
    mse_video_codec: Option<String>,
    audio_codec: Option<String>,
    codec_source: Option<&'static str>,
    audio_codec_source: Option<&'static str>,
    declared_bitrate: Option<f64>,
    declared_bitrate_source: Option<&'static str>,
    declared_bitrate_note: Option<&'static str>,
}

fn resolve_media_metadata(
    element: &ProbeElement,
    report: &ProbeReport,
    media_requests: &[&AttributedRequest],
    manifest_requests: &[&AttributedRequest],
    evidence: &HashMap<String, RequestEvidence>,
) -> MediaMetadata {
    let attempt = &element.playback;
    let (width_px, height_px, dimension_source) = match (
        attempt.first_width.filter(|value| *value > 0),
        attempt.first_height.filter(|value| *value > 0),
    ) {
        (Some(width), Some(height)) => (
            Some(f64::from(width)),
            Some(f64::from(height)),
            Some("rvfc"),
        ),
        _ => {
            if element.video_width > 0 && element.video_height > 0 {
                (
                    Some(f64::from(element.video_width)),
                    Some(f64::from(element.video_height)),
                    Some("element_video"),
                )
            } else {
                (None, None, None)
            }
        }
    };

    let mut container_video: Option<String> = None;
    let mut container_audio: Option<String> = None;
    let mut container_bitrate: Option<(f64, &'static str)> = None;
    let mut container_observed = false;
    for request in media_requests {
        let Some(info) = evidence
            .get(&request.record.key)
            .and_then(|item| item.container.as_ref())
        else {
            continue;
        };
        container_observed = true;
        if container_video.is_none() {
            container_video = info.video_codec.clone();
        }
        if container_audio.is_none() {
            container_audio = info.audio_codec.clone();
        }
        if container_bitrate.is_none() {
            if let Some(bps) = info.average_bitrate_bps.filter(|value| *value > 0) {
                container_bitrate = Some((bps as f64 / 8.0, "container_btrt_avg"));
            } else if let Some(bps) = info.maximum_bitrate_bps.filter(|value| *value > 0) {
                container_bitrate = Some((bps as f64 / 8.0, "container_btrt_max"));
            }
        }
    }

    let mut mse_video: Option<String> = None;
    let mut mse_audio: Option<String> = None;
    for source in &report.media_sources {
        if !source.element_ids.iter().any(|id| id == &element.id) {
            continue;
        }
        for buffer in &source.source_buffers {
            let Some(list) = container::content_type_codecs(&buffer.mime) else {
                continue;
            };
            let (video, audio) = container::split_codecs(&list);
            if mse_video.is_none() {
                mse_video = video;
            }
            if mse_audio.is_none() {
                mse_audio = audio;
            }
        }
    }

    let mut header_video: Option<String> = None;
    let mut header_audio: Option<String> = None;
    for request in media_requests {
        let Some(content_type) = request.record.content_type.as_deref() else {
            continue;
        };
        let Some(list) = container::content_type_codecs(content_type) else {
            continue;
        };
        let (video, audio) = container::split_codecs(&list);
        if header_video.is_none() {
            header_video = video;
        }
        if header_audio.is_none() {
            header_audio = audio;
        }
    }

    let known_video = container_video
        .clone()
        .or_else(|| mse_video.clone())
        .or_else(|| header_video.clone());
    let manifest_info = manifest_requests.iter().find_map(|request| {
        evidence
            .get(&request.record.key)
            .and_then(|item| item.manifest.as_ref())
            .filter(|info| !info.variants.is_empty())
    });
    let mut manifest_video: Option<String> = None;
    let mut manifest_audio: Option<String> = None;
    let mut manifest_bitrate: Option<(f64, &'static str)> = None;
    let mut manifest_note: Option<&'static str> = None;
    if let Some(info) = manifest_info {
        match container::select_variant(
            info,
            width_px.map(|value| value as u32),
            height_px.map(|value| value as u32),
            known_video.as_deref(),
        ) {
            VariantMatch::Selected(variant) => {
                manifest_video = variant.video_codec.clone();
                manifest_audio = variant.audio_codec.clone();
                if let Some(bps) = variant.declared_bitrate_bps() {
                    manifest_bitrate = Some((bps as f64 / 8.0, variant.bitrate_source));
                } else {
                    manifest_note = Some("manifest_without_bandwidth");
                }
            }
            VariantMatch::Ambiguous => manifest_note = Some("manifest_variant_ambiguous"),
            VariantMatch::Unmatched => manifest_note = Some("manifest_variant_unmatched"),
        }
    }

    let mse_video_codec = mse_video.clone();
    let (video_codec, codec_source) = if let Some(codec) = container_video {
        (Some(codec), Some("container_mp4"))
    } else if let Some(codec) = mse_video {
        (Some(codec), Some("mse_mime"))
    } else if let Some(codec) = header_video {
        (Some(codec), Some("content_type"))
    } else if let Some(codec) = manifest_video {
        (Some(codec), Some("manifest"))
    } else {
        (None, None)
    };
    let (audio_codec, audio_codec_source) = if let Some(codec) = container_audio {
        (Some(codec), Some("container_mp4"))
    } else if let Some(codec) = mse_audio {
        (Some(codec), Some("mse_mime"))
    } else if let Some(codec) = header_audio {
        (Some(codec), Some("content_type"))
    } else if let Some(codec) = manifest_audio {
        (Some(codec), Some("manifest"))
    } else {
        (None, None)
    };

    let (declared_bitrate, declared_bitrate_source) = match container_bitrate.or(manifest_bitrate) {
        Some((value, source)) => (Some(value), Some(source)),
        None => (None, None),
    };
    let declared_bitrate_note = if declared_bitrate.is_some() {
        None
    } else if manifest_info.is_some() {
        Some(manifest_note.unwrap_or("manifest_without_bandwidth"))
    } else if container_observed {
        Some("container_btrt_absent")
    } else if !media_requests.is_empty() || !manifest_requests.is_empty() {
        Some("media_body_unavailable")
    } else {
        Some("no_declaration")
    };

    MediaMetadata {
        width_px,
        height_px,
        dimension_source,
        video_codec,
        mse_video_codec,
        audio_codec,
        codec_source,
        audio_codec_source,
        declared_bitrate,
        declared_bitrate_source,
        declared_bitrate_note,
    }
}

pub(super) fn analyze(
    reports: &[ReportEnvelope],
    records: Vec<RequestRecord>,
    capture_end_epoch_ms: f64,
    evidence: &HashMap<String, RequestEvidence>,
) -> ScenarioAnalysis {
    let elements = collect_elements(reports);
    let mse_urls = probe_fetch_urls(reports);
    let requests = attribute_requests(records, &elements, reports, &mse_urls);
    let mse_unattributed = reports
        .iter()
        .any(|envelope| {
            envelope
                .report
                .media_sources
                .iter()
                .any(|source| source.element_ids.is_empty())
        })
        && requests.iter().any(|request| {
            request.class == RequestClass::MediaPayload && request.attribution.element_key.is_none()
        });
    let (selection, primary_index, fallback_index) = select_primary(&elements);
    let mut analyses = Vec::new();
    for view in &elements {
        analyses.push(analyze_element(
            view,
            &requests,
            reports,
            mse_unattributed,
            capture_end_epoch_ms,
            evidence,
        ));
    }
    ScenarioAnalysis {
        elements: analyses,
        requests,
        selection,
        primary_index,
        fallback_index,
    }
}

fn analyze_element(
    view: &ElementView<'_>,
    requests: &[AttributedRequest],
    reports: &[ReportEnvelope],
    global_mse_unattributed: bool,
    capture_end_epoch_ms: f64,
    evidence: &HashMap<String, RequestEvidence>,
) -> ElementAnalysis {
    let element = view.element;
    let doc = view.doc;
    let attributed: Vec<&AttributedRequest> = requests
        .iter()
        .filter(|request| request.attribution.element_key.as_deref() == Some(view.key.as_str()))
        .collect();
    let media_requests: Vec<&AttributedRequest> = attributed
        .iter()
        .copied()
        .filter(|request| request.class == RequestClass::MediaPayload)
        .collect();
    let manifest_requests: Vec<&AttributedRequest> = attributed
        .iter()
        .copied()
        .filter(|request| request.class == RequestClass::Manifest)
        .collect();

    let attempt = &element.playback;
    let observation_end_doc_ms = (capture_end_epoch_ms - doc.time_origin).max(0.0);
    let timeline = timeline_of(element, observation_end_doc_ms, attempt.start_at_ms);
    let started = playback_started(element);
    let autoplay_rejected = element
        .play_calls
        .iter()
        .any(|call| call.rejected_name.as_deref() == Some("NotAllowedError"));
    let state = if element.error.is_some() {
        PlaybackState::Failed
    } else if !started && autoplay_rejected {
        PlaybackState::Blocked
    } else if started {
        PlaybackState::Played
    } else {
        PlaybackState::NotStarted
    };
    let ended = element.ended && attempt.ended_at_ms.is_some();
    let canceled = timeline.cancel_event_ms.is_some() && !ended;
    let anchor = startup_anchor(element);
    let play_request = anchor.map(|(time, _)| time);
    let first_frame = attempt.first_playback_frame_ms();
    let startup_ms = if started {
        match (anchor, first_frame) {
            (Some((play_at, _)), Some(frame_at)) => {
                let difference = frame_at - play_at;
                (difference >= 0.05).then_some(difference)
            }
            _ => None,
        }
    } else {
        None
    };
    let startup_evidence = if started {
        Some(if first_frame.is_some() {
            StartupEvidence::Rvfc
        } else {
            StartupEvidence::Loadeddata
        })
    } else {
        None
    };
    let mse_backed = media_requests
        .iter()
        .any(|request| request.attribution.method == AttributionMethod::MseFetchHook);
    let blob_backed = element.current_src.starts_with("blob:") && !mse_backed;
    let bytes_from_cache = media_requests
        .iter()
        .any(|request| request.record.from_cache())
        || (media_requests.is_empty() && started && !blob_backed && !mse_backed);
    let mse_unattributed = global_mse_unattributed && mse_backed;
    let media_payload_bytes = if blob_backed || bytes_from_cache || mse_unattributed {
        None
    } else {
        Some(
            media_requests
                .iter()
                .map(|request| request.record.data_bytes as f64)
                .sum::<f64>(),
        )
    };
    let manifest_bytes = manifest_requests
        .iter()
        .map(|request| request.record.data_bytes as f64)
        .sum::<f64>();
    let segment_count = media_requests.len() as f64;

    let first_byte_mono = media_requests
        .iter()
        .filter_map(|request| request.record.first_byte_mono_ms)
        .fold(None, |current: Option<f64>, value| {
            Some(current.map_or(value, |existing| existing.min(value)))
        });
    let last_end_mono = media_requests
        .iter()
        .filter_map(|request| {
            request
                .record
                .finished_mono_ms
                .or(request.record.failed_mono_ms)
                .or(request.record.last_byte_mono_ms)
        })
        .fold(None, |current: Option<f64>, value| {
            Some(current.map_or(value, |existing| existing.max(value)))
        });
    let download_rate = match (media_payload_bytes, first_byte_mono, last_end_mono) {
        (Some(bytes), Some(first), Some(last)) if !blob_backed && last > first => {
            Some(bytes * 1000.0 / (last - first))
        }
        _ => None,
    };

    let media_urls: Vec<String> = media_requests
        .iter()
        .flat_map(|request| request.record.urls())
        .filter_map(|url| normalize_url(&url, &url))
        .collect();
    let (dns_ms, tcp_ms) = match resource_timing(reports, &media_urls) {
        Some((dns, tcp)) => (Some(dns), Some(tcp)),
        None => (None, None),
    };
    let http_status = media_requests
        .iter()
        .find(|request| request.record.data_bytes > 0)
        .or_else(|| media_requests.first())
        .and_then(|request| request.record.status)
        .map(f64::from);
    let presented_delta = attempt.last_presented_frames.unwrap_or(0) as f64
        - attempt.first_presented_frames.unwrap_or(0) as f64;
    let observed_fps = if timeline.active_play_ms > 0.0 && presented_delta > 0.0 {
        Some(presented_delta / (timeline.active_play_ms / 1000.0))
    } else {
        None
    };
    let (dropped_frames, decoded_frames) = match &element.quality {
        Some(quality) => (
            quality.dropped_video_frames.map(|value| value as f64),
            quality.total_video_frames.map(|value| value as f64),
        ),
        None => (None, None),
    };
    let duration_ms = element
        .duration
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(|value| value * 1000.0);
    let metadata = resolve_media_metadata(
        element,
        view.report,
        &media_requests,
        &manifest_requests,
        evidence,
    );
    let rebuffer_ratio = if timeline.active_play_ms + timeline.rebuffer_ms > 0.0 {
        timeline.rebuffer_ms / (timeline.active_play_ms + timeline.rebuffer_ms)
    } else {
        0.0
    };

    let mut invalid_reasons = Vec::new();
    let rate_changed = element
        .rate_changes
        .iter()
        .any(|change| (change.value - 1.0).abs() > f64::EPSILON)
        || (element.playback_rate > 0.0 && (element.playback_rate - 1.0).abs() > f64::EPSILON);
    if rate_changed {
        invalid_reasons.push(InvalidReason::PlaybackRateChanged);
    }
    if doc.visibility_state != "visible" && !doc.visibility_state.is_empty() {
        invalid_reasons.push(InvalidReason::DocumentHidden);
    }
    if view.report.conflict {
        invalid_reasons.push(InvalidReason::ProbeConflict);
    }

    ElementAnalysis {
        key: view.key.clone(),
        ad_marked: is_ad_marked(element),
        preview_marked: element.hint_preview && !element.hint_main,
        current_src: element.current_src.clone(),
        doc_time_origin_ms: doc.time_origin,
        state,
        ended,
        canceled,
        startup_evidence,
        startup_ms,
        media_payload_bytes,
        manifest_bytes,
        segment_count,
        download_rate,
        rebuffer_count: f64::from(timeline.rebuffer_count),
        rebuffer_ms: timeline.rebuffer_ms,
        active_play_ms: timeline.active_play_ms,
        rebuffer_ratio,
        observed_fps,
        dropped_frames,
        decoded_frames,
        duration_ms,
        video_width_px: metadata.width_px,
        video_height_px: metadata.height_px,
        dimension_source: metadata.dimension_source,
        video_codec: metadata.video_codec,
        mse_video_codec: metadata.mse_video_codec,
        audio_codec: metadata.audio_codec,
        codec_source: metadata.codec_source,
        audio_codec_source: metadata.audio_codec_source,
        declared_bitrate: metadata.declared_bitrate,
        declared_bitrate_source: metadata.declared_bitrate_source,
        declared_bitrate_note: metadata.declared_bitrate_note,
        dns_ms,
        tcp_ms,
        http_status,
        blob_backed,
        bytes_from_cache,
        mse_unattributed,
        rvfc_unavailable: !view.report.rvfc_supported,
        has_media_keys: element.has_media_keys,
        media_error_code: element.error.as_ref().map(|error| error.code),
        media_error_message: element.error.as_ref().map(|error| error.message.clone()),
        invalid_reasons,
        timeline,
        startup_anchor: anchor.map(|(_, anchor)| anchor),
        content_start_ms: attempt.start_at_ms,
        play_request_ms: play_request,
        first_frame_ms: first_frame,
        download_start_wall_ms: media_requests
            .iter()
            .filter_map(|request| request.record.started_wall_ms)
            .fold(None, |current: Option<f64>, value| {
                Some(current.map_or(value, |existing| existing.min(value)))
            }),
        first_byte_wall_ms: media_requests
            .iter()
            .filter_map(|request| request.record.first_byte_wall_ms())
            .fold(None, |current: Option<f64>, value| {
                Some(current.map_or(value, |existing| existing.min(value)))
            }),
    }
}
