import json
from datetime import datetime, timedelta, timezone
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
CATALOG = json.loads((ROOT / "metrics.json").read_text())
DEFS = {metric["metric_id"]: metric for metric in CATALOG["metrics"]}
POLICIES = {policy["mode"]: policy for policy in CATALOG["modes"]}


def stamp(base, milliseconds=0):
    value = datetime.fromisoformat(base.replace("Z", "+00:00")) + timedelta(milliseconds=milliseconds)
    return value.isoformat(timespec="milliseconds").replace("+00:00", "Z")


def reason(code):
    return {"code": code}


def sample(metric_id, sample_id, status, value, code, start, finish):
    metric = DEFS[metric_id]
    record = {
        "sample_id": sample_id,
        "metric_id": metric_id,
        "definition_version": metric["version"],
        "status": status,
        "value": value,
        "unit": metric["unit"],
        "source": {
            "kind": metric["source_kind"],
            "name": "probe." + metric_id.replace(".", "_"),
            "version": None,
        },
        "precision_digits": metric["precision_digits"],
        "observed_window": {"started_at": stamp(start, 100), "ended_at": stamp(finish, -100)},
    }
    if code is not None:
        record["reason"] = reason(code)
    return record


def make_samples(label, sequence, mode, start, finish, select):
    policy = POLICIES[mode]
    samples = []
    for metric_id in policy["metric_ids"] + policy["deferred_metric_ids"]:
        if metric_id in policy["deferred_metric_ids"] and mode.endswith(".quick"):
            status, value, code = "not_collected", None, "window_closed"
        else:
            status, value, code = select(metric_id)
        samples.append(sample(metric_id, f"smp_{label}_{sequence}_{len(samples)}", status, value, code, start, finish))
    return samples


def observed_or_blocked(values, blocked):
    def select(metric_id):
        if metric_id in blocked:
            return "blocked", None, blocked[metric_id]
        return "observed", values[metric_id], None

    return select


def playback(state):
    return {
        "state": state,
        "play_success": state == "played",
        "ended": False,
        "canceled": False,
        "startup_evidence": "rvfc" if state == "played" else None,
    }


def event(at_ms, kind, detail=None, metric_ids=None):
    return {
        "at_ms": at_ms,
        "kind": kind,
        "source": {"kind": "player", "name": "probe.timeline", "version": None},
        "detail": detail,
        "metric_ids": metric_ids or [],
    }


def screenshot(artifact_id, start, finish):
    return {
        "artifact_id": artifact_id,
        "kind": "screenshot",
        "created_at": stamp(finish, -100),
        "captured_window": {"started_at": stamp(start, 100), "ended_at": stamp(finish, -100)},
        "visibility": "user",
        "media_type": "image/png",
        "storage_key": f"screenshots/{artifact_id}.png",
        "size_bytes": 2048,
        "sha256": "a" * 64,
        "requests": None,
    }


def request_summary(artifact_id, start, finish):
    return {
        "artifact_id": artifact_id,
        "kind": "request_summary",
        "created_at": stamp(finish, -100),
        "captured_window": {"started_at": stamp(start, 100), "ended_at": stamp(finish, -100)},
        "visibility": "restricted",
        "media_type": None,
        "storage_key": None,
        "size_bytes": None,
        "sha256": None,
        "requests": [
            {
                "request_id": "req-main",
                "status": 200,
                "bytes": 4096,
                "duration_ms": 321.5,
                "resource_type": "media",
            }
        ],
    }


def attempt(attempt_id, sequence, kind, previous, status, start, finish, samples, playback_value=None, error=None, validity="valid", invalid_reasons=None, artifacts=None, events=None):
    return {
        "attempt_id": attempt_id,
        "sequence": sequence,
        "kind": kind,
        "retry_of_attempt_id": previous,
        "status": status,
        "validity": validity,
        "invalid_reasons": invalid_reasons or [],
        "playback": playback_value,
        "started_at": start,
        "finished_at": finish,
        "error": error,
        "samples": samples,
        "artifacts": artifacts or [],
        "events": events or [],
    }


def item(item_id, target, repeat_index, attempts, platform=None):
    return {
        "item_id": item_id,
        "target": target,
        "platform": platform,
        "repeat_index": repeat_index,
        "latest_attempt_id": attempts[-1]["attempt_id"],
        "attempts": attempts,
    }


def coverage(numerator, denominator):
    return {
        "numerator": numerator,
        "denominator": denominator,
        "rate": numerator / denominator if denominator else None,
    }


def summarize_task(task, items):
    task = dict(task)
    execution = {"planned": len(items), "not_started": 0, "running": 0, "completed": 0, "failed": 0, "cancelled": 0}
    complete = 0
    counts = {"played": 0, "failed": 0, "blocked": 0, "not_started": 0}
    required = task["metric_ids"]
    for entry in items:
        if not entry["attempts"]:
            execution["not_started"] += 1
            continue
        latest = entry["attempts"][-1]
        execution[latest["status"]] += 1
        sample_by_metric = {sample["metric_id"]: sample for sample in latest["samples"]}
        accounted = all(
            metric_id in sample_by_metric and sample_by_metric[metric_id]["status"] in ("observed", "nullable", "unsupported")
            for metric_id in required
        )
        if latest["status"] == "completed" and latest["validity"] == "valid" and accounted:
            complete += 1
        if task["task_type"] == "video" and latest["validity"] == "valid":
            counts[latest["playback"]["state"]] += 1
    task["execution"] = execution
    task["completeness"] = coverage(complete, len(items))
    if task["task_type"] == "video":
        denominator = counts["played"] + counts["failed"]
        task["playback"] = {
            **counts,
            "denominator": denominator,
            "rate": counts["played"] / denominator if denominator else None,
        }
    else:
        task["playback"] = None
    return task


def make_task(task_id, task_type, mode, target, created, started, finished, items, repeat_count=1, max_attempts=1):
    task = {
        "task_id": task_id,
        "task_type": task_type,
        "mode": mode,
        "target_count": 1,
        "repeat_count": repeat_count,
        "max_attempts": max_attempts,
        "metric_ids": list(POLICIES[f"{task_type}.{mode}"]["metric_ids"]),
        "status": "completed",
        "created_at": created,
        "started_at": started,
        "finished_at": finished,
        "plan_id": None,
        "plan_run_id": None,
        "execution": None,
        "completeness": None,
        "playback": None,
    }
    task = summarize_task(task, items)
    return {"task": task, "items": items}


def failure(error_code, code):
    return {"code": error_code, "message": code}


def web_quick():
    base = "2026-01-01T00:00:00.000Z"
    task_id = "tsk_web_quick"
    item_id = "itm_web_quick_1"
    failed_start, failed_finish = stamp(base, 100), stamp(base, 1100)
    retry_start, retry_finish = stamp(base, 1200), stamp(base, 2200)
    values = {
        "website.dns_ms": 0.0, "website.tcp_ms": 0.0, "website.response_status": 200.0,
        "website.ttfb_ms": 0.0, "website.transfer_bytes": 0.0, "website.dom_content_loaded_ms": 25.4,
        "website.load_ms": 30.0, "website.fcp_ms": 12.3, "website.cls": 0.0,
        "website.lcp_ms": 88.9,
    }
    def first(metric_id):
        return "collection_failed", None, "timeout"
    def second(metric_id):
        if metric_id == "website.tls_ms":
            return "nullable", None, "connect_reused"
        return "observed", values[metric_id], None
    try1 = attempt(
        "att_web_quick_1_1", 1, "initial", None, "failed", failed_start, failed_finish,
        make_samples("web_quick_fail", 1, "website.quick", failed_start, failed_finish, first),
        error=failure("timeout", "collector exceeded run budget"),
        events=[event(0, "navigate_start"), event(900, "collect_timeout", "window expired")],
    )
    try2 = attempt(
        "att_web_quick_1_2", 2, "retry", try1["attempt_id"], "completed", retry_start, retry_finish,
        make_samples("web_quick_retry", 2, "website.quick", retry_start, retry_finish, second),
        events=[event(0, "navigate_start"), event(12.3, "first_frame", None, ["website.fcp_ms"])],
    )
    cancel_start, cancel_finish = stamp(base, 1200), stamp(base, 1700)
    def canceled(metric_id):
        return "not_collected", None, "canceled_partial"
    canceled_attempt = attempt(
        "att_web_quick_2_1", 1, "initial", None, "cancelled", cancel_start, cancel_finish,
        make_samples("web_quick_cancel", 1, "website.quick", cancel_start, cancel_finish, canceled),
        error=failure("canceled_by_user", "task cancelled during navigation"),
        validity="invalid",
        invalid_reasons=["canceled_partial"],
        events=[event(0, "navigate_start"), event(400, "canceled", "user cancelled")],
    )
    return make_task(
        task_id, "website", "quick", "http://example.test/cache", base, stamp(base, 100), stamp(base, 6000),
        [item(item_id, "http://example.test/cache", 1, [try1, try2]), item("itm_web_quick_2", "http://example.test/cache", 2, [canceled_attempt])],
        repeat_count=2, max_attempts=2,
    )


def web_full():
    base = "2026-01-01T00:00:02.000Z"
    start, finish = stamp(base, 100), stamp(base, 1100)
    values = {
        "website.dns_ms": 4.1, "website.tcp_ms": 11.2, "website.tls_ms": 21.5,
        "website.response_status": 200.0, "website.ttfb_ms": 40.0, "website.transfer_bytes": 0.0,
        "website.dom_content_loaded_ms": 120.0, "website.load_ms": 150.0,
    }
    blocked = {
        metric_id: "auth_required"
        for metric_id in POLICIES["website.full"]["metric_ids"]
        if metric_id not in values
    }
    blocked_attempt = attempt(
        "att_web_full_1_1", 1, "initial", None, "completed", start, finish,
        make_samples("web_full", 1, "website.full", start, finish, observed_or_blocked(values, blocked)),
        artifacts=[screenshot("art_web_full_shot", start, finish)],
        events=[event(0, "navigate_start"), event(600, "access_block", "account login wall")],
    )
    return make_task(
        "tsk_web_full", "website", "full", "https://secure.example.test/account",
        base, start, stamp(base, 2000), [item("itm_web_full_1", "https://secure.example.test/account", 1, [blocked_attempt])],
    )


def video_quick():
    base = "2026-01-01T00:00:03.000Z"
    failed_start, failed_finish = stamp(base, 100), stamp(base, 1100)
    retry_start, retry_finish = stamp(base, 1200), stamp(base, 2200)
    def failed(metric_id):
        return "collection_failed", None, "timeout"
    values = {
        "video.dns_ms": 0.0, "video.tcp_ms": 2.5, "video.http_status": 200.0,
        "video.startup_ms": 512.3, "video.media_payload_bytes": 4096.0,
        "video.manifest_bytes": 0.0, "video.segment_count": 1.0,
    }
    def succeeded(metric_id):
        return "observed", values[metric_id], None
    first = attempt(
        "att_video_quick_1_1", 1, "initial", None, "failed", failed_start, failed_finish,
        make_samples("video_quick_fail", 1, "video.quick", failed_start, failed_finish, failed),
        playback_value=playback("failed"),
        error=failure("timeout", "video collector exceeded run budget"),
        events=[event(0, "navigate_start"), event(900, "collect_timeout", "startup not observed")],
    )
    second = attempt(
        "att_video_quick_1_2", 2, "retry", first["attempt_id"], "completed", retry_start, retry_finish,
        make_samples("video_quick_retry", 2, "video.quick", retry_start, retry_finish, succeeded),
        playback_value=playback("played"),
        artifacts=[screenshot("art_video_quick_shot", retry_start, retry_finish), request_summary("art_video_quick_requests", retry_start, retry_finish)],
        events=[event(0, "navigate_start"), event(120, "player_ready"), event(512.3, "first_frame", None, ["video.startup_ms"])],
    )
    return make_task(
        "tsk_video_quick", "video", "quick", "https://video.example.test/watch/42",
        base, failed_start, stamp(base, 6000), [item("itm_video_quick_1", "https://video.example.test/watch/42", 1, [first, second], "generic")],
        max_attempts=2,
    )


def video_full():
    base = "2026-01-01T00:00:04.000Z"
    start, finish = stamp(base, 100), stamp(base, 1100)
    values = {
        "video.dns_ms": 0.0, "video.tcp_ms": 1.9, "video.http_status": 200.0,
        "video.media_payload_bytes": 0.0, "video.manifest_bytes": 128.0, "video.segment_count": 0.0,
        "video.rebuffer_count": 0.0, "video.rebuffer_ms": 0.0, "video.active_play_ms": 0.0,
        "video.rebuffer_ratio": 0.0, "video.width_px": 1920.0, "video.height_px": 1080.0,
        "video.declared_bitrate_bytes_per_second": 750000.0,
    }
    def select(metric_id):
        if metric_id == "video.startup_ms":
            return "blocked", None, "policy_blocked"
        if metric_id in ("video.download_rate_bytes_per_second", "video.duration_ms"):
            return "not_collected", None, "window_closed"
        if metric_id == "video.observed_fps":
            return "unsupported", None, "drm_protected"
        if metric_id == "video.decoded_frames":
            return "unsupported", None, "drm_protected"
        if metric_id == "video.dropped_frames":
            return "unsupported", None, "not_exposed"
        return "observed", values[metric_id], None
    blocked_attempt = attempt(
        "att_video_full_1_1", 1, "initial", None, "completed", start, finish,
        make_samples("video_full", 1, "video.full", start, finish, select),
        playback_value=playback("blocked"),
        artifacts=[request_summary("art_video_full_requests", start, finish)],
        events=[event(0, "navigate_start"), event(180, "player_ready"), event(700, "access_block", "DRM policy blocked playback")],
    )
    return make_task(
        "tsk_video_full", "video", "full", "https://drm.example.test/watch/7",
        base, start, stamp(base, 61000), [item("itm_video_full_1", "https://drm.example.test/watch/7", 1, [blocked_attempt], "unknown")],
    )


TASKS = [web_quick(), web_full(), video_quick(), video_full()]


def definitions_for(task):
    return [{"metric_id": metric_id, "version": DEFS[metric_id]["version"]} for metric_id in task["metric_ids"]]


def aggregate(task, metric_id, aggregation, samples):
    metric = DEFS[metric_id]
    counts = {key: 0 for key in ("observed", "nullable", "not_collected", "unsupported", "collection_failed", "blocked")}
    for entry in samples:
        counts[entry["status"]] += 1
    observed = [entry["value"] for entry in samples if entry["status"] == "observed"]
    denominator = len(observed)
    if aggregation == "success_ratio":
        success = sum(1 for value in observed if metric["success_when"]["lower"] <= value <= metric["success_when"]["upper"])
        numerator = success
        value = round(success / denominator, 4) if denominator else None
    else:
        numerator = sum(observed)
        if not denominator:
            value = None
        elif aggregation == "mean":
            value = round(numerator / denominator, metric["precision_digits"])
        elif aggregation == "sum":
            value = round(numerator, metric["precision_digits"])
        elif aggregation == "min":
            value = min(observed)
        else:
            value = max(observed)
    if denominator:
        status = "observed"
    else:
        status = next((state for state in ("collection_failed", "blocked", "not_collected", "unsupported", "nullable") if counts[state]), "no_data")
    return {
        "metric_id": metric_id,
        "definition_version": metric["version"],
        "unit": "ratio" if aggregation == "success_ratio" else metric["unit"],
        "aggregation": aggregation,
        "value": value,
        "numerator": numerator,
        "denominator": denominator,
        "status": status,
        "counts": counts,
    }


def build_overview():
    query = {
        "from": "2026-01-01T00:00:00.000Z",
        "to": "2026-01-01T01:00:00.000Z",
        "timezone": "Asia/Shanghai",
        "granularity": "total",
        "dimensions": ["target", "task_type", "mode", "platform"],
        "metrics": [
            {"metric_id": "website.response_status", "aggregation": "success_ratio"},
            {"metric_id": "website.lcp_ms", "aggregation": "mean"},
            {"metric_id": "video.http_status", "aggregation": "success_ratio"},
            {"metric_id": "video.startup_ms", "aggregation": "mean"},
            {"metric_id": "video.manifest_bytes", "aggregation": "sum"},
        ],
        "filters": {},
        "comparison": "previous_period",
        "anomaly_rule": {"minimum_denominator": 2, "relative_change_threshold": 0.2},
    }
    series = []
    anomalies = []
    ordered = sorted(TASKS, key=lambda result: (result["task"]["task_type"], result["task"]["mode"], result["items"][0]["target"]))
    for result in ordered:
        task = result["task"]
        samples_by_metric = {}
        evidence_by_metric = {}
        for item_entry in result["items"]:
            latest = item_entry["attempts"][-1]
            if latest["validity"] != "valid":
                continue
            for sample_entry in latest["samples"]:
                samples_by_metric.setdefault(sample_entry["metric_id"], []).append(sample_entry)
                evidence_by_metric.setdefault(sample_entry["metric_id"], []).append((task["task_id"], item_entry["item_id"], latest["attempt_id"], sample_entry["sample_id"], sample_entry["status"]))
        aggregates = []
        for selection in query["metrics"]:
            metric_id = selection["metric_id"]
            if not DEFS[metric_id]["modes"] or f"{task['task_type']}.{task['mode']}" not in DEFS[metric_id]["modes"]:
                continue
            record = aggregate(task, metric_id, selection["aggregation"], samples_by_metric.get(metric_id, []))
            aggregates.append(record)
            if record["status"] in ("collection_failed", "blocked", "not_collected", "no_data") and sum(record["counts"].values()) > 0:
                chosen = next(entry for entry in evidence_by_metric[metric_id] if entry[4] == record["status"])
                anomalies.append({
                    "kind": record["status"], "metric_id": metric_id, "bucket_start": None,
                    "dimensions": {key: task[key] for key in ("task_type", "mode")} | {"target": result["items"][0]["target"], "platform": result["items"][0]["platform"]},
                    "baseline": None, "current": record["value"],
                    "evidence": [{"task_id": chosen[0], "item_id": chosen[1], "attempt_id": chosen[2], "sample_id": chosen[3]}],
                })
        series.append({
            "bucket_start": None,
            "dimensions": {"task_type": task["task_type"], "mode": task["mode"], "target": result["items"][0]["target"], "platform": result["items"][0]["platform"]},
            "aggregates": aggregates,
            "completeness": task["completeness"],
            "playback": task["playback"],
            "execution": task["execution"],
        })
        if task["completeness"]["rate"] != 1.0:
            candidate = next((entry for entry in result["items"] if entry["attempts"][-1]["status"] != "completed" or entry["attempts"][-1]["validity"] != "valid"), result["items"][0])
            latest = candidate["attempts"][-1]
            anomalies.append({
                "kind": "no_data", "metric_id": None, "bucket_start": None,
                "dimensions": {"task_type": task["task_type"], "mode": task["mode"], "target": candidate["target"], "platform": candidate["platform"]},
                "baseline": None, "current": None,
                "evidence": [{"task_id": task["task_id"], "item_id": candidate["item_id"], "attempt_id": latest["attempt_id"], "sample_id": None}],
            })
    return {
        "generated_at": "2026-01-01T01:01:00.000Z",
        "query": query,
        "series": series,
        "comparison": ({"from": "2025-12-31T23:00:00.000Z", "to": "2026-01-01T00:00:00.000Z", "series": []} if query["comparison"] == "previous_period" else None),
        "anomalies": anomalies,
    }


def context(result, item_entry, attempt_entry):
    task = result["task"]
    return {
        "task_id": task["task_id"], "task_type": task["task_type"], "mode": task["mode"],
        "platform": item_entry["platform"],
        "plan_id": task["plan_id"], "plan_run_id": task["plan_run_id"],
        "target": item_entry["target"], "repeat_index": item_entry["repeat_index"],
        "item_id": item_entry["item_id"], "attempt_id": attempt_entry["attempt_id"],
        "attempt_sequence": attempt_entry["sequence"], "attempt_kind": attempt_entry["kind"],
        "attempt_status": attempt_entry["status"], "validity": attempt_entry["validity"],
        "playback_state": attempt_entry["playback"]["state"] if attempt_entry["playback"] else None,
    }


def build_export():
    lines = []
    counts = {"tasks": len(TASKS), "items": 0, "attempts": 0, "samples": 0, "artifacts": 0}
    rows = []
    for result in sorted(TASKS, key=lambda entry: entry["task"]["task_id"]):
        for item_entry in result["items"]:
            counts["items"] += 1
            for attempt_entry in item_entry["attempts"]:
                counts["attempts"] += 1
                ctx = context(result, item_entry, attempt_entry)
                for sample_entry in sorted(attempt_entry["samples"], key=lambda entry: entry["sample_id"]):
                    counts["samples"] += 1
                    rows.append({"kind": "metric", "export_version": "1.0.0", "context": ctx, "sample_id": sample_entry["sample_id"], "metric_id": sample_entry["metric_id"], "definition_version": sample_entry["definition_version"], "status": sample_entry["status"], "value": sample_entry["value"], "unit": sample_entry["unit"], "source": sample_entry["source"], "precision_digits": sample_entry["precision_digits"], "observed_window": sample_entry["observed_window"], "reason": sample_entry.get("reason")})
                for artifact in sorted(attempt_entry["artifacts"], key=lambda entry: entry["artifact_id"]):
                    counts["artifacts"] += 1
                    rows.append({"kind": "artifact", "export_version": "1.0.0", "context": ctx, "artifact": artifact})
    metrics = sorted({(row["metric_id"], row["definition_version"]) for row in rows if row["kind"] == "metric"})
    lines.append({"kind": "export_header", "export_version": "1.0.0", "generated_at": "2026-01-01T01:02:00.000Z", "scope": {"kind": "task", "id": "tsk_video_quick"}, "catalog_version": CATALOG["catalog_version"], "selected_metrics": [{"metric_id": metric_id, "version": version} for metric_id, version in metrics], "task_ids": sorted(result["task"]["task_id"] for result in TASKS), "counts": counts})
    for result in sorted(TASKS, key=lambda entry: entry["task"]["task_id"]):
        lines.append({"kind": "task_summary", "export_version": "1.0.0", "task": result["task"]})
    lines.extend(sorted(rows, key=lambda row: (row["kind"], row.get("context", {}).get("task_id", ""), row.get("context", {}).get("attempt_id", ""), row.get("sample_id", row.get("artifact", {}).get("artifact_id", "")))))
    return lines


def build_api(overview, export):
    video_quick = next(result for result in TASKS if result["task"]["task_id"] == "tsk_video_quick")
    screenshot_row = next(row for row in export if row["kind"] == "artifact" and row["artifact"]["kind"] == "screenshot")
    plan = {"plan_id": "pln_contract", "name": "每日音视频", "enabled": True, "schedule": {"cron": "0 8 * * *", "timezone": "Asia/Shanghai"}, "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"}
    run = {"plan_run_id": "run_contract", "plan_id": "pln_contract", "trigger": "manual", "status": "completed", "scheduled_at": None, "started_at": "2026-01-01T00:00:00.000Z", "finished_at": "2026-01-01T00:00:07.000Z", "created_at": "2026-01-01T00:00:00.000Z", "task_ids": ["tsk_video_quick"]}
    event = {"sequence": 7, "occurred_at": "2026-01-01T00:00:06.000Z", "type": "task.finished", "task_id": "tsk_video_quick", "plan_id": None, "plan_run_id": None, "item_id": None, "attempt_id": None, "sample_id": None, "payload": {"status": "completed", "error_code": None}}
    legacy = {"legacy_task_id": "old-web", "task_type": "website", "status": "completed", "created_at": "2025-01-01T00:00:00Z", "started_at": "2025-01-01T00:00:01Z", "finished_at": "2025-01-01T00:00:02Z", "config": {"repeat_count": 3}, "result": {"kind": "website_result", "rows": [{"id": "old-w-row", "url": "https://legacy.example.test", "load_event_ms": 123.5, "test_count": 3}]}, "logs": [{"level": "info", "message": "old run finished", "created_at": "2025-01-01T00:00:02Z"}], "read_only": True, "semantics": {"aggregation": "legacy_preaggregated", "repeat_count": 3, "retry_visible": False}}
    task_detail = {
        "task": video_quick["task"],
        "metric_definitions": [DEFS[metric_id] for metric_id in video_quick["task"]["metric_ids"]],
        "items": [{"item_id": entry["item_id"], "target": entry["target"], "platform": entry["platform"], "repeat_index": entry["repeat_index"], "latest_attempt_id": entry["latest_attempt_id"], "attempt_ids": [attempt_entry["attempt_id"] for attempt_entry in entry["attempts"]]} for entry in video_quick["items"]],
    }
    result_set = {"scope": "task", "scope_id": "tsk_video_quick", "generated_at": "2026-01-01T00:00:07.000Z", "definitions": definitions_for(video_quick["task"]), "summary": {"execution": video_quick["task"]["execution"], "completeness": video_quick["task"]["completeness"], "playback": video_quick["task"]["playback"]}, "tasks": [video_quick]}
    return [
        {"schema": "urn:netpulse:contract:task:1.0.0#/$defs/CreateTaskRequest", "value": {"task_type": "video", "mode": "quick", "targets": ["https://video.example.test/watch/42"], "repeat_count": 1, "max_attempts": 2}},
        {"schema": "urn:netpulse:contract:task:1.0.0#/$defs/RetryTaskRequest", "value": {"item_ids": ["itm_video_quick_1"]}},
        {"schema": "urn:netpulse:contract:task:1.0.0#/$defs/PlanCreateRequest", "value": {"name": "每日音视频", "enabled": True, "schedule": {"cron": "0 8 * * *", "timezone": "Asia/Shanghai"}, "items": [{"task_type": "video", "mode": "quick", "target": "https://video.example.test/watch/42", "repeat_count": 1, "max_attempts": 2}]}},
        {"schema": "urn:netpulse:contract:task:1.0.0#/$defs/PlanRunCreateRequest", "value": {"trigger": "manual"}},
        {"schema": "urn:netpulse:contract:overview:1.0.0#/$defs/OverviewQuery", "value": overview["query"]},
        {"schema": "urn:netpulse:contract:api:2.0.0#/$defs/TaskDetailResponse", "value": {"request_id": "req_contract", "data": task_detail}},
        {"schema": "urn:netpulse:contract:api:2.0.0#/$defs/ResultSetResponse", "value": {"request_id": "req_contract", "data": result_set}},
        {"schema": "urn:netpulse:contract:api:2.0.0#/$defs/PlanDetailResponse", "value": {"request_id": "req_contract", "data": {"plan": plan, "items": [{"plan_item_id": "pit_contract", "task_type": "video", "mode": "quick", "target": "https://video.example.test/watch/42", "repeat_count": 1, "max_attempts": 2, "metric_ids": video_quick["task"]["metric_ids"], "order_index": 0}]}}},
        {"schema": "urn:netpulse:contract:api:2.0.0#/$defs/PlanRunPageResponse", "value": {"request_id": "req_contract", "data": {"items": [run], "page": 1, "page_size": 20, "total": 1}}},
        {"schema": "urn:netpulse:contract:api:2.0.0#/$defs/OverviewResponse", "value": {"request_id": "req_contract", "data": overview}},
        {"schema": "urn:netpulse:contract:api:2.0.0#/$defs/EventsResponse", "value": {"request_id": "req_contract", "data": {"events": [event], "next_cursor": "cur_7", "has_more": False}}},
        {"schema": "urn:netpulse:contract:api:2.0.0#/$defs/MetricsResponse", "value": {"request_id": "req_contract", "data": {"catalog_version": CATALOG["catalog_version"], "modes": CATALOG["modes"], "metrics": CATALOG["metrics"]}}},
        {"schema": "urn:netpulse:contract:api:2.0.0#/$defs/LegacyResponse", "value": {"request_id": "req_contract", "data": legacy}},
        {"schema": "urn:netpulse:contract:api:2.0.0#/$defs/ErrorBody", "value": {"request_id": "req_contract", "error": {"code": "conflict", "message": "attempt has already finished", "retryable": False}}},
    ]


def main():
    output = ROOT / "samples"
    output.mkdir(exist_ok=True)
    (output / "tasks.json").write_text(json.dumps({"tasks": TASKS}, ensure_ascii=False, indent=2) + "\n")
    overview = build_overview()
    (output / "overview.json").write_text(json.dumps(overview, ensure_ascii=False, indent=2) + "\n")
    export = build_export()
    (output / "export.jsonl").write_text("".join(json.dumps(row, ensure_ascii=False, separators=(",", ":")) + "\n" for row in export))
    (output / "api.json").write_text(json.dumps({"examples": build_api(overview, export)}, ensure_ascii=False, indent=2) + "\n")


if __name__ == "__main__":
    main()
