#![allow(dead_code)]

use std::collections::HashMap;

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeReport {
    #[serde(default)]
    pub probe_version: u32,
    pub instance: String,
    pub doc: ProbeDoc,
    #[serde(default)]
    pub rvfc_supported: bool,
    #[serde(default)]
    pub conflict: bool,
    #[serde(default)]
    pub platform_key: Option<String>,
    #[serde(default)]
    pub gate: ProbeGate,
    #[serde(default)]
    pub elements: Vec<ProbeElement>,
    #[serde(default)]
    pub media_sources: Vec<ProbeMediaSource>,
    #[serde(default)]
    pub blobs: Vec<ProbeBlob>,
    #[serde(default)]
    pub created_urls: Vec<ProbeCreatedUrl>,
    #[serde(default)]
    pub revoked_urls: Vec<ProbeRevokedUrl>,
    #[serde(default)]
    pub fetches: Vec<ProbeFetch>,
    #[serde(default)]
    pub xhrs: Vec<ProbeXhr>,
    #[serde(default)]
    pub resources: Vec<ProbeResource>,
    #[serde(default)]
    pub rate_changes: Vec<ProbeRateChange>,
    #[serde(default)]
    pub errors: Vec<ProbeError>,
    #[serde(default)]
    pub eme: ProbeEme,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeDoc {
    pub url: String,
    #[serde(default)]
    pub origin: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub visibility_state: String,
    #[serde(default)]
    pub has_focus: bool,
    #[serde(default)]
    pub is_top: bool,
    #[serde(default)]
    pub ready_state: String,
    #[serde(default)]
    pub time_origin: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeElement {
    pub id: String,
    #[serde(default)]
    pub registered_at: f64,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub current_src: String,
    #[serde(default)]
    pub src_attr: Option<String>,
    #[serde(default)]
    pub rect: ProbeRect,
    #[serde(default)]
    pub intersection_ratio: f64,
    #[serde(default)]
    pub max_intersection_ratio: f64,
    #[serde(default)]
    pub is_intersecting: bool,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub default_muted: bool,
    #[serde(default)]
    pub autoplay: bool,
    #[serde(rename = "loop", default)]
    pub looping: bool,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub ended: bool,
    #[serde(default)]
    pub ready_state: u32,
    #[serde(default)]
    pub network_state: u32,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub current_time: f64,
    #[serde(default)]
    pub playback_rate: f64,
    #[serde(default)]
    pub video_width: u32,
    #[serde(default)]
    pub video_height: u32,
    #[serde(default)]
    pub has_media_keys: bool,
    #[serde(default)]
    pub error: Option<ProbeMediaError>,
    #[serde(default)]
    pub buffered: Vec<Vec<f64>>,
    #[serde(default)]
    pub play_calls: Vec<ProbePlayCall>,
    #[serde(default)]
    pub pause_calls: Vec<ProbeMark>,
    #[serde(default)]
    pub seeks: Vec<ProbeSeek>,
    #[serde(default)]
    pub rate_changes: Vec<ProbeRateChange>,
    #[serde(default)]
    pub rvfc: ProbeRvfc,
    #[serde(default)]
    pub quality: Option<ProbeQuality>,
    #[serde(default)]
    pub events: Vec<ProbeEvent>,
    #[serde(default)]
    pub ancestors: Vec<ProbeAncestor>,
    #[serde(default)]
    pub hint_main: bool,
    #[serde(default)]
    pub hint_ad: bool,
    #[serde(default)]
    pub hint_preview: bool,
    #[serde(default)]
    pub playback: ProbeAttempt,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeAttempt {
    #[serde(default)]
    pub index: u32,
    #[serde(default)]
    pub start_at_ms: f64,
    #[serde(default)]
    pub src: String,
    #[serde(default)]
    pub play_call_at_ms: Option<f64>,
    #[serde(default)]
    pub play_event_at_ms: Option<f64>,
    #[serde(default)]
    pub playing_at_ms: Option<f64>,
    #[serde(default)]
    pub loaded_data_at_ms: Option<f64>,
    #[serde(default)]
    pub can_play_at_ms: Option<f64>,
    #[serde(default)]
    pub first_frame_at_ms: Option<f64>,
    #[serde(default)]
    pub first_frame_after_playing_at_ms: Option<f64>,
    #[serde(default)]
    pub first_presented_frames: Option<u64>,
    #[serde(default)]
    pub last_presented_frames: Option<u64>,
    #[serde(default)]
    pub first_width: Option<u32>,
    #[serde(default)]
    pub first_height: Option<u32>,
    #[serde(default)]
    pub ended_at_ms: Option<f64>,
    #[serde(default)]
    pub playing_count: u32,
}

impl ProbeAttempt {
    pub(super) fn first_playback_frame_ms(&self) -> Option<f64> {
        if let Some(frame) = self.first_frame_after_playing_at_ms {
            return Some(frame);
        }
        let playing = self.playing_at_ms?;
        let frame = self.first_frame_at_ms?;
        (frame >= playing - 10.0).then_some(frame)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeGate {
    #[serde(default)]
    pub login: bool,
    #[serde(default)]
    pub verify: bool,
    #[serde(default)]
    pub main_ready: bool,
    #[serde(default)]
    pub ad_active: bool,
    #[serde(default)]
    pub canvas_player: bool,
    #[serde(default)]
    pub platform_key: Option<String>,
}

impl Default for ProbeRect {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct ProbeRect {
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub width: f64,
    #[serde(default)]
    pub height: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeMediaError {
    pub code: i32,
    #[serde(default)]
    pub message: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbePlayCall {
    #[serde(default)]
    pub at_ms: f64,
    #[serde(default)]
    pub resolved: bool,
    #[serde(default)]
    pub rejected_name: Option<String>,
    #[serde(default)]
    pub resolved_at_ms: Option<f64>,
    #[serde(default)]
    pub rejected_at_ms: Option<f64>,
    #[serde(default)]
    pub muted: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeMark {
    #[serde(default)]
    pub at_ms: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeSeek {
    #[serde(default)]
    pub at_ms: f64,
    #[serde(default)]
    pub from: f64,
    #[serde(default)]
    pub to: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeRateChange {
    #[serde(default)]
    pub at_ms: f64,
    #[serde(default)]
    pub value: f64,
    #[serde(default)]
    pub element_id: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeRvfc {
    #[serde(default)]
    pub count: u32,
    #[serde(default)]
    pub first_at_ms: Option<f64>,
    #[serde(default)]
    pub last_at_ms: Option<f64>,
    #[serde(default)]
    pub times: Vec<f64>,
    #[serde(default)]
    pub max_gap_ms: f64,
    #[serde(default)]
    pub first_media_time: Option<f64>,
    #[serde(default)]
    pub last_media_time: Option<f64>,
    #[serde(default)]
    pub first_presented_frames: Option<u64>,
    #[serde(default)]
    pub last_presented_frames: Option<u64>,
    #[serde(default)]
    pub first_width: Option<u32>,
    #[serde(default)]
    pub first_height: Option<u32>,
    #[serde(default)]
    pub last_width: Option<u32>,
    #[serde(default)]
    pub last_height: Option<u32>,
    #[serde(default)]
    pub expected_display_time: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeQuality {
    #[serde(default)]
    pub creation_time: Option<f64>,
    #[serde(default)]
    pub total_video_frames: Option<u64>,
    #[serde(default)]
    pub dropped_video_frames: Option<u64>,
    #[serde(default)]
    pub corrupted_video_frames: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct ProbeAncestor {
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub attrs: HashMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeEvent {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub at_ms: f64,
    #[serde(default)]
    pub current_time: f64,
    #[serde(default)]
    pub ready_state: u32,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub seeking: bool,
    #[serde(default)]
    pub network_state: u32,
    #[serde(default)]
    pub rate: f64,
    #[serde(default)]
    pub error_code: Option<i32>,
    #[serde(default)]
    pub buffered: Vec<Vec<f64>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeMediaSource {
    pub id: String,
    #[serde(default)]
    pub blob_url: Option<String>,
    #[serde(default)]
    pub created_at: f64,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub ready_state: String,
    #[serde(default)]
    pub element_ids: Vec<String>,
    #[serde(default)]
    pub source_buffers: Vec<ProbeSourceBuffer>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeSourceBuffer {
    pub id: String,
    #[serde(default)]
    pub mime: String,
    #[serde(default)]
    pub append_count: u32,
    #[serde(default)]
    pub appended_bytes: u64,
    #[serde(default)]
    pub appends: Vec<ProbeAppend>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeAppend {
    #[serde(default)]
    pub at_ms: f64,
    #[serde(default)]
    pub bytes: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeBlob {
    pub url: String,
    #[serde(default)]
    pub size: u64,
    #[serde(rename = "type", default)]
    pub mime: String,
    #[serde(default)]
    pub at_ms: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeCreatedUrl {
    pub url: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub media_source_id: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(rename = "type", default)]
    pub mime: Option<String>,
    #[serde(default)]
    pub at_ms: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeRevokedUrl {
    pub url: String,
    #[serde(default)]
    pub at_ms: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeFetch {
    pub url: String,
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub at_ms: f64,
    #[serde(default)]
    pub status: Option<u16>,
    #[serde(default)]
    pub content_length: Option<u64>,
    #[serde(default)]
    pub response_url: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeXhr {
    pub url: String,
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub at_ms: f64,
    #[serde(default)]
    pub status: Option<u16>,
    #[serde(default)]
    pub response_bytes: Option<u64>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeResource {
    pub name: String,
    #[serde(default)]
    pub initiator_type: Option<String>,
    #[serde(default)]
    pub start_time: f64,
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub transfer_size: f64,
    #[serde(default)]
    pub encoded_body_size: f64,
    #[serde(default)]
    pub decoded_body_size: f64,
    #[serde(default)]
    pub response_status: Option<u16>,
    #[serde(default)]
    pub domain_lookup_start: f64,
    #[serde(default)]
    pub domain_lookup_end: f64,
    #[serde(default)]
    pub connect_start: f64,
    #[serde(default)]
    pub connect_end: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeError {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub at_ms: f64,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeEme {
    #[serde(default)]
    pub api_present: bool,
    #[serde(default)]
    pub media_keys_present: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProbeStatus {
    pub instance: String,
    #[serde(default)]
    pub at_ms: f64,
    #[serde(default)]
    pub doc_url: String,
    #[serde(default)]
    pub visibility_state: String,
    #[serde(default)]
    pub gate: ProbeGate,
    #[serde(default)]
    pub elements: Vec<StatusElement>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StatusElement {
    pub id: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub ended: bool,
    #[serde(default)]
    pub current_time: f64,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub error_code: Option<i32>,
    #[serde(default)]
    pub has_media_keys: bool,
    #[serde(default)]
    pub rvfc_count: u32,
    #[serde(default)]
    pub first_presented_frames: Option<u64>,
    #[serde(default)]
    pub first_width: Option<u32>,
    #[serde(default)]
    pub first_height: Option<u32>,
    #[serde(default)]
    pub playing: bool,
    #[serde(default)]
    pub rejected: Vec<Option<String>>,
    #[serde(default)]
    pub ad_marked: bool,
    #[serde(default)]
    pub main_marked: bool,
    #[serde(default)]
    pub hint_ad: bool,
    #[serde(default)]
    pub hint_preview: bool,
    #[serde(default)]
    pub attempt: ProbeAttempt,
    #[serde(default)]
    pub timeline: StatusTimeline,
}

impl StatusElement {
    pub(super) fn first_frame_presented(&self) -> bool {
        self.attempt.first_playback_frame_ms().is_some()
            && self.attempt.first_width.unwrap_or(0) > 0
            && self.attempt.first_height.unwrap_or(0) > 0
    }

    pub(super) fn autoplay_rejected(&self) -> bool {
        self.rejected
            .iter()
            .flatten()
            .any(|name| name == "NotAllowedError")
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StatusTimeline {
    #[serde(default)]
    pub active_play_ms: f64,
    #[serde(default)]
    pub rebuffer_ms: f64,
    #[serde(default)]
    pub rebuffer_count: u32,
    #[serde(default)]
    pub has_played: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PlayResult {
    #[serde(default)]
    pub attempted: bool,
    #[serde(default)]
    pub already_playing: bool,
    #[serde(default)]
    pub clicked: bool,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DocumentState {
    #[serde(default)]
    pub href: String,
    #[serde(default)]
    pub ready_state: String,
    #[serde(default)]
    pub has_probe: bool,
}
