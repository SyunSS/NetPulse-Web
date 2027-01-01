CREATE TABLE IF NOT EXISTS v2_legacy_task_snapshot (
    legacy_task_id TEXT PRIMARY KEY,
    task_type TEXT NOT NULL,
    status TEXT NOT NULL,
    config_raw TEXT NOT NULL,
    created_at TEXT NOT NULL,
    started_at TEXT,
    finished_at TEXT,
    snapshot_at TEXT NOT NULL,
    result_kind TEXT,
    result_rows_json TEXT NOT NULL CHECK (json_valid(result_rows_json)),
    logs_json TEXT NOT NULL CHECK (json_valid(logs_json))
);

CREATE TABLE IF NOT EXISTS v2_legacy_import (
    legacy_task_id TEXT PRIMARY KEY,
    imported_at TEXT NOT NULL
);

INSERT OR IGNORE INTO v2_legacy_task_snapshot (
    legacy_task_id, task_type, status, config_raw, created_at, started_at, finished_at,
    snapshot_at, result_kind, result_rows_json, logs_json
)
SELECT
    t.id,
    t.task_type,
    t.status,
    t.config,
    t.created_at,
    t.started_at,
    t.finished_at,
    strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
    CASE t.task_type
        WHEN 'website' THEN 'website_result'
        WHEN 'video' THEN 'video_result'
        WHEN 'download' THEN 'download_result'
        WHEN 'ping' THEN 'ping_result'
    END,
    CASE t.task_type
        WHEN 'website' THEN (
            SELECT COALESCE(json_group_array(json_object(
                'id', r.id, 'url', r.url, 'dns_time_ms', r.dns_time_ms, 'dns_success', r.dns_success,
                'tcp_time_ms', r.tcp_time_ms, 'tls_time_ms', r.tls_time_ms, 'http_status', r.http_status,
                'ttfb_ms', r.ttfb_ms, 'fp_ms', r.fp_ms, 'fcp_ms', r.fcp_ms,
                'dom_content_loaded_ms', r.dom_content_loaded_ms, 'load_event_ms', r.load_event_ms,
                'page_open_time_ms', r.page_open_time_ms, 'first_paint_ms', r.first_paint_ms,
                'resource_count', r.resource_count, 'resource_total_size', r.resource_total_size,
                'final_url', r.final_url, 'page_title', r.page_title, 'screenshot_path', r.screenshot_path,
                'error_msg', r.error_msg, 'test_count', r.test_count, 'created_at', r.created_at,
                'html_size', r.html_size, 'css_size', r.css_size, 'js_size', r.js_size,
                'image_size', r.image_size, 'font_size', r.font_size, 'total_requests', r.total_requests,
                'failed_requests', r.failed_requests, 'lcp_ms', r.lcp_ms, 'cls', r.cls,
                'tti_ms', r.tti_ms, 'site_size_kb', r.site_size_kb, 'avg_speed_kbps', r.avg_speed_kbps,
                'total_speed_kbps', r.total_speed_kbps, 'first_screen_ratio', r.first_screen_ratio
            )), '[]') FROM website_result r WHERE r.task_id = t.id
        )
        WHEN 'video' THEN (
            SELECT COALESCE(json_group_array(json_object(
                'id', r.id, 'url', r.url, 'platform', r.platform, 'dns_time_ms', r.dns_time_ms,
                'dns_success', r.dns_success, 'tcp_time_ms', r.tcp_time_ms,
                'http_response_ms', r.http_response_ms, 'first_play_time_ms', r.first_play_time_ms,
                'buffer_count', r.buffer_count, 'total_buffer_time_ms', r.total_buffer_time_ms,
                'buffer_rate', r.buffer_rate, 'play_success', r.play_success,
                'video_download_speed', r.video_download_speed, 'video_size', r.video_size,
                'video_duration_ms', r.video_duration_ms, 'dropped_frames', r.dropped_frames,
                'decoded_frames', r.decoded_frames, 'screenshot_path', r.screenshot_path,
                'page_title', r.page_title, 'error_msg', r.error_msg, 'test_count', r.test_count,
                'created_at', r.created_at, 'trigger_method', r.trigger_method,
                'stutter_count', r.stutter_count, 'stutter_duration_ms', r.stutter_duration_ms,
                'play_duration_sec', r.play_duration_sec, 'stutter_ratio', r.stutter_ratio,
                'video_width', r.video_width, 'video_height', r.video_height,
                'video_duration_sec', r.video_duration_sec
            )), '[]') FROM video_result r WHERE r.task_id = t.id
        )
        WHEN 'download' THEN (
            SELECT COALESCE(json_group_array(json_object(
                'id', r.id, 'url', r.url, 'dns_time_ms', r.dns_time_ms, 'dns_success', r.dns_success,
                'tcp_time_ms', r.tcp_time_ms, 'download_speed', r.download_speed,
                'avg_speed', r.avg_speed, 'peak_speed', r.peak_speed,
                'download_time_ms', r.download_time_ms, 'file_size', r.file_size,
                'success', r.success, 'error_msg', r.error_msg, 'test_count', r.test_count,
                'created_at', r.created_at
            )), '[]') FROM download_result r WHERE r.task_id = t.id
        )
        WHEN 'ping' THEN (
            SELECT COALESCE(json_group_array(json_object(
                'id', r.id, 'host', r.host, 'avg_latency_ms', r.avg_latency_ms,
                'packet_loss_rate', r.packet_loss_rate, 'jitter_ms', r.jitter_ms,
                'success', r.success, 'error_msg', r.error_msg, 'method', r.method,
                'test_count', r.test_count, 'created_at', r.created_at
            )), '[]') FROM ping_result r WHERE r.task_id = t.id
        )
        ELSE '[]'
    END,
    (
        SELECT COALESCE(json_group_array(json_object(
            'level', l.level, 'message', l.message, 'created_at', l.created_at
        )), '[]') FROM task_log l WHERE l.task_id = t.id
    )
FROM test_task t
WHERE NOT EXISTS (
    SELECT 1 FROM v2_legacy_task_snapshot s WHERE s.legacy_task_id = t.id
);

INSERT OR IGNORE INTO v2_legacy_import (legacy_task_id, imported_at)
SELECT legacy_task_id, snapshot_at FROM v2_legacy_task_snapshot;
