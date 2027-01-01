import json
from collections import defaultdict
from datetime import datetime, timedelta
from pathlib import Path

from jsonschema import Draft202012Validator
from referencing import Registry, Resource


ROOT = Path(__file__).resolve().parent
SCHEMAS = {path.name: json.loads(path.read_text()) for path in ROOT.glob("*.schema.json")}
STORE = {schema["$id"]: schema for schema in SCHEMAS.values()}
REGISTRY = Registry().with_resources([(key, Resource.from_contents(value)) for key, value in STORE.items()])
CATALOG = json.loads((ROOT / "metrics.json").read_text())
DEFS = {metric["metric_id"]: metric for metric in CATALOG["metrics"]}
POLICIES = {policy["mode"]: policy for policy in CATALOG["modes"]}
STATUS_ORDER = ("observed", "nullable", "not_collected", "unsupported", "collection_failed", "blocked")


def validate(uri, value):
    schema = {"$schema": "https://json-schema.org/draft/2020-12/schema", "$ref": uri}
    Draft202012Validator(schema, registry=REGISTRY, format_checker=Draft202012Validator.FORMAT_CHECKER).validate(value)


def parse(value):
    if not value.endswith("Z"):
        raise AssertionError(value)
    return datetime.fromisoformat(value.replace("Z", "+00:00"))


def coverage(numerator, denominator):
    return {"numerator": numerator, "denominator": denominator, "rate": numerator / denominator if denominator else None}


def playback_summary(items):
    counts = {"played": 0, "failed": 0, "blocked": 0, "not_started": 0}
    for entry in items:
        if entry["attempts"]:
            latest = entry["attempts"][-1]
            if latest["validity"] == "valid":
                counts[latest["playback"]["state"]] += 1
    denominator = counts["played"] + counts["failed"]
    return {**counts, "denominator": denominator, "rate": counts["played"] / denominator if denominator else None}


def summarize(task, items):
    execution = {"planned": len(items), "not_started": 0, "running": 0, "completed": 0, "failed": 0, "cancelled": 0}
    complete = 0
    for entry in items:
        if not entry["attempts"]:
            execution["not_started"] += 1
            continue
        latest = entry["attempts"][-1]
        execution[latest["status"]] += 1
        by_metric = {sample["metric_id"]: sample for sample in latest["samples"]}
        accounted = all(
            metric_id in by_metric and by_metric[metric_id]["status"] in ("observed", "nullable", "unsupported")
            for metric_id in task["metric_ids"]
        )
        if latest["status"] == "completed" and latest["validity"] == "valid" and accounted:
            complete += 1
    return {
        "execution": execution,
        "completeness": coverage(complete, len(items)),
        "playback": playback_summary(items) if task["task_type"] == "video" else None,
    }


def check_sample(sample, task, attempt, metric):
    validate("urn:netpulse:contract:metrics:1.0.0#/$defs/Sample", sample)
    assert sample["metric_id"] == metric["metric_id"]
    assert sample["definition_version"] == metric["version"]
    assert sample["unit"] == metric["unit"]
    assert sample["precision_digits"] == metric["precision_digits"]
    assert sample["source"]["kind"] == metric["source_kind"]
    if sample["status"] == "observed":
        assert "reason" not in sample
        value = sample["value"]
        assert value >= metric["minimum"]
        if metric["unit"] in ("byte", "count"):
            assert value <= 9007199254740991
        if metric["maximum"] is not None:
            assert value <= metric["maximum"]
        if metric["value_type"] == "integer":
            assert value.is_integer()
        assert round(value, metric["precision_digits"]) == value
    else:
        assert sample["value"] is None and sample["reason"] is not None
        if sample["status"] == "nullable":
            assert metric["nullable"]
    start, end = parse(sample["observed_window"]["started_at"]), parse(sample["observed_window"]["ended_at"])
    assert parse(attempt["started_at"]) <= start <= end
    if attempt["finished_at"]:
        assert end <= parse(attempt["finished_at"])


def check_task_results(result):
    validate("urn:netpulse:contract:result:1.0.0#/$defs/TaskResults", result)
    task, items = result["task"], result["items"]
    mode = f"{task['task_type']}.{task['mode']}"
    policy = POLICIES[mode]
    assert 1 <= task["repeat_count"] <= 100 and 1 <= task["max_attempts"] <= 100
    assert set(task["metric_ids"]) <= set(policy["metric_ids"])
    assert len(task["metric_ids"]) == len(set(task["metric_ids"]))
    assert len(items) == task["target_count"] * task["repeat_count"]
    groups = defaultdict(list)
    for entry in items:
        if task["task_type"] == "video":
            assert isinstance(entry["platform"], str) and entry["platform"]
        else:
            assert entry["platform"] is None
        groups[entry["target"]].append(entry["repeat_index"])
    assert len(groups) == task["target_count"]
    for repeats in groups.values():
        assert sorted(repeats) == list(range(1, task["repeat_count"] + 1))
    seen_attempts, seen_samples, seen_artifacts = set(), set(), set()
    for entry in items:
        entries = entry["attempts"]
        assert entry["latest_attempt_id"] == (entries[-1]["attempt_id"] if entries else None)
        for index, attempt in enumerate(entries):
            assert attempt["sequence"] == index + 1
            assert (attempt["kind"] == "initial") == (index == 0)
            if index:
                assert attempt["retry_of_attempt_id"] == entries[index - 1]["attempt_id"]
            else:
                assert attempt["retry_of_attempt_id"] is None
            assert attempt["attempt_id"] not in seen_attempts
            seen_attempts.add(attempt["attempt_id"])
            assert len(entries) <= task["max_attempts"]
            if attempt["status"] == "completed":
                assert attempt["error"] is None
            if attempt["status"] == "failed":
                assert attempt["error"] is not None
            if attempt["status"] == "cancelled":
                assert attempt["error"]["code"] == "canceled_by_user"
                assert attempt["validity"] == "invalid" and "canceled_partial" in attempt["invalid_reasons"]
            if attempt["validity"] == "valid":
                assert not attempt["invalid_reasons"]
            else:
                assert attempt["invalid_reasons"]
            times = [event["at_ms"] for event in attempt["events"]]
            assert times == sorted(times)
            if task["task_type"] == "video":
                assert attempt["playback"] is not None
                state = attempt["playback"]["state"]
                assert attempt["playback"]["play_success"] == (state == "played")
                assert not (attempt["playback"]["ended"] and attempt["playback"]["canceled"])
                if state == "played":
                    assert attempt["playback"]["startup_evidence"] in ("rvfc", "loadeddata")
                if state in ("blocked", "not_started"):
                    assert attempt["playback"]["startup_evidence"] is None
            else:
                assert attempt["playback"] is None
            metric_seen = set()
            for sample in attempt["samples"]:
                assert sample["sample_id"] not in seen_samples
                seen_samples.add(sample["sample_id"])
                metric_id = sample["metric_id"]
                assert metric_id not in metric_seen
                metric_seen.add(metric_id)
                assert metric_id in task["metric_ids"] or (
                    metric_id in policy["deferred_metric_ids"]
                    and sample["status"] == "not_collected"
                    and sample["reason"]["code"] == "window_closed"
                )
                check_sample(sample, task, attempt, DEFS[metric_id])
            if attempt["status"] != "running":
                assert set(task["metric_ids"]) <= metric_seen
            for artifact in attempt["artifacts"]:
                assert artifact["artifact_id"] not in seen_artifacts
                seen_artifacts.add(artifact["artifact_id"])
                assert parse(artifact["created_at"]) >= parse(attempt["started_at"])
                assert parse(attempt["started_at"]) <= parse(artifact["captured_window"]["started_at"]) <= parse(artifact["captured_window"]["ended_at"]) <= parse(attempt["finished_at"])
    computed = summarize(task, items)
    for key in ("execution", "completeness", "playback"):
        assert task[key] == computed[key], (task["task_id"], key, task[key], computed[key])


def aggregate(task, metric_id, aggregation, samples):
    metric = DEFS[metric_id]
    counts = {status: 0 for status in STATUS_ORDER}
    for sample in samples:
        counts[sample["status"]] += 1
    observed = [sample["value"] for sample in samples if sample["status"] == "observed"]
    denominator = len(observed)
    if aggregation == "success_ratio":
        assert metric["success_when"] is not None
        numerator = sum(metric["success_when"]["lower"] <= value <= metric["success_when"]["upper"] for value in observed)
        value = round(numerator / denominator, 4) if denominator else None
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
        "metric_id": metric_id, "definition_version": metric["version"], "unit": "ratio" if aggregation == "success_ratio" else metric["unit"],
        "aggregation": aggregation, "value": value, "numerator": numerator, "denominator": denominator,
        "status": status, "counts": counts,
    }


def dimension_key(task, entry, dimensions):
    values = {"target": entry["target"], "task_type": task["task_type"], "mode": task["mode"], "plan_id": task["plan_id"], "platform": entry["platform"]}
    return tuple((key, values[key]) for key in dimensions)


def check_overview(overview, tasks):
    validate("urn:netpulse:contract:overview:1.0.0#/$defs/Overview", overview)
    query = overview["query"]
    start, end = parse(query["from"]), parse(query["to"])
    assert start < end
    for selection in query["metrics"]:
        metric = DEFS[selection["metric_id"]]
        assert selection["aggregation"] in metric["aggregations"]
        if selection["aggregation"] == "success_ratio":
            assert metric["success_when"] is not None
    eligible = []
    for result in tasks:
        task = result["task"]
        finished = parse(task["finished_at"])
        if task["status"] in ("completed", "failed", "cancelled") and start <= finished < end:
            filters = query["filters"]
            if filters.get("task_types") and task["task_type"] not in filters["task_types"]:
                continue
            if filters.get("modes") and task["mode"] not in filters["modes"]:
                continue
            if filters.get("plan_ids") and task["plan_id"] not in filters["plan_ids"]:
                continue
            eligible.append(result)
    series = {}
    for result in eligible:
        task = result["task"]
        for item_entry in result["items"]:
            filters = query["filters"]
            if filters.get("targets") and item_entry["target"] not in filters["targets"]:
                continue
            if filters.get("platforms") and item_entry["platform"] not in filters["platforms"]:
                continue
            key = dimension_key(task, item_entry, query["dimensions"])
            bucket = None
            series.setdefault((bucket, key), []).append((result, item_entry))
    assert len(overview["series"]) == len(series)
    for actual in overview["series"]:
        dimensions = tuple((key, actual["dimensions"][key]) for key in query["dimensions"])
        grouped = series[(actual["bucket_start"], dimensions)]
        tasks_here = list({result["task"]["task_id"]: result["task"] for result, _ in grouped}.values())
        execution = {"planned": 0, "not_started": 0, "running": 0, "completed": 0, "failed": 0, "cancelled": 0}
        complete_num, complete_den = 0, 0
        played = failed = blocked = not_started = 0
        for result, entry in grouped:
            task = result["task"]
            execution["planned"] += 1
            complete_den += 1
            if not entry["attempts"]:
                execution["not_started"] += 1
                continue
            latest = entry["attempts"][-1]
            execution[latest["status"]] += 1
            by_metric = {sample["metric_id"]: sample for sample in latest["samples"]}
            if latest["status"] == "completed" and latest["validity"] == "valid" and all(
                metric_id in by_metric and by_metric[metric_id]["status"] in ("observed", "nullable", "unsupported")
                for metric_id in task["metric_ids"]
            ):
                complete_num += 1
            if task["task_type"] == "video" and latest["validity"] == "valid":
                state = latest["playback"]["state"]
                if state == "played":
                    played += 1
                elif state == "failed":
                    failed += 1
                elif state == "blocked":
                    blocked += 1
                else:
                    not_started += 1
        assert actual["execution"] == execution
        assert actual["completeness"] == coverage(complete_num, complete_den)
        if any(task["playback"] is not None for task in tasks_here):
            denominator = played + failed
            assert actual["playback"] == {"played": played, "failed": failed, "blocked": blocked, "not_started": not_started, "denominator": denominator, "rate": played / denominator if denominator else None}
        else:
            assert actual["playback"] is None
        expected_aggregates = []
        for selection in query["metrics"]:
            metric_id = selection["metric_id"]
            applicable = any(f"{task['task_type']}.{task['mode']}" in DEFS[metric_id]["modes"] for task in tasks_here)
            if not applicable:
                continue
            samples = []
            for _, item_entry in grouped:
                latest = item_entry["attempts"][-1]
                if latest["validity"] != "valid":
                    continue
                samples.extend(sample for sample in latest["samples"] if sample["metric_id"] == metric_id)
            expected_aggregates.append(aggregate(tasks_here[0], metric_id, selection["aggregation"], samples))
        assert actual["aggregates"] == expected_aggregates
    if query["comparison"] == "none":
        assert overview["comparison"] is None
    else:
        duration = end - start
        assert overview["comparison"]["from"] == (start - duration).isoformat(timespec="milliseconds").replace("+00:00", "Z")
        assert overview["comparison"]["to"] == query["from"]
        assert overview["comparison"]["series"] == []
    task_by_id = {result["task"]["task_id"]: result for result in tasks}
    for anomaly in overview["anomalies"]:
        assert anomaly["evidence"]
        for entry in anomaly["evidence"]:
            result = task_by_id[entry["task_id"]]
            attempt = next(attempt for item_entry in result["items"] if item_entry["item_id"] == entry["item_id"] for attempt in item_entry["attempts"] if attempt["attempt_id"] == entry["attempt_id"])
            if entry["sample_id"] is None:
                assert anomaly["metric_id"] is None
            else:
                sample = next(sample for sample in attempt["samples"] if sample["sample_id"] == entry["sample_id"])
                assert anomaly["metric_id"] == sample["metric_id"]
                if anomaly["kind"] in ("collection_failed", "blocked", "not_collected"):
                    assert sample["status"] == anomaly["kind"]


def check_export(tasks, lines):
    for line in lines:
        validate("urn:netpulse:contract:export:1.0.0#/$defs/Line", line)
    assert lines[0]["kind"] == "export_header"
    header = lines[0]
    summaries = [line for line in lines if line["kind"] == "task_summary"]
    metrics = [line for line in lines if line["kind"] == "metric"]
    artifacts = [line for line in lines if line["kind"] == "artifact"]
    assert header["task_ids"] == sorted(result["task"]["task_id"] for result in tasks)
    assert header["counts"] == {
        "tasks": len(tasks),
        "items": sum(len(result["items"]) for result in tasks),
        "attempts": sum(len(entry["attempts"]) for result in tasks for entry in result["items"]),
        "samples": sum(len(attempt["samples"]) for result in tasks for entry in result["items"] for attempt in entry["attempts"]),
        "artifacts": sum(len(attempt["artifacts"]) for result in tasks for entry in result["items"] for attempt in entry["attempts"]),
    }
    assert [line["task"] for line in summaries] == sorted((result["task"] for result in tasks), key=lambda task: task["task_id"])
    task_by_id = {result["task"]["task_id"]: result for result in tasks}
    expected_samples, expected_artifacts = set(), set()
    for result in tasks:
        task = result["task"]
        for entry in result["items"]:
            for attempt in entry["attempts"]:
                context = (task["task_id"], entry["item_id"], attempt["attempt_id"], entry["target"], entry["platform"], entry["repeat_index"])
                for sample in attempt["samples"]:
                    expected_samples.add(context + (sample["sample_id"], sample["metric_id"], sample["status"], sample["value"], sample["unit"], sample["definition_version"], json.dumps(sample["source"], sort_keys=True), sample["precision_digits"], json.dumps(sample["observed_window"], sort_keys=True), json.dumps(sample.get("reason"), sort_keys=True)))
                for artifact in attempt["artifacts"]:
                    expected_artifacts.add(context + (artifact["artifact_id"], json.dumps(artifact, sort_keys=True)))
    actual_samples, actual_artifacts = set(), set()
    for line in metrics:
        context = line["context"]
        assert context["task_id"] in task_by_id
        assert line["metric_id"] in DEFS
        actual_samples.add((context["task_id"], context["item_id"], context["attempt_id"], context["target"], context["platform"], context["repeat_index"], line["sample_id"], line["metric_id"], line["status"], line["value"], line["unit"], line["definition_version"], json.dumps(line["source"], sort_keys=True), line["precision_digits"], json.dumps(line["observed_window"], sort_keys=True), json.dumps(line["reason"], sort_keys=True)))
    for line in artifacts:
        context = line["context"]
        actual_artifacts.add((context["task_id"], context["item_id"], context["attempt_id"], context["target"], context["platform"], context["repeat_index"], line["artifact"]["artifact_id"], json.dumps(line["artifact"], sort_keys=True)))
    assert actual_samples == expected_samples
    assert actual_artifacts == expected_artifacts
    assert {(entry["metric_id"], entry["version"]) for entry in header["selected_metrics"]} == {
        (line["metric_id"], line["definition_version"]) for line in metrics
    }


def main():
    for schema in SCHEMAS.values():
        Draft202012Validator.check_schema(schema)
    validate("urn:netpulse:contract:metrics:1.0.0", CATALOG)
    assert len(POLICIES) == 8
    for policy in CATALOG["modes"]:
        assert not set(policy["metric_ids"]) & set(policy["deferred_metric_ids"])
        for metric_id in policy["metric_ids"]:
            assert policy["mode"] in DEFS[metric_id]["modes"]
        for metric_id in policy["deferred_metric_ids"]:
            assert policy["mode"] not in DEFS[metric_id]["modes"]
    assert {"website.fcp_ms", "website.lcp_ms", "website.cls"} <= set(POLICIES["website.quick"]["metric_ids"])
    assert not {"video.rebuffer_count", "video.dropped_frames", "video.observed_fps"} & set(POLICIES["video.quick"]["metric_ids"])
    assert POLICIES["video.full"]["window"]["effective_play_ms"] == 60000
    assert POLICIES["video.full"]["window"]["max_wall_ms"] == 90000
    tasks = json.loads((ROOT / "samples/tasks.json").read_text())["tasks"]
    for result in tasks:
        check_task_results(result)
    statuses = {sample["status"] for result in tasks for entry in result["items"] for attempt in entry["attempts"] for sample in attempt["samples"]}
    assert statuses == set(STATUS_ORDER)
    assert any(sample["status"] == "observed" and sample["value"] == 0.0 for result in tasks for entry in result["items"] for attempt in entry["attempts"] for sample in attempt["samples"])
    assert any(attempt["kind"] == "retry" for result in tasks for entry in result["items"] for attempt in entry["attempts"])
    assert any(result["task"]["repeat_count"] == 2 for result in tasks)
    overview = json.loads((ROOT / "samples/overview.json").read_text())
    check_overview(overview, tasks)
    lines = [json.loads(line) for line in (ROOT / "samples/export.jsonl").read_text().splitlines()]
    check_export(tasks, lines)
    for example in json.loads((ROOT / "samples/api.json").read_text())["examples"]:
        validate(example["schema"], example["value"])
    assert (ROOT / "sqlite/schema.sql").is_file()
    assert (ROOT / "sqlite/legacy-migration.sql").is_file()
    print(f"validated schemas={len(SCHEMAS)} tasks={len(tasks)} overview_series={len(overview['series'])} export_lines={len(lines)}")


if __name__ == "__main__":
    main()
