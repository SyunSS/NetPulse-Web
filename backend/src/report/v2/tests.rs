use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{json, Value};

use super::{export_result_set, export_result_set_to_path, ExportFormat};
use crate::measurement::model::{ResultSet, Sample, SampleStatus, TaskType, Unit};

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

struct TempDirectory {
    path: PathBuf,
}

impl TempDirectory {
    fn new(label: &str) -> Self {
        let sequence = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "netpulse-report-v2-{}-{label}-{sequence}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create report test directory");
        Self { path }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn fixture() -> ResultSet {
    serde_json::from_value(fixture_value()).expect("fixture must match result contract")
}

fn fixture_value() -> Value {
    serde_json::from_str(RAW_FIXTURE).expect("fixture must be valid JSON")
}

const RAW_FIXTURE: &str = r#"
{
        "scope": "run",
        "scope_id": "run_report",
        "generated_at": "2027-01-01T08:00:00Z",
        "definitions": [
            {"metric_id": "video.startup_ms", "version": "1.0.0"},
            {"metric_id": "video.startup_ms", "version": "1.0.1"},
            {"metric_id": "video.dns_ms", "version": "1.0.0"},
            {"metric_id": "video.segment_count", "version": "1.0.0"},
            {"metric_id": "website.fcp_ms", "version": "1.0.0"}
        ],
        "summary": {
            "execution": {
                "planned": 5,
                "not_started": 1,
                "running": 0,
                "completed": 2,
                "failed": 1,
                "cancelled": 1
            },
            "completeness": {
                "numerator": 3,
                "denominator": 7,
                "rate": 0.42857142857142855
            },
            "playback": {
                "played": 1,
                "failed": 0,
                "blocked": 1,
                "not_started": 1,
                "denominator": 3,
                "rate": 0.3333333333333333
            }
        },
        "tasks": [
            {
                "task": {
                    "task_id": "tsk_video",
                    "task_type": "video",
                    "mode": "full",
                    "target_count": 2,
                    "repeat_count": 2,
                    "max_attempts": 2,
                    "metric_ids": ["video.startup_ms", "video.dns_ms"],
                    "status": "completed",
                    "created_at": "2027-01-01T07:50:00Z",
                    "started_at": "2027-01-01T07:50:01Z",
                    "finished_at": "2027-01-01T07:51:00Z",
                    "plan_id": null,
                    "plan_run_id": "run_report",
                    "execution": {
                        "planned": 2,
                        "not_started": 0,
                        "running": 0,
                        "completed": 1,
                        "failed": 1,
                        "cancelled": 0
                    },
                    "completeness": {
                        "numerator": 1,
                        "denominator": 2,
                        "rate": 0.5
                    },
                    "playback": {
                        "played": 1,
                        "failed": 0,
                        "blocked": 1,
                        "not_started": 0,
                        "denominator": 2,
                        "rate": 0.5
                    }
                },
                "items": [
                    {
                        "item_id": "itm_video",
                        "target": "https://video.example/watch?v=1",
                        "repeat_index": 1,
                        "latest_attempt_id": "att_3",
                        "attempts": [
                            {
                                "attempt_id": "att_1",
                                "sequence": 1,
                                "kind": "initial",
                                "retry_of_attempt_id": null,
                                "status": "failed",
                                "validity": "valid",
                                "invalid_reasons": [],
                                "playback": {
                                    "state": "failed",
                                    "play_success": false,
                                    "ended": false,
                                    "canceled": false,
                                    "startup_evidence": null
                                },
                                "started_at": "2027-01-01T07:50:01Z",
                                "finished_at": "2027-01-01T07:50:20Z",
                                "error": {
                                    "code": "timeout",
                                    "message": "player did not start"
                                },
                                "samples": [
                                    {
                                        "sample_id": "smp_blocked",
                                        "metric_id": "video.startup_ms",
                                        "definition_version": "1.0.0",
                                        "status": "blocked",
                                        "value": null,
                                        "unit": "ms",
                                        "source": {
                                            "kind": "player",
                                            "name": "chromium",
                                            "version": "140"
                                        },
                                        "precision_digits": 1,
                                        "observed_window": {
                                            "started_at": "2027-01-01T07:50:01Z",
                                            "ended_at": "2027-01-01T07:50:20Z"
                                        },
                                        "reason": {
                                            "code": "anti_bot_blocked",
                                            "message": "challenge page"
                                        }
                                    }
                                ],
                                "artifacts": [
                                    {
                                        "artifact_id": "art_shot",
                                        "kind": "screenshot",
                                        "created_at": "2027-01-01T07:50:20Z",
                                        "captured_window": {
                                            "started_at": "2027-01-01T07:50:01Z",
                                            "ended_at": "2027-01-01T07:50:20Z"
                                        },
                                        "visibility": "user",
                                        "media_type": "image/png",
                                        "storage_key": "shots/blocked.png",
                                        "size_bytes": 9223372036854775000,
                                        "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                                        "requests": null
                                    }
                                ],
                                "events": [
                                    {
                                        "at_ms": 0.0,
                                        "kind": "navigate_start",
                                        "source": {
                                            "kind": "browser",
                                            "name": "chromium",
                                            "version": "140"
                                        },
                                        "detail": "initial navigation",
                                        "metric_ids": ["video.startup_ms"]
                                    }
                                ]
                            },
                            {
                                "attempt_id": "att_2",
                                "sequence": 2,
                                "kind": "retry",
                                "retry_of_attempt_id": "att_1",
                                "status": "completed",
                                "validity": "invalid",
                                "invalid_reasons": ["document_hidden"],
                                "playback": {
                                    "state": "played",
                                    "play_success": true,
                                    "ended": false,
                                    "canceled": false,
                                    "startup_evidence": "rvfc"
                                },
                                "started_at": "2027-01-01T07:50:21Z",
                                "finished_at": "2027-01-01T07:50:40Z",
                                "error": null,
                                "samples": [
                                    {
                                        "sample_id": "smp_zero",
                                        "metric_id": "video.startup_ms",
                                        "definition_version": "1.0.1",
                                        "status": "observed",
                                        "value": 0.0,
                                        "unit": "ms",
                                        "source": {
                                            "kind": "player",
                                            "name": "chromium",
                                            "version": null
                                        },
                                        "precision_digits": 1,
                                        "observed_window": {
                                            "started_at": "2027-01-01T07:50:21Z",
                                            "ended_at": "2027-01-01T07:50:40Z"
                                        }
                                    },
                                    {
                                        "sample_id": "smp_positive",
                                        "metric_id": "video.dns_ms",
                                        "definition_version": "1.0.0",
                                        "status": "observed",
                                        "value": 123.45,
                                        "unit": "ms",
                                        "source": {
                                            "kind": "network",
                                            "name": "chromium",
                                            "version": null
                                        },
                                        "precision_digits": 1,
                                        "observed_window": {
                                            "started_at": "2027-01-01T07:50:21Z",
                                            "ended_at": "2027-01-01T07:50:40Z"
                                        }
                                    },
                                    {
                                        "sample_id": "smp_nullable",
                                        "metric_id": "video.startup_ms",
                                        "definition_version": "1.0.1",
                                        "status": "nullable",
                                        "value": null,
                                        "unit": "ms",
                                        "source": {
                                            "kind": "player",
                                            "name": "chromium",
                                            "version": "140"
                                        },
                                        "precision_digits": 1,
                                        "observed_window": {
                                            "started_at": "2027-01-01T07:50:21Z",
                                            "ended_at": "2027-01-01T07:50:40Z"
                                        },
                                        "reason": {
                                            "code": "no_candidates",
                                            "message": null
                                        }
                                    },
                                    {
                                        "sample_id": "smp_not_collected",
                                        "metric_id": "video.segment_count",
                                        "definition_version": "1.0.0",
                                        "status": "not_collected",
                                        "value": null,
                                        "unit": "count",
                                        "source": {
                                            "kind": "network",
                                            "name": "chromium",
                                            "version": null
                                        },
                                        "precision_digits": 0,
                                        "observed_window": {
                                            "started_at": "2027-01-01T07:50:21Z",
                                            "ended_at": "2027-01-01T07:50:40Z"
                                        },
                                        "reason": {
                                            "code": "not_reached",
                                            "message": "collector stopped early"
                                        }
                                    },
                                    {
                                        "sample_id": "smp_unsupported",
                                        "metric_id": "video.startup_ms",
                                        "definition_version": "1.0.1",
                                        "status": "unsupported",
                                        "value": null,
                                        "unit": "ms",
                                        "source": {
                                            "kind": "player",
                                            "name": "chromium",
                                            "version": "140"
                                        },
                                        "precision_digits": 1,
                                        "observed_window": {
                                            "started_at": "2027-01-01T07:50:21Z",
                                            "ended_at": "2027-01-01T07:50:40Z"
                                        },
                                        "reason": {
                                            "code": "codec_unsupported",
                                            "message": "vp9"
                                        }
                                    },
                                    {
                                        "sample_id": "smp_failed",
                                        "metric_id": "video.startup_ms",
                                        "definition_version": "1.0.1",
                                        "status": "collection_failed",
                                        "value": null,
                                        "unit": "ms",
                                        "source": {
                                            "kind": "derived",
                                            "name": "collector",
                                            "version": "2.0"
                                        },
                                        "precision_digits": 1,
                                        "observed_window": {
                                            "started_at": "2027-01-01T07:50:21Z",
                                            "ended_at": "2027-01-01T07:50:40Z"
                                        },
                                        "reason": {
                                            "code": "timeout",
                                            "message": "sample deadline exceeded"
                                        }
                                    }
                                ],
                                "artifacts": [
                                    {
                                        "artifact_id": "art_requests",
                                        "kind": "request_summary",
                                        "created_at": "2027-01-01T07:50:40Z",
                                        "captured_window": {
                                            "started_at": "2027-01-01T07:50:21Z",
                                            "ended_at": "2027-01-01T07:50:40Z"
                                        },
                                        "visibility": "restricted",
                                        "media_type": null,
                                        "storage_key": null,
                                        "size_bytes": null,
                                        "sha256": null,
                                        "requests": [
                                            {
                                                "request_id": "req_1",
                                                "status": 206,
                                                "bytes": 9007199254740993,
                                                "duration_ms": 12.5,
                                                "resource_type": "media"
                                            },
                                            {
                                                "request_id": "req_2",
                                                "status": null,
                                                "bytes": null,
                                                "duration_ms": null,
                                                "resource_type": "manifest"
                                            }
                                        ]
                                    }
                                ],
                                "events": [
                                    {
                                        "at_ms": 100.5,
                                        "kind": "first_frame",
                                        "source": {
                                            "kind": "player",
                                            "name": "chromium",
                                            "version": "140"
                                        },
                                        "detail": null,
                                        "metric_ids": ["video.startup_ms"]
                                    },
                                    {
                                        "at_ms": 2000.0,
                                        "kind": "playback_end",
                                        "source": {
                                            "kind": "player",
                                            "name": "chromium",
                                            "version": "140"
                                        },
                                        "detail": "window closed",
                                        "metric_ids": []
                                    }
                                ]
                            },
                            {
                                "attempt_id": "att_3",
                                "sequence": 3,
                                "kind": "retry",
                                "retry_of_attempt_id": "att_2",
                                "status": "cancelled",
                                "validity": "invalid",
                                "invalid_reasons": ["canceled_partial"],
                                "playback": null,
                                "started_at": "2027-01-01T07:50:41Z",
                                "finished_at": "2027-01-01T07:50:45Z",
                                "error": null,
                                "samples": [],
                                "artifacts": [],
                                "events": []
                            }
                        ]
                    },
                    {
                        "item_id": "itm_video_repeat",
                        "target": "https://video.example/watch?v=1",
                        "repeat_index": 2,
                        "latest_attempt_id": null,
                        "attempts": []
                    }
                ]
            },
            {
                "task": {
                    "task_id": "tsk_website",
                    "task_type": "website",
                    "mode": "quick",
                    "target_count": 1,
                    "repeat_count": 1,
                    "max_attempts": 1,
                    "metric_ids": ["website.fcp_ms"],
                    "status": "queued",
                    "created_at": "2027-01-01T07:55:00Z",
                    "started_at": null,
                    "finished_at": null,
                    "plan_id": null,
                    "plan_run_id": "run_report",
                    "execution": {
                        "planned": 1,
                        "not_started": 1,
                        "running": 0,
                        "completed": 0,
                        "failed": 0,
                        "cancelled": 0
                    },
                    "completeness": {
                        "numerator": 0,
                        "denominator": 0,
                        "rate": null
                    },
                    "playback": null
                },
                "items": [
                    {
                        "item_id": "itm_website",
                        "target": "https://site.example/",
                        "repeat_index": 1,
                        "latest_attempt_id": null,
                        "attempts": []
                    }
                ]
            }
        ]
}
"#;

const SYNTHETIC_VIDEO_FIXTURE: &str = include_str!("fixtures/synthetic_video_login_block.json");
const SYNTHETIC_WEBSITE_FIXTURE: &str =
    include_str!("fixtures/synthetic_website_multi_target.json");

#[test]
fn json_roundtrip_preserves_contract_and_large_integers() {
    let original = fixture();
    let directory = TempDirectory::new("json");
    let path = directory.file("nested/report.json");

    export_result_set_to_path(&original, ExportFormat::Json, &path).expect("write JSON report");

    let written = fs::read(&path).expect("read JSON report");
    assert_eq!(
        written,
        export_result_set(&original, ExportFormat::Json).expect("render JSON report")
    );
    let read_value: Value = serde_json::from_slice(&written).expect("parse JSON report");
    let original_value = serde_json::to_value(&original).expect("serialize original result");
    assert_eq!(read_value, original_value);
    assert_eq!(
        read_value
            .pointer("/tasks/0/items/0/attempts/0/artifacts/0/size_bytes")
            .and_then(Value::as_u64),
        Some(9_223_372_036_854_775_000_u64)
    );
    assert_eq!(
        read_value
            .pointer("/tasks/0/items/0/attempts/1/artifacts/0/requests/0/bytes")
            .and_then(Value::as_u64),
        Some(9_007_199_254_740_993_u64)
    );
    assert_eq!(
        read_value
            .pointer("/tasks/0/items/0/attempts/1/samples/0/value")
            .and_then(Value::as_f64),
        Some(0.0)
    );
    assert!(read_value
        .pointer("/tasks/0/items/0/attempts/1/samples/2/value")
        .is_some_and(Value::is_null));

    let decoded: ResultSet = serde_json::from_slice(&written).expect("decode JSON contract");
    assert_eq!(
        serde_json::to_value(decoded).expect("serialize decoded result"),
        original_value
    );
}

#[test]
fn csv_roundtrip_keeps_every_attempt_and_sample_with_fixed_columns() {
    let original = fixture();
    let directory = TempDirectory::new("csv");
    let path = directory.file("report.csv");
    export_result_set_to_path(&original, ExportFormat::Csv, &path).expect("write CSV report");

    let written = fs::read(&path).expect("read CSV report");
    assert_eq!(
        written,
        export_result_set(&original, ExportFormat::Csv).expect("render CSV report")
    );
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(true)
        .from_path(&path)
        .expect("open CSV report");
    let headers = reader.headers().expect("read CSV header").clone();
    let records: Vec<csv::StringRecord> = reader
        .records()
        .collect::<Result<_, _>>()
        .expect("parse CSV records");

    assert_eq!(headers.get(0), Some("record_type"));
    let unique: HashSet<&str> = headers.iter().collect();
    assert_eq!(unique.len(), headers.len());
    for required in [
        "summary_completeness_denominator",
        "summary_playback_denominator",
        "attempt_attempt_id",
        "attempt_status",
        "sample_sample_id",
        "sample_definition_version",
        "sample_status",
        "sample_value",
        "sample_unit",
        "sample_source_kind",
        "sample_source_name",
        "sample_source_version",
        "sample_observed_started_at",
        "sample_observed_ended_at",
        "sample_reason_code",
        "sample_reason_message",
    ] {
        assert!(
            headers.iter().any(|header| header == required),
            "{required}"
        );
    }
    for record in &records {
        assert_eq!(record.len(), headers.len());
    }

    let column = |name: &str| {
        headers
            .iter()
            .position(|header| header == name)
            .unwrap_or_else(|| panic!("missing column {name}"))
    };
    let rows_of = |record_type: &str| {
        records
            .iter()
            .filter(|record| record.get(0) == Some(record_type))
            .collect::<Vec<_>>()
    };

    let summaries = rows_of("summary");
    assert_eq!(summaries.len(), 3);
    let scope_summary = summaries
        .iter()
        .find(|record| record.get(column("summary_record_scope")) == Some("scope"))
        .expect("scope summary row");
    assert_eq!(scope_summary.get(column("summary_planned")), Some("5"));
    assert_eq!(
        scope_summary.get(column("summary_completeness_numerator")),
        Some("3")
    );
    assert_eq!(
        scope_summary.get(column("summary_completeness_denominator")),
        Some("7")
    );
    assert_eq!(
        scope_summary.get(column("summary_playback_denominator")),
        Some("3")
    );
    let queued_summary = summaries
        .iter()
        .find(|record| record.get(column("summary_task_id")) == Some("tsk_website"))
        .expect("queued task summary row");
    assert_eq!(
        queued_summary.get(column("summary_completeness_rate")),
        Some("")
    );
    assert_eq!(
        queued_summary.get(column("summary_playback_denominator")),
        Some("")
    );

    let attempts = rows_of("attempt");
    assert_eq!(attempts.len(), 3);
    let cancelled = attempts
        .iter()
        .find(|record| record.get(column("attempt_attempt_id")) == Some("att_3"))
        .expect("attempt without samples");
    assert_eq!(cancelled.get(column("attempt_status")), Some("cancelled"));
    assert_eq!(
        cancelled.get(column("attempt_invalid_reasons")),
        Some(r#"["canceled_partial"]"#)
    );
    assert_eq!(cancelled.get(column("attempt_playback_state")), Some(""));

    let samples = rows_of("sample");
    assert_eq!(samples.len(), 7);
    let sample = |sample_id: &str| {
        samples
            .iter()
            .find(|record| record.get(column("sample_sample_id")) == Some(sample_id))
            .unwrap_or_else(|| panic!("missing sample {sample_id}"))
    };
    let zero = sample("smp_zero");
    assert_eq!(zero.get(column("sample_attempt_id")), Some("att_2"));
    assert_eq!(zero.get(column("sample_status")), Some("observed"));
    assert_eq!(zero.get(column("sample_value")), Some("0"));
    assert_eq!(zero.get(column("sample_definition_version")), Some("1.0.1"));
    assert_eq!(zero.get(column("sample_unit")), Some("ms"));
    assert_eq!(zero.get(column("sample_source_kind")), Some("player"));
    assert_eq!(zero.get(column("sample_source_name")), Some("chromium"));
    assert_eq!(zero.get(column("sample_source_version")), Some(""));
    assert_eq!(zero.get(column("sample_precision_digits")), Some("1"));
    assert_eq!(
        zero.get(column("sample_observed_started_at")),
        Some("2027-01-01T07:50:21Z")
    );
    assert_eq!(
        zero.get(column("sample_observed_ended_at")),
        Some("2027-01-01T07:50:40Z")
    );
    assert_eq!(zero.get(column("sample_reason_code")), Some(""));

    let blocked = sample("smp_blocked");
    assert_eq!(blocked.get(column("sample_status")), Some("blocked"));
    assert_eq!(blocked.get(column("sample_value")), Some(""));
    assert_eq!(blocked.get(column("sample_source_version")), Some("140"));
    assert_eq!(
        blocked.get(column("sample_reason_code")),
        Some("anti_bot_blocked")
    );
    assert_eq!(
        blocked.get(column("sample_reason_message")),
        Some("challenge page")
    );

    for (sample_id, status, reason) in [
        ("smp_nullable", "nullable", "no_candidates"),
        ("smp_not_collected", "not_collected", "not_reached"),
        ("smp_unsupported", "unsupported", "codec_unsupported"),
        ("smp_failed", "collection_failed", "timeout"),
    ] {
        let record = sample(sample_id);
        assert_eq!(record.get(column("sample_status")), Some(status));
        assert_eq!(record.get(column("sample_value")), Some(""));
        assert_eq!(record.get(column("sample_reason_code")), Some(reason));
    }
    assert_eq!(
        sample("smp_positive").get(column("sample_value")),
        Some("123.45")
    );
}

const PYTHON_XLSX_READER: &str = r#"
import json
import sys
import xml.etree.ElementTree as ET
import zipfile

NS = "{http://schemas.openxmlformats.org/spreadsheetml/2006/main}"
REL_NS = "{http://schemas.openxmlformats.org/officeDocument/2006/relationships}"
BUILTIN_NUMFMTS = {
    0: "General",
    1: "0",
    2: "0.00",
    3: '#,##0',
    4: '#,##0.00',
    9: "0%",
    10: "0.00%",
}

def column_index(reference):
    letters = "".join(character for character in reference if character.isalpha())
    index = 0
    for character in letters:
        index = index * 26 + ord(character) - 64
    return index - 1

def read_value(cell, shared):
    cell_type = cell.attrib.get("t")
    if cell_type == "inlineStr":
        return "".join(node.text or "" for node in cell.iter(NS + "t"))
    value = cell.find(NS + "v")
    if value is None:
        return None
    if cell_type == "s":
        return shared[int(value.text)]
    if cell_type == "b":
        return value.text == "1"
    if cell_type == "e":
        return value.text
    if cell_type == "str":
        return value.text
    try:
        number = float(value.text)
    except ValueError:
        return value.text
    if number.is_integer() and abs(number) <= 9007199254740992:
        return int(number)
    return number

with zipfile.ZipFile(sys.argv[1]) as archive:
    assert archive.testzip() is None
    shared = []
    if "xl/sharedStrings.xml" in archive.namelist():
        root = ET.fromstring(archive.read("xl/sharedStrings.xml"))
        for item in root.findall(NS + "si"):
            shared.append("".join(node.text or "" for node in item.iter(NS + "t")))
    styles = ET.fromstring(archive.read("xl/styles.xml"))
    numfmts = {}
    numfmt_nodes = styles.find(NS + "numFmts")
    if numfmt_nodes is not None:
        for node in numfmt_nodes.findall(NS + "numFmt"):
            numfmts[int(node.attrib["numFmtId"])] = node.attrib["formatCode"]
    fills = []
    fills_node = styles.find(NS + "fills")
    if fills_node is not None:
        for fill in fills_node.findall(NS + "fill"):
            pattern = fill.find(NS + "patternFill")
            color = None
            if pattern is not None:
                foreground = pattern.find(NS + "fgColor")
                if foreground is not None:
                    color = foreground.attrib.get("rgb") or foreground.attrib.get("theme")
            fills.append(color)
    xfs = []
    cellxfs = styles.find(NS + "cellXfs")
    if cellxfs is not None:
        for xf in cellxfs.findall(NS + "xf"):
            numfmt_id = int(xf.attrib.get("numFmtId", "0"))
            fill_id = int(xf.attrib.get("fillId", "0"))
            alignment = xf.find(NS + "alignment")
            wrap = alignment is not None and alignment.attrib.get("wrapText") == "1"
            xfs.append((numfmt_id, fill_id, wrap))
    workbook = ET.fromstring(archive.read("xl/workbook.xml"))
    relationships = ET.fromstring(archive.read("xl/_rels/workbook.xml.rels"))
    targets = {item.attrib["Id"]: item.attrib["Target"] for item in relationships}
    sheets = []
    for sheet in workbook.find(NS + "sheets"):
        name = sheet.attrib["name"]
        target = targets[sheet.attrib[REL_NS + "id"]]
        target = target.lstrip("/") if target.startswith("/") else "xl/" + target.lstrip("/")
        root = ET.fromstring(archive.read(target))
        freeze_rows = 0
        freeze_cols = 0
        pane = root.find(NS + "sheetViews/" + NS + "sheetView/" + NS + "pane")
        if pane is not None:
            freeze_rows = int(pane.attrib.get("ySplit", "0"))
            freeze_cols = int(pane.attrib.get("xSplit", "0"))
        autofilter = root.find(NS + "autoFilter") is not None
        formulas = len(root.findall(".//" + NS + "f"))
        column_widths = {}
        cols_node = root.find(NS + "cols")
        if cols_node is not None:
            for col_node in cols_node.findall(NS + "col"):
                column_width = float(col_node.attrib.get("width", "8.43"))
                first = int(col_node.attrib.get("min", "1")) - 1
                last = int(col_node.attrib.get("max", "1"))
                for index in range(first, last):
                    column_widths[index] = column_width
        errors = 0
        raw_rows = []
        raw_styles = []
        for row in root.find(NS + "sheetData"):
            values = {}
            styles_by_column = {}
            for cell in row.findall(NS + "c"):
                index = column_index(cell.attrib["r"])
                value = read_value(cell, shared)
                if cell.attrib.get("t") == "e":
                    errors += 1
                style_text = ""
                style_index = int(cell.attrib.get("s", "0"))
                if style_index and style_index < len(xfs):
                    numfmt_id, fill_id, wrap = xfs[style_index]
                    parts = []
                    if numfmt_id:
                        fmt = numfmts.get(numfmt_id, BUILTIN_NUMFMTS.get(numfmt_id, "0"))
                        if fmt and fmt != "General":
                            parts.append("fmt:" + fmt)
                    if fill_id and fill_id < len(fills) and fills[fill_id]:
                        parts.append("fill:" + fills[fill_id])
                    if wrap:
                        parts.append("wrap")
                    style_text = "|".join(parts)
                values[index] = value
                if style_text:
                    styles_by_column[index] = style_text
            raw_rows.append(values)
            raw_styles.append(styles_by_column)
        width = max([max(values.keys(), default=-1) + 1 for values in raw_rows] or [0])
        rows = [[values.get(index) for index in range(width)] for values in raw_rows]
        styles_out = [[styles_by_column.get(index) for index in range(width)] for styles_by_column in raw_styles]
        sheets.append({
            "name": name,
            "freeze_rows": freeze_rows,
            "freeze_cols": freeze_cols,
            "autofilter": autofilter,
            "formulas": formulas,
            "errors": errors,
            "widths": [column_widths.get(index) for index in range(width)],
            "rows": rows,
            "styles": styles_out,
        })
    print(json.dumps({"sheets": sheets}, ensure_ascii=False))
"#;

fn review_output(name: &str) -> PathBuf {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/report-v2");
    fs::create_dir_all(&directory).expect("create report review directory");
    directory.join(name)
}

fn read_workbook(path: &Path) -> Value {
    let output = Command::new("python3")
        .arg("-c")
        .arg(PYTHON_XLSX_READER)
        .arg(path)
        .output()
        .expect("run Python XLSX reader");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("parse XLSX readback")
}

fn sheet_names(workbook: &Value) -> Vec<&str> {
    workbook["sheets"]
        .as_array()
        .expect("workbook sheets")
        .iter()
        .map(|sheet| sheet["name"].as_str().expect("sheet name"))
        .collect()
}

fn sheet<'a>(workbook: &'a Value, name: &str) -> &'a Value {
    workbook["sheets"]
        .as_array()
        .expect("workbook sheets")
        .iter()
        .find(|sheet| sheet["name"].as_str() == Some(name))
        .unwrap_or_else(|| panic!("missing sheet {name}"))
}

fn sheet_rows(sheet: &Value) -> &Vec<Value> {
    sheet["rows"].as_array().expect("sheet rows")
}

fn headers(sheet: &Value) -> Vec<&str> {
    sheet_rows(sheet)[0]
        .as_array()
        .expect("header row")
        .iter()
        .map(|value| value.as_str().expect("header text"))
        .collect()
}

fn header_index(sheet: &Value, header: &str) -> usize {
    headers(sheet)
        .iter()
        .position(|candidate| *candidate == header)
        .unwrap_or_else(|| panic!("missing header {header}"))
}

fn row_index(sheet: &Value, id_header: &str, id: &str) -> usize {
    let index = header_index(sheet, id_header);
    sheet_rows(sheet)
        .iter()
        .skip(1)
        .position(|row| row[index].as_str() == Some(id))
        .map(|position| position + 1)
        .unwrap_or_else(|| panic!("missing {id} in {id_header}"))
}

fn cell<'a>(sheet: &'a Value, header: &str, id_header: &str, id: &str) -> &'a Value {
    let row = row_index(sheet, id_header, id);
    &sheet_rows(sheet)[row][header_index(sheet, header)]
}

fn style_at(sheet: &Value, row: usize, header: &str) -> String {
    let column = header_index(sheet, header);
    sheet["styles"][row][column]
        .as_str()
        .unwrap_or("")
        .to_string()
}

fn cell_style(sheet: &Value, header: &str, id_header: &str, id: &str) -> String {
    style_at(sheet, row_index(sheet, id_header, id), header)
}

fn column_width(sheet: &Value, header: &str) -> f64 {
    let column = header_index(sheet, header);
    sheet["widths"][column]
        .as_f64()
        .unwrap_or_else(|| panic!("missing width for {header}"))
}

fn row_by_pair(
    sheet: &Value,
    first_header: &str,
    first: &str,
    second_header: &str,
    second: &str,
) -> usize {
    let first_index = header_index(sheet, first_header);
    let second_index = header_index(sheet, second_header);
    sheet_rows(sheet)
        .iter()
        .skip(1)
        .position(|row| {
            row[first_index].as_str() == Some(first) && row[second_index].as_str() == Some(second)
        })
        .map(|position| position + 1)
        .unwrap_or_else(|| panic!("missing row {first}/{second}"))
}

fn cell_by_pair<'a>(
    sheet: &'a Value,
    header: &str,
    first_header: &str,
    first: &str,
    second_header: &str,
    second: &str,
) -> &'a Value {
    let row = row_by_pair(sheet, first_header, first, second_header, second);
    &sheet_rows(sheet)[row][header_index(sheet, header)]
}

fn style_by_pair(
    sheet: &Value,
    header: &str,
    first_header: &str,
    first: &str,
    second_header: &str,
    second: &str,
) -> String {
    style_at(
        sheet,
        row_by_pair(sheet, first_header, first, second_header, second),
        header,
    )
}

fn assert_workbook_layout(workbook: &Value) {
    let expected = super::workbook::SHEET_NAMES;
    assert_eq!(sheet_names(workbook), expected);
    for sheet in workbook["sheets"].as_array().expect("workbook sheets") {
        let name = sheet["name"].as_str().expect("sheet name");
        let rows = sheet_rows(sheet);
        assert!(!rows.is_empty(), "{name}");
        let header_row = rows[0].as_array().expect("header row");
        let width = header_row.len();
        assert!(width > 0, "{name}");
        let mut unique = HashSet::new();
        for header in header_row {
            let header = header.as_str().expect("header text");
            assert!(!header.is_empty(), "{name}");
            assert!(
                unique.insert(header.to_string()),
                "{name} duplicate {header}"
            );
        }
        for row in rows {
            assert_eq!(row.as_array().expect("data row").len(), width, "{name}");
        }
        assert_eq!(sheet["freeze_rows"], json!(1), "{name}");
        assert_eq!(sheet["freeze_cols"], json!(1), "{name}");
        assert_eq!(sheet["autofilter"], json!(true), "{name}");
        assert_eq!(sheet["formulas"], json!(0), "{name}");
        assert_eq!(sheet["errors"], json!(0), "{name}");
    }
}

#[test]
fn xlsx_workbook_has_chinese_reading_guide_and_traceable_appendices() {
    let original = fixture();
    let path = review_output("fixture_general.xlsx");
    export_result_set_to_path(&original, ExportFormat::Xlsx, &path).expect("write XLSX report");

    let written = fs::read(&path).expect("read XLSX report");
    assert_eq!(
        written,
        export_result_set(&original, ExportFormat::Xlsx).expect("render XLSX report")
    );
    assert!(written.starts_with(b"PK"));

    let workbook = read_workbook(&path);
    assert_workbook_layout(&workbook);

    let cover = sheet(&workbook, "开始阅读");
    let cover_rows = sheet_rows(cover);
    let cover_cell = |item: &str| -> &Value {
        let row = cover_rows
            .iter()
            .find(|row| row[1].as_str() == Some(item))
            .unwrap_or_else(|| panic!("missing cover item {item}"));
        &row[2]
    };
    let first_categories: Vec<&str> = cover_rows
        .iter()
        .skip(1)
        .take(4)
        .map(|row| row[0].as_str().expect("category"))
        .collect();
    assert_eq!(first_categories, vec!["快速判断"; 4]);
    let first_items: Vec<&str> = cover_rows
        .iter()
        .skip(1)
        .take(4)
        .map(|row| row[1].as_str().expect("item"))
        .collect();
    assert_eq!(
        first_items,
        vec!["这是什么", "总体结论", "哪里有问题", "接着看哪张表"]
    );
    let opening = cover_cell("这是什么").as_str().expect("opening");
    assert!(opening.contains("计划运行（run） run_report"));
    assert!(opening.contains("生成时间 2027-01-01T08:00:00Z（UTC）"));
    let overall = cover_cell("总体结论").as_str().expect("overall conclusion");
    assert!(overall.contains("结果不完整：1/2 项完整"));
    assert!(overall.contains("未开始：计划 1 项尚未执行"));
    let problems = cover_cell("哪里有问题").as_str().expect("problems");
    assert!(problems.contains("已取消"));
    assert!(problems.contains("未执行"));
    let guidance = cover_cell("接着看哪张表").as_str().expect("guidance");
    assert!(guidance.contains("目标结果"));
    let cover_text = serde_json::to_string(cover_rows).expect("cover text");
    for needle in [
        "需要登录，19 项未采集",
        "成功率",
        "完整率",
        "空单元格",
        "快速窗口",
        "完整窗口",
        "已测得",
        "访问受限",
        "采集失败",
        "不支持",
        "未采集",
        "无数据",
        "工作表用途",
    ] {
        assert!(cover_text.contains(needle), "{needle}");
    }
    for name in super::workbook::SHEET_NAMES {
        assert!(cover_text.contains(name), "{name}");
    }

    let tasks = sheet(&workbook, "任务结论");
    assert_eq!(sheet_rows(tasks).len(), 3);
    assert_eq!(
        cell(tasks, "结论", "任务ID", "tsk_video"),
        &json!("结果不完整：1/2 项完整")
    );
    assert_eq!(
        cell(tasks, "完整率", "任务ID", "tsk_video"),
        &json!("50.00%")
    );
    assert!(column_width(tasks, "完整率") >= 12.0);
    assert_eq!(
        cell(tasks, "状态", "任务ID", "tsk_website"),
        &json!("排队中")
    );
    assert_eq!(
        cell(tasks, "结论", "任务ID", "tsk_website"),
        &json!("未开始：计划 1 项尚未执行")
    );
    assert_eq!(cell(tasks, "完整率", "任务ID", "tsk_website"), &json!("—"));

    let targets = sheet(&workbook, "目标结果");
    assert_eq!(sheet_rows(targets).len(), 4);
    let target_headers = headers(targets);
    let target_position = |header: &str| {
        target_headers
            .iter()
            .position(|candidate| *candidate == header)
            .unwrap_or_else(|| panic!("missing target header {header}"))
    };
    for early in [
        "结论",
        "原因",
        "关键指标",
        "关键耗时指标",
        "关键耗时（毫秒）",
        "首播耗时（毫秒）",
        "关键速率（字节/秒）",
        "状态码",
        "复测信息",
    ] {
        assert!(target_position(early) < target_position("目标"), "{early}");
    }
    assert!(target_position("目标") < target_position("任务ID"));
    assert!(target_position("目标") < target_position("目标ID"));
    assert_eq!(
        cell(targets, "结论", "目标ID", "itm_video"),
        &json!("已取消")
    );
    assert_eq!(
        cell(targets, "复测信息", "目标ID", "itm_video"),
        &json!("共 3 次执行，2 次重试；最新一次为重试（重试自 att_2）")
    );
    assert_eq!(
        cell(targets, "结论", "目标ID", "itm_website"),
        &json!("未执行")
    );
    assert_eq!(
        cell(targets, "关键指标", "目标ID", "itm_video"),
        &json!("—")
    );

    let details = sheet(&workbook, "指标明细");
    assert_eq!(sheet_rows(details).len(), 8);
    assert_eq!(cell(details, "数值", "样本ID", "smp_zero"), &json!(0));
    assert!(cell_style(details, "数值", "样本ID", "smp_zero").contains("fmt:#,##0.0"));
    assert_eq!(
        cell(details, "数值", "样本ID", "smp_positive"),
        &json!(123.45)
    );
    assert_eq!(cell(details, "数值", "样本ID", "smp_blocked"), &Value::Null);
    assert_eq!(
        cell(details, "状态", "样本ID", "smp_blocked"),
        &json!("访问受限")
    );
    assert_eq!(
        cell(details, "原始状态", "样本ID", "smp_blocked"),
        &json!("blocked")
    );
    assert_eq!(
        cell(details, "原因", "样本ID", "smp_blocked"),
        &json!("反爬验证")
    );
    assert_eq!(
        cell(details, "原因代码", "样本ID", "smp_blocked"),
        &json!("anti_bot_blocked")
    );
    assert_eq!(
        cell(details, "单位", "样本ID", "smp_blocked"),
        &json!("毫秒（ms）")
    );
    assert_eq!(
        cell(details, "来源类型", "样本ID", "smp_zero"),
        &json!("播放器（player）")
    );
    assert_eq!(
        cell(details, "原因", "样本ID", "smp_nullable"),
        &json!("无候选")
    );
    assert_eq!(
        cell(details, "原因", "样本ID", "smp_not_collected"),
        &json!("未到达")
    );
    assert_eq!(
        cell(details, "原因", "样本ID", "smp_unsupported"),
        &json!("编码不支持")
    );
    assert_eq!(
        cell(details, "原因", "样本ID", "smp_failed"),
        &json!("超时")
    );
    let observed_style = cell_style(details, "状态", "样本ID", "smp_zero");
    let blocked_style = cell_style(details, "状态", "样本ID", "smp_blocked");
    assert!(observed_style.contains("fill:"), "{observed_style}");
    assert!(blocked_style.contains("fill:"), "{blocked_style}");
    assert_ne!(observed_style, blocked_style);
    assert!(observed_style.contains("E6F4EA"), "{observed_style}");
    assert!(cell_style(details, "采集开始（UTC）", "样本ID", "smp_zero").contains("fmt:yyyy-mm-dd"));
    assert!(cell_style(details, "原因说明", "样本ID", "smp_failed").contains("wrap"));
    let statuses: HashSet<String> = sheet_rows(details)
        .iter()
        .skip(1)
        .map(|row| {
            row[header_index(details, "原始状态")]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    for status in [
        "observed",
        "nullable",
        "not_collected",
        "unsupported",
        "collection_failed",
        "blocked",
    ] {
        assert!(statuses.contains(status), "{status}");
    }

    let attempts = sheet(&workbook, "各次执行");
    assert_eq!(sheet_rows(attempts).len(), 4);
    assert_eq!(cell(attempts, "状态", "尝试ID", "att_3"), &json!("已取消"));
    assert_eq!(
        cell(attempts, "原始状态", "尝试ID", "att_3"),
        &json!("cancelled")
    );
    assert_eq!(
        cell(attempts, "类型", "尝试ID", "att_3"),
        &json!("重试（retry）")
    );
    assert_eq!(cell(attempts, "重试自", "尝试ID", "att_3"), &json!("att_2"));
    assert_eq!(
        cell(attempts, "无效原因", "尝试ID", "att_3"),
        &json!("取消时已产生部分观测（canceled_partial）")
    );
    assert_eq!(
        cell(attempts, "播放状态", "尝试ID", "att_2"),
        &json!("已播放（played）")
    );
    assert_eq!(cell(attempts, "播放状态", "尝试ID", "att_3"), &json!("—"));
    assert_eq!(
        cell(attempts, "起播依据", "尝试ID", "att_2"),
        &json!("rvfc")
    );

    let evidence = sheet(&workbook, "证据与产物");
    assert_eq!(sheet_rows(evidence).len(), 3);
    assert_eq!(
        cell(evidence, "大小（字节）", "产物ID", "art_shot"),
        &json!("9223372036854775000")
    );
    assert_eq!(
        cell(evidence, "存储引用", "产物ID", "art_requests"),
        &Value::Null
    );
    assert_eq!(
        cell(evidence, "媒体类型", "产物ID", "art_requests"),
        &Value::Null
    );
    assert_eq!(
        cell(evidence, "大小（字节）", "产物ID", "art_requests"),
        &Value::Null
    );
    assert_eq!(
        cell(evidence, "SHA-256", "产物ID", "art_requests"),
        &Value::Null
    );
    assert_eq!(
        cell(evidence, "请求数", "产物ID", "art_requests"),
        &json!(2)
    );
    assert_eq!(
        cell(evidence, "说明", "产物ID", "art_requests"),
        &json!("受限产物：仅显示元数据与请求摘要")
    );

    let requests = sheet(&workbook, "请求摘要");
    assert_eq!(sheet_rows(requests).len(), 3);
    assert_eq!(
        cell(requests, "字节数", "请求ID", "req_1"),
        &json!("9007199254740993")
    );
    assert_eq!(cell(requests, "字节数", "请求ID", "req_2"), &Value::Null);
    assert_eq!(cell(requests, "状态码", "请求ID", "req_1"), &json!(206));
    assert_eq!(
        cell(requests, "耗时（毫秒）", "请求ID", "req_1"),
        &json!(12.5)
    );

    let events = sheet(&workbook, "时间线事件");
    assert_eq!(sheet_rows(events).len(), 4);
    assert_eq!(
        cell(events, "事件", "事件代码", "first_frame"),
        &json!("首帧")
    );
    assert_eq!(
        cell(events, "详情", "事件代码", "playback_end"),
        &json!("window closed")
    );
    assert_eq!(
        cell(events, "相关指标", "事件代码", "first_frame"),
        &json!("video.startup_ms")
    );

    let guide = sheet(&workbook, "指标说明");
    assert_eq!(sheet_rows(guide).len(), 31);
    assert_eq!(
        cell(guide, "定义版本", "指标ID", "video.startup_ms"),
        &json!("1.0.0、1.0.1")
    );
    assert_eq!(
        cell(guide, "本任务要求", "指标ID", "video.startup_ms"),
        &json!("是")
    );
    assert_eq!(
        cell(guide, "单位", "指标ID", "video.startup_ms"),
        &json!("毫秒（ms）")
    );
    assert_eq!(
        cell(guide, "最新样本数", "指标ID", "video.startup_ms"),
        &json!(0)
    );
    assert_eq!(
        cell(guide, "状态摘要", "指标ID", "video.startup_ms"),
        &json!("本次无样本")
    );
    let startup_note = cell(guide, "指标释义", "指标ID", "video.startup_ms")
        .as_str()
        .expect("metric note");
    assert!(startup_note.contains("从发起播放到出现首个可呈现画面"));

    let raw = sheet(&workbook, "附件-任务原始字段");
    assert_eq!(sheet_rows(raw).len(), 3);
    assert_eq!(cell(raw, "范围", "任务ID", "tsk_video"), &json!("run"));
    assert_eq!(
        cell(raw, "状态代码", "任务ID", "tsk_video"),
        &json!("completed")
    );
    assert_eq!(
        cell(raw, "指标ID列表", "任务ID", "tsk_video"),
        &json!(r#"["video.startup_ms","video.dns_ms"]"#)
    );
    assert_eq!(cell(raw, "完整率", "任务ID", "tsk_video"), &json!(0.5));
    assert!(cell_style(raw, "完整率", "任务ID", "tsk_video").contains("fmt:0.00%"));
    assert!(column_width(raw, "完整率") >= 12.0);

    let definitions = sheet(&workbook, "附件-定义版本");
    assert_eq!(sheet_rows(definitions).len(), 6);
    assert_eq!(
        cell(definitions, "单位", "指标ID", "video.startup_ms"),
        &json!("毫秒（ms）")
    );
}

#[test]
fn xlsx_video_fixture_merges_login_block_into_19_missing() {
    let original: ResultSet = serde_json::from_str(SYNTHETIC_VIDEO_FIXTURE)
        .expect("synthetic video fixture must match result contract");
    let path = review_output("fixture_video_login_block.xlsx");
    export_result_set_to_path(&original, ExportFormat::Xlsx, &path)
        .expect("write video fixture XLSX");

    let workbook = read_workbook(&path);
    assert_workbook_layout(&workbook);
    for (name, rows) in [
        ("任务结论", 2),
        ("目标结果", 2),
        ("指标说明", 20),
        ("指标明细", 20),
        ("各次执行", 2),
        ("证据与产物", 2),
        ("请求摘要", 65),
        ("时间线事件", 7),
        ("附件-任务原始字段", 2),
        ("附件-定义版本", 20),
    ] {
        assert_eq!(sheet_rows(sheet(&workbook, name)).len(), rows, "{name}");
    }

    let cover = sheet(&workbook, "开始阅读");
    let cover_text = serde_json::to_string(sheet_rows(cover)).expect("cover text");
    for needle in [
        "需要登录，19 项未采集",
        "播放请求 → 播放目标或播放结束",
        "有效播放上限 60,000 毫秒",
        "最长 90,000 毫秒",
        "窗口内指标 19 项",
        "延后指标 0 项",
    ] {
        assert!(cover_text.contains(needle), "{needle}");
    }
    let opening = cell(cover, "内容", "项目", "这是什么")
        .as_str()
        .expect("opening");
    assert!(opening.contains("任务（task） tsk_fixture_video_login"));
    assert_eq!(
        cell(cover, "内容", "项目", "总体结论"),
        &json!("未取得结果：需要登录，19 项未采集")
    );
    assert_eq!(
        cell(cover, "内容", "项目", "哪里有问题"),
        &json!("1 个目标访问受限：需要登录，19 项未采集")
    );
    assert!(cell(cover, "内容", "项目", "接着看哪张表")
        .as_str()
        .expect("guidance")
        .contains("目标结果"));

    let tasks = sheet(&workbook, "任务结论");
    assert_eq!(
        cell(tasks, "状态", "任务ID", "tsk_fixture_video_login"),
        &json!("已结束")
    );
    assert_eq!(
        cell(tasks, "结论", "任务ID", "tsk_fixture_video_login"),
        &json!("未取得结果：需要登录，19 项未采集")
    );
    assert_eq!(
        cell(tasks, "原因摘要", "任务ID", "tsk_fixture_video_login"),
        &json!("需要登录，19 项未采集")
    );
    assert_eq!(
        cell(tasks, "已测得样本", "任务ID", "tsk_fixture_video_login"),
        &json!(0)
    );
    assert_eq!(
        cell(tasks, "缺失样本", "任务ID", "tsk_fixture_video_login"),
        &json!(19)
    );
    assert_eq!(
        cell(tasks, "访问受限", "任务ID", "tsk_fixture_video_login"),
        &json!(19)
    );
    assert_eq!(
        cell(tasks, "完整率", "任务ID", "tsk_fixture_video_login"),
        &json!("0.00%")
    );
    assert!(column_width(tasks, "完整率") >= 12.0);
    assert_eq!(
        cell(tasks, "播放受限", "任务ID", "tsk_fixture_video_login"),
        &json!(1)
    );
    assert_eq!(
        cell(tasks, "播放成功率", "任务ID", "tsk_fixture_video_login"),
        &json!("—")
    );

    let targets = sheet(&workbook, "目标结果");
    assert_eq!(
        cell(targets, "结论", "任务ID", "tsk_fixture_video_login"),
        &json!("访问受限")
    );
    assert_eq!(
        cell(targets, "原因", "任务ID", "tsk_fixture_video_login"),
        &json!("需要登录，19 项未采集（测试样例：页面要求登录，未进入播放）")
    );
    assert_eq!(
        cell(targets, "已测得样本", "任务ID", "tsk_fixture_video_login"),
        &json!(0)
    );
    assert_eq!(
        cell(targets, "缺失样本", "任务ID", "tsk_fixture_video_login"),
        &json!(19)
    );
    assert_eq!(
        cell(targets, "关键耗时指标", "任务ID", "tsk_fixture_video_login"),
        &json!("有效播放")
    );
    assert_eq!(
        cell(
            targets,
            "首播耗时（毫秒）",
            "任务ID",
            "tsk_fixture_video_login"
        ),
        &Value::Null
    );
    assert_eq!(
        cell(targets, "关键指标", "任务ID", "tsk_fixture_video_login"),
        &json!("—")
    );
    assert_eq!(
        cell(targets, "复测信息", "任务ID", "tsk_fixture_video_login"),
        &json!("共 1 次执行，无重试；最新一次为首次执行")
    );

    let details = sheet(&workbook, "指标明细");
    let blocked_rows = sheet_rows(details)
        .iter()
        .skip(1)
        .filter(|row| row[header_index(details, "原始状态")] == json!("blocked"))
        .count();
    assert_eq!(blocked_rows, 19);
    assert_eq!(
        cell(details, "指标中文名", "指标ID", "video.width_px"),
        &json!("实际视频宽度")
    );
    assert_eq!(
        cell(details, "单位", "指标ID", "video.width_px"),
        &json!("像素（px）")
    );
    assert_eq!(
        cell(
            details,
            "指标中文名",
            "指标ID",
            "video.declared_bitrate_bytes_per_second"
        ),
        &json!("声明码率")
    );
    assert_eq!(
        cell(
            details,
            "单位",
            "指标ID",
            "video.declared_bitrate_bytes_per_second"
        ),
        &json!("字节/秒（byte_per_second）")
    );
    assert_eq!(
        cell(details, "指标中文名", "指标ID", "video.observed_fps"),
        &json!("呈现帧率")
    );
    assert_eq!(
        cell(details, "单位", "指标ID", "video.observed_fps"),
        &json!("帧/秒（frame_per_second）")
    );
    assert_eq!(
        cell(details, "状态", "指标ID", "video.width_px"),
        &json!("访问受限")
    );
    assert_eq!(
        cell(details, "原因", "指标ID", "video.width_px"),
        &json!("需要登录")
    );
    assert_eq!(
        cell(details, "原因代码", "指标ID", "video.width_px"),
        &json!("auth_required")
    );
    assert_eq!(
        cell(details, "数值", "指标ID", "video.width_px"),
        &Value::Null
    );

    let guide = sheet(&workbook, "指标说明");
    assert_eq!(
        cell(guide, "指标中文名", "指标ID", "video.width_px"),
        &json!("实际视频宽度")
    );
    assert_eq!(
        cell(guide, "单位", "指标ID", "video.width_px"),
        &json!("像素（px）")
    );
    assert_eq!(
        cell(guide, "本任务要求", "指标ID", "video.width_px"),
        &json!("是")
    );
    assert_eq!(
        cell(guide, "采集安排", "指标ID", "video.width_px"),
        &json!("窗口内采集")
    );
    assert_eq!(
        cell(guide, "最新样本数", "指标ID", "video.width_px"),
        &json!(1)
    );
    assert_eq!(cell(guide, "已测得", "指标ID", "video.width_px"), &json!(0));
    assert_eq!(
        cell(guide, "缺失计数", "指标ID", "video.width_px"),
        &json!(1)
    );
    assert_eq!(
        cell(guide, "访问受限", "指标ID", "video.width_px"),
        &json!(1)
    );
    assert_eq!(
        cell(guide, "状态摘要", "指标ID", "video.width_px"),
        &json!("需要登录，1 项未采集")
    );
    let note = cell(guide, "指标释义", "指标ID", "video.width_px")
        .as_str()
        .expect("metric note");
    assert!(note.contains("实际视频画面的宽度"));
    assert!(note.contains("单位 像素"));
    assert_eq!(
        cell(guide, "定义版本", "指标ID", "video.width_px"),
        &json!("1.0.0")
    );

    let evidence = sheet(&workbook, "证据与产物");
    assert_eq!(
        cell(evidence, "可见性", "产物ID", "art_fixture_video_requests"),
        &json!("受限（restricted）")
    );
    assert_eq!(
        cell(evidence, "存储引用", "产物ID", "art_fixture_video_requests"),
        &Value::Null
    );
    assert_eq!(
        cell(evidence, "媒体类型", "产物ID", "art_fixture_video_requests"),
        &Value::Null
    );
    assert_eq!(
        cell(
            evidence,
            "大小（字节）",
            "产物ID",
            "art_fixture_video_requests"
        ),
        &Value::Null
    );
    assert_eq!(
        cell(evidence, "SHA-256", "产物ID", "art_fixture_video_requests"),
        &Value::Null
    );
    assert_eq!(
        cell(evidence, "请求数", "产物ID", "art_fixture_video_requests"),
        &json!(64)
    );
    assert_eq!(
        cell(evidence, "说明", "产物ID", "art_fixture_video_requests"),
        &json!("受限产物：仅显示元数据与请求摘要")
    );

    let requests = sheet(&workbook, "请求摘要");
    assert_eq!(
        cell(requests, "字节数", "请求ID", "req_fixture_video_000"),
        &json!(500)
    );
    assert_eq!(
        cell(requests, "状态码", "请求ID", "req_fixture_video_000"),
        &json!(200)
    );
    assert_eq!(
        cell(requests, "耗时（毫秒）", "请求ID", "req_fixture_video_000"),
        &json!(10)
    );
    assert_eq!(
        cell(requests, "资源类型", "请求ID", "req_fixture_video_000"),
        &json!("Document")
    );
    assert_eq!(
        cell(requests, "状态码", "请求ID", "req_fixture_video_063"),
        &Value::Null
    );
    assert_eq!(
        cell(requests, "字节数", "请求ID", "req_fixture_video_063"),
        &Value::Null
    );

    let events = sheet(&workbook, "时间线事件");
    assert_eq!(
        cell(events, "事件", "事件代码", "access_block"),
        &json!("访问受限")
    );
    assert_eq!(
        cell(events, "详情", "事件代码", "access_block"),
        &json!("测试样例：页面要求登录，未进入播放")
    );

    let raw = sheet(&workbook, "附件-任务原始字段");
    assert_eq!(
        cell(raw, "状态代码", "任务ID", "tsk_fixture_video_login"),
        &json!("completed")
    );
    assert!(cell(raw, "指标ID列表", "任务ID", "tsk_fixture_video_login")
        .as_str()
        .expect("metric ids")
        .contains("video.width_px"));
    assert_eq!(
        cell(raw, "完整率", "任务ID", "tsk_fixture_video_login"),
        &json!(0)
    );
    assert!(cell_style(raw, "完整率", "任务ID", "tsk_fixture_video_login").contains("fmt:0.00%"));
    assert!(column_width(raw, "完整率") >= 12.0);
}

#[test]
fn xlsx_website_fixture_keeps_multi_target_and_all_requests() {
    let original: ResultSet = serde_json::from_str(SYNTHETIC_WEBSITE_FIXTURE)
        .expect("synthetic website fixture must match result contract");
    let path = review_output("fixture_website_multi_target.xlsx");
    export_result_set_to_path(&original, ExportFormat::Xlsx, &path)
        .expect("write website fixture XLSX");

    let workbook = read_workbook(&path);
    assert_workbook_layout(&workbook);
    for (name, rows) in [
        ("任务结论", 2),
        ("目标结果", 5),
        ("指标说明", 16),
        ("指标明细", 61),
        ("各次执行", 5),
        ("证据与产物", 4),
        ("请求摘要", 301),
        ("时间线事件", 5),
        ("附件-任务原始字段", 2),
        ("附件-定义版本", 16),
    ] {
        assert_eq!(sheet_rows(sheet(&workbook, name)).len(), rows, "{name}");
    }

    let cover = sheet(&workbook, "开始阅读");
    assert_eq!(
        cell(cover, "内容", "项目", "总体结论"),
        &json!("结果不完整：3/4 项完整；网络故障，15 项未采集")
    );
    assert_eq!(
        cell(cover, "内容", "项目", "哪里有问题"),
        &json!("1 个目标采集失败：网络故障，15 项未采集")
    );

    let tasks = sheet(&workbook, "任务结论");
    assert_eq!(
        cell(tasks, "状态", "任务ID", "tsk_fixture_website_multi"),
        &json!("已结束")
    );
    assert_eq!(
        cell(tasks, "结论", "任务ID", "tsk_fixture_website_multi"),
        &json!("结果不完整：3/4 项完整；网络故障，15 项未采集")
    );
    assert_eq!(
        cell(tasks, "原因摘要", "任务ID", "tsk_fixture_website_multi"),
        &json!("网络故障，15 项未采集")
    );
    assert_eq!(
        cell(tasks, "完整率", "任务ID", "tsk_fixture_website_multi"),
        &json!("75.00%")
    );
    assert!(column_width(tasks, "完整率") >= 12.0);
    assert_eq!(
        cell(tasks, "已测得样本", "任务ID", "tsk_fixture_website_multi"),
        &json!(45)
    );
    assert_eq!(
        cell(tasks, "缺失样本", "任务ID", "tsk_fixture_website_multi"),
        &json!(15)
    );
    assert_eq!(
        cell(tasks, "采集失败", "任务ID", "tsk_fixture_website_multi"),
        &json!(15)
    );

    let targets = sheet(&workbook, "目标结果");
    assert_eq!(
        cell(targets, "结论", "目标", "https://alpha.fixture.test/"),
        &json!("成功")
    );
    assert_eq!(
        cell(targets, "原因", "目标", "https://alpha.fixture.test/"),
        &json!("—")
    );
    assert_eq!(
        cell(
            targets,
            "关键耗时指标",
            "目标",
            "https://alpha.fixture.test/"
        ),
        &json!("加载耗时")
    );
    assert_eq!(
        cell(
            targets,
            "关键耗时（毫秒）",
            "目标",
            "https://alpha.fixture.test/"
        ),
        &json!(905.4)
    );
    assert!(cell_style(
        targets,
        "关键耗时（毫秒）",
        "目标",
        "https://alpha.fixture.test/"
    )
    .contains("fmt:#,##0.0"));
    assert_eq!(
        cell(targets, "状态码", "目标", "https://alpha.fixture.test/"),
        &json!(200)
    );
    let key_metrics = cell(targets, "关键指标", "目标", "https://alpha.fixture.test/")
        .as_str()
        .expect("key metrics text");
    for needle in [
        "First Contentful Paint 480.2 毫秒",
        "Largest Contentful Paint 640.8 毫秒",
        "主文档首字节耗时 48.6 毫秒",
        "累计布局偏移 0.0012 评分",
        "长任务数量 1 计数",
        "已关联资源数量 45 计数",
        "失败资源数量 0 计数",
    ] {
        assert!(key_metrics.contains(needle), "{needle} in {key_metrics}");
    }
    assert_eq!(
        cell(targets, "结论", "目标", "https://delta.fixture.test/"),
        &json!("采集失败")
    );
    assert_eq!(
        cell(targets, "原因", "目标", "https://delta.fixture.test/"),
        &json!("网络故障，15 项未采集（测试样例：页面导航失败 net::ERR_CONNECTION_RESET）")
    );
    assert_eq!(
        cell(targets, "缺失样本", "目标", "https://delta.fixture.test/"),
        &json!(15)
    );

    let details = sheet(&workbook, "指标明细");
    let detail_rows = sheet_rows(details);
    let observed = detail_rows
        .iter()
        .skip(1)
        .filter(|row| row[header_index(details, "原始状态")] == json!("observed"))
        .count();
    let failed = detail_rows
        .iter()
        .skip(1)
        .filter(|row| row[header_index(details, "原始状态")] == json!("collection_failed"))
        .count();
    assert_eq!(observed, 45);
    assert_eq!(failed, 15);
    assert_eq!(
        cell_by_pair(
            details,
            "数值",
            "目标",
            "https://alpha.fixture.test/",
            "指标ID",
            "website.cls"
        ),
        &json!(0.0012)
    );
    assert!(style_by_pair(
        details,
        "数值",
        "目标",
        "https://alpha.fixture.test/",
        "指标ID",
        "website.cls"
    )
    .contains("fmt:0.0000"));
    assert_eq!(
        cell_by_pair(
            details,
            "数值",
            "目标",
            "https://alpha.fixture.test/",
            "指标ID",
            "website.transfer_bytes"
        ),
        &json!(42000)
    );
    assert!(style_by_pair(
        details,
        "数值",
        "目标",
        "https://alpha.fixture.test/",
        "指标ID",
        "website.transfer_bytes"
    )
    .contains("fmt:#,##0"));
    assert_eq!(
        cell_by_pair(
            details,
            "单位",
            "目标",
            "https://alpha.fixture.test/",
            "指标ID",
            "website.response_status"
        ),
        &json!("状态码（status_code）")
    );
    assert_eq!(
        cell_by_pair(
            details,
            "数值",
            "目标",
            "https://delta.fixture.test/",
            "指标ID",
            "website.cls"
        ),
        &Value::Null
    );
    assert_eq!(
        cell_by_pair(
            details,
            "状态",
            "目标",
            "https://delta.fixture.test/",
            "指标ID",
            "website.cls"
        ),
        &json!("采集失败")
    );
    assert_eq!(
        cell_by_pair(
            details,
            "原因",
            "目标",
            "https://delta.fixture.test/",
            "指标ID",
            "website.cls"
        ),
        &json!("网络故障")
    );
    assert_eq!(
        cell_by_pair(
            details,
            "原因代码",
            "目标",
            "https://delta.fixture.test/",
            "指标ID",
            "website.cls"
        ),
        &json!("network_failure")
    );

    let guide = sheet(&workbook, "指标说明");
    assert_eq!(
        cell(guide, "最新样本数", "指标ID", "website.fcp_ms"),
        &json!(4)
    );
    assert_eq!(cell(guide, "已测得", "指标ID", "website.fcp_ms"), &json!(3));
    assert_eq!(
        cell(guide, "缺失计数", "指标ID", "website.fcp_ms"),
        &json!(1)
    );
    assert_eq!(
        cell(guide, "采集失败", "指标ID", "website.fcp_ms"),
        &json!(1)
    );
    assert_eq!(
        cell(guide, "状态摘要", "指标ID", "website.fcp_ms"),
        &json!("网络故障，1 项未采集")
    );
    let status_note = cell(guide, "指标释义", "指标ID", "website.response_status")
        .as_str()
        .expect("metric note");
    assert!(status_note.contains("主文档返回的 HTTP 状态码"));
    assert!(status_note.contains("成功判定 200～399"));
    let fcp_note = cell(guide, "指标释义", "指标ID", "website.fcp_ms")
        .as_str()
        .expect("metric note");
    assert!(fcp_note.contains("首次有内容绘制到屏幕"));

    let evidence = sheet(&workbook, "证据与产物");
    assert_eq!(
        cell(evidence, "可见性", "产物ID", "art_fixture_website_alpha"),
        &json!("用户可见（user）")
    );
    assert_eq!(
        cell(evidence, "请求数", "产物ID", "art_fixture_website_alpha"),
        &json!(60)
    );

    let requests = sheet(&workbook, "请求摘要");
    assert_eq!(
        cell(
            requests,
            "状态码",
            "请求ID",
            "req_fixture_website_alpha_000"
        ),
        &json!(200)
    );
    assert_eq!(
        cell(
            requests,
            "字节数",
            "请求ID",
            "req_fixture_website_alpha_000"
        ),
        &json!(34510)
    );
    assert!(cell(
        requests,
        "耗时（毫秒）",
        "请求ID",
        "req_fixture_website_alpha_000"
    )
    .as_f64()
    .is_some_and(|value| value > 0.0));
    assert_eq!(
        cell_by_pair(
            requests,
            "资源类型",
            "目标",
            "https://alpha.fixture.test/",
            "请求ID",
            "req_fixture_website_alpha_000"
        ),
        &json!("Document")
    );

    let events = sheet(&workbook, "时间线事件");
    assert_eq!(
        cell(events, "事件", "事件代码", "navigate_start"),
        &json!("开始导航")
    );
    assert_eq!(
        cell(events, "详情", "事件代码", "navigate_start"),
        &json!("https://alpha.fixture.test/")
    );

    let raw = sheet(&workbook, "附件-任务原始字段");
    assert_eq!(
        cell(raw, "状态代码", "任务ID", "tsk_fixture_website_multi"),
        &json!("completed")
    );
    assert!(
        cell(raw, "指标ID列表", "任务ID", "tsk_fixture_website_multi")
            .as_str()
            .expect("metric ids")
            .contains("website.fcp_ms")
    );
    assert_eq!(
        cell(raw, "完整率", "任务ID", "tsk_fixture_website_multi"),
        &json!(0.75)
    );
    assert!(cell_style(raw, "完整率", "任务ID", "tsk_fixture_website_multi").contains("fmt:0.00%"));
    assert!(column_width(raw, "完整率") >= 12.0);
}

#[test]
fn xlsx_average_sheet_averages_latest_attempts_across_repeats() {
    let mut value: Value =
        serde_json::from_str(SYNTHETIC_WEBSITE_FIXTURE).expect("website fixture");
    let task = &mut value["tasks"][0]["task"];
    task["target_count"] = json!(2);
    task["repeat_count"] = json!(2);
    let items = value["tasks"][0]["items"]
        .as_array_mut()
        .expect("website items");
    items[1]["target"] = items[0]["target"].clone();
    items[1]["repeat_index"] = json!(2);
    items[3]["target"] = items[2]["target"].clone();
    items[3]["repeat_index"] = json!(2);
    let result: ResultSet = serde_json::from_value(value).expect("repeated website result");
    let path = review_output("fixture_average_repeats.xlsx");
    export_result_set_to_path(&result, ExportFormat::Xlsx, &path).expect("write average XLSX");

    let workbook = read_workbook(&path);
    assert_workbook_layout(&workbook);
    let average = sheet(&workbook, "平均值汇总");
    assert_eq!(sheet_rows(average).len(), 3);
    let alpha = "https://alpha.fixture.test/";
    let gamma = "https://gamma.fixture.test/";
    assert_eq!(
        cell(average, "平均值结论", "目标", alpha),
        &json!("已计算平均值（2 次）")
    );
    assert_eq!(cell(average, "测试次数", "目标", alpha), &json!(2));
    assert_eq!(cell(average, "有结果的测试次数", "目标", alpha), &json!(2));
    assert_eq!(
        cell(average, "平均关键耗时（毫秒）", "目标", alpha),
        &json!(940.9)
    );
    assert!(cell(average, "平均指标", "目标", alpha)
        .as_str()
        .expect("average metrics")
        .contains("Largest Contentful Paint 676.3 毫秒（2 次）"));
    assert_eq!(
        cell(average, "平均值结论", "目标", gamma),
        &json!("部分平均（1 / 2 次有结果）")
    );
    assert_eq!(cell(average, "测试次数", "目标", gamma), &json!(2));
    assert_eq!(cell(average, "有结果的测试次数", "目标", gamma), &json!(1));
    assert_eq!(
        cell(average, "平均关键耗时（毫秒）", "目标", gamma),
        &json!(1048.4)
    );
}

#[test]
fn export_formats_declare_matching_extensions_and_content_types() {
    assert_eq!(ExportFormat::Xlsx.extension(), "xlsx");
    assert_eq!(ExportFormat::XlsxLegacy.extension(), "xlsx");
    assert_eq!(ExportFormat::Csv.extension(), "csv");
    assert_eq!(ExportFormat::Json.extension(), "json");
    assert!(ExportFormat::Xlsx.content_type().contains("spreadsheetml"));
    assert!(ExportFormat::XlsxLegacy
        .content_type()
        .contains("spreadsheetml"));
    assert!(ExportFormat::Csv.content_type().starts_with("text/csv"));
    assert!(ExportFormat::Json
        .content_type()
        .starts_with("application/json"));

    let directory = TempDirectory::new("dispatch");
    let original = fixture();
    for format in [ExportFormat::Xlsx, ExportFormat::Csv, ExportFormat::Json] {
        let path = directory.file(&format!("report.{}", format.extension()));
        export_result_set_to_path(&original, format, &path).expect("write dispatched format");
        assert!(Path::new(&path).is_file());
        assert_eq!(
            fs::read(&path).expect("read dispatched file"),
            export_result_set(&original, format).expect("render dispatched bytes")
        );
    }
}

fn legacy_task_fixture(task_type: TaskType, metrics: &[(&str, f64, Unit)]) -> ResultSet {
    let mut result: ResultSet = serde_json::from_str(SYNTHETIC_WEBSITE_FIXTURE)
        .expect("synthetic website fixture must match result contract");
    result.tasks.truncate(1);
    let task_result = &mut result.tasks[0];
    task_result.task.task_type = task_type;
    task_result.items.truncate(1);
    let item = &mut task_result.items[0];
    let latest = item
        .attempts
        .iter()
        .position(|attempt| Some(&attempt.attempt_id) == item.latest_attempt_id.as_ref())
        .unwrap_or(item.attempts.len().saturating_sub(1));
    let mut attempt = item.attempts.swap_remove(latest);
    let template = attempt
        .samples
        .iter()
        .find(|sample| sample.status == SampleStatus::Observed)
        .expect("synthetic observed sample")
        .clone();
    attempt.status = crate::measurement::model::AttemptStatus::Completed;
    attempt.validity = crate::measurement::model::Validity::Valid;
    attempt.error = None;
    attempt.playback = None;
    attempt.artifacts.clear();
    attempt.samples = metrics
        .iter()
        .map(|(metric_id, value, unit)| {
            let mut sample: Sample = template.clone();
            sample.sample_id = format!("smp_{metric_id}");
            sample.metric_id = (*metric_id).to_string();
            sample.definition_version = "1.0.0".to_string();
            sample.status = SampleStatus::Observed;
            sample.value = Some(*value);
            sample.unit = *unit;
            sample.reason = None;
            sample
        })
        .collect();
    item.latest_attempt_id = Some(attempt.attempt_id.clone());
    item.attempts = vec![attempt];
    result
}

#[test]
fn xlsx_legacy_export_keeps_original_task_layout_for_each_type() {
    let video: ResultSet = serde_json::from_str(SYNTHETIC_VIDEO_FIXTURE)
        .expect("synthetic video fixture must match result contract");
    let video_path = review_output("fixture_legacy_video.xlsx");
    export_result_set_to_path(&video, ExportFormat::XlsxLegacy, &video_path)
        .expect("write legacy video XLSX");
    let video_book = read_workbook(&video_path);
    assert_eq!(sheet_names(&video_book), vec!["Sheet1"]);
    let video_sheet = sheet(&video_book, "Sheet1");
    assert_eq!(
        headers(video_sheet),
        vec![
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
            "错误"
        ]
    );
    assert_eq!(video_sheet["freeze_rows"], 1);
    assert_eq!(video_sheet["autofilter"], false);
    assert_eq!(sheet_rows(video_sheet).len(), 2);
    let video_row = &sheet_rows(video_sheet)[1];
    assert_eq!(
        video_row[1],
        "https://video.fixture.test/watch/fixture-login"
    );
    assert_eq!(video_row[6], "失败");
    assert_eq!(video_row[14], "测试样例：页面要求登录，未进入播放");

    let website: ResultSet = serde_json::from_str(SYNTHETIC_WEBSITE_FIXTURE)
        .expect("synthetic website fixture must match result contract");
    let website_path = review_output("fixture_legacy_website.xlsx");
    export_result_set_to_path(&website, ExportFormat::XlsxLegacy, &website_path)
        .expect("write legacy website XLSX");
    let website_book = read_workbook(&website_path);
    assert_eq!(sheet_names(&website_book), vec!["Sheet1"]);
    let website_sheet = sheet(&website_book, "Sheet1");
    assert_eq!(
        headers(website_sheet),
        vec![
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
            "字体(KB)"
        ]
    );
    assert_eq!(sheet_rows(website_sheet).len(), 5);
    let website_row = &sheet_rows(website_sheet)[1];
    assert_eq!(website_row[0], 1);
    assert_eq!(website_row[1], "https://alpha.fixture.test/");
    assert_eq!(website_row[2], 12.5);
    assert_eq!(website_row[3], "100");
    assert_eq!(website_row[4], 34.2);
    assert_eq!(website_row[5], "100");
    assert_eq!(website_row[10], 60);
    assert_eq!(website_row[11], 328.125);
    let last_row = sheet_rows(website_sheet).last().unwrap();
    assert_eq!(last_row[5], "0");

    let download = legacy_task_fixture(
        TaskType::Download,
        &[
            ("download.dns_ms", 12.0, Unit::Ms),
            ("download.tcp_ms", 34.0, Unit::Ms),
            (
                "download.rate_bytes_per_second",
                1_250_000.0,
                Unit::BytePerSecond,
            ),
        ],
    );
    let download_path = review_output("fixture_legacy_download.xlsx");
    export_result_set_to_path(&download, ExportFormat::XlsxLegacy, &download_path)
        .expect("write legacy download XLSX");
    let download_book = read_workbook(&download_path);
    let download_sheet = sheet(&download_book, "Sheet1");
    assert_eq!(
        headers(download_sheet),
        vec![
            "序号",
            "URL",
            "文件DNS时延(ms)",
            "DNS解析成功率(%)",
            "文件TCP连接时延(ms)",
            "文件下载速率(Mbps)",
            "文件下载成功率(%)"
        ]
    );
    let download_row = &sheet_rows(download_sheet)[1];
    assert_eq!(download_row[2], 12);
    assert_eq!(download_row[3], "100");
    assert_eq!(download_row[5], 10);
    assert_eq!(download_row[6], "100");

    let ping = legacy_task_fixture(
        TaskType::Ping,
        &[
            ("ping.packet_loss_ratio", 0.25, Unit::Ratio),
            ("ping.rtt_mean_ms", 18.5, Unit::Ms),
            ("ping.rtt_jitter_ms", 1.2, Unit::Ms),
        ],
    );
    let ping_path = review_output("fixture_legacy_ping.xlsx");
    export_result_set_to_path(&ping, ExportFormat::XlsxLegacy, &ping_path)
        .expect("write legacy ping XLSX");
    let ping_book = read_workbook(&ping_path);
    let ping_sheet = sheet(&ping_book, "Sheet1");
    assert_eq!(
        headers(ping_sheet),
        vec![
            "序号",
            "目标主机",
            "平均时延(ms)",
            "丢包率(%)",
            "抖动(ms)",
            "成功率(%)",
            "错误"
        ]
    );
    let ping_row = &sheet_rows(ping_sheet)[1];
    assert_eq!(ping_row[2], 18.5);
    assert_eq!(ping_row[3], 25);
    assert_eq!(ping_row[4], 1.2);
    assert_eq!(ping_row[5], "100");
    assert!(ping_row[6].is_null() || ping_row[6] == "");

    let run = fixture();
    let run_path = review_output("fixture_legacy_run.xlsx");
    export_result_set_to_path(&run, ExportFormat::XlsxLegacy, &run_path)
        .expect("write legacy run XLSX");
    let run_book = read_workbook(&run_path);
    assert_eq!(
        sheet_names(&run_book),
        vec!["任务概览", "网站测试", "视频测试"]
    );
    let overview = sheet(&run_book, "任务概览");
    assert_eq!(headers(overview), vec!["任务ID", "任务类型", "状态", "URL"]);
    let video_run = sheet(&run_book, "视频测试");
    assert_eq!(
        headers(video_run),
        vec![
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
            "错误"
        ]
    );
    assert_eq!(sheet_rows(video_run).len(), 1 + 2);
    let website_run = sheet(&run_book, "网站测试");
    assert_eq!(
        headers(website_run),
        vec![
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
            "字体(KB)"
        ]
    );
}
