use std::path::PathBuf;

use chrono::{SecondsFormat, Utc};
use serde_json::json;
use sqlx::SqlitePool;
use uuid::Uuid;

use super::catalog::{definition, mode_policy};
use super::model::{
    Artifact, ArtifactKind, ArtifactVisibility, Attempt, AttemptError, AttemptStatus,
    CreateTaskRequest, InvalidReason, Mode, Playback, PlaybackState, Reason, ReasonCode,
    RequestSummary, Sample, SampleStatus, Source, StartupEvidence, TaskStatus, TaskType,
    TimelineEvent, TimelineEventKind, Validity, Window,
};
use super::repository::{
    create_task, ensure_schema, import_legacy, read_legacy_task, read_task_page, read_task_results,
    save_attempt, set_item_platform, set_task_status,
};
use super::rules::{aggregate_numeric, resolve_task_request, validate_catalog};

async fn temporary_database() -> (PathBuf, SqlitePool) {
    let path = std::env::temp_dir().join(format!(
        "netpulse-contract-{}-{}.sqlite",
        std::process::id(),
        Uuid::new_v4().simple()
    ));
    let pool = crate::database::init_db(path.to_string_lossy().as_ref())
        .await
        .expect("temporary database initializes");
    (path, pool)
}

async fn remove_database(path: PathBuf, pool: SqlitePool) {
    pool.close().await;
    let _ = std::fs::remove_file(&path);
    let wal = PathBuf::from(format!("{}-wal", path.display()));
    let shm = PathBuf::from(format!("{}-shm", path.display()));
    let _ = std::fs::remove_file(wal);
    let _ = std::fs::remove_file(shm);
}

fn at(start: &str, offset_ms: i64) -> String {
    (chrono::DateTime::parse_from_rfc3339(start).unwrap() + chrono::Duration::milliseconds(offset_ms))
        .with_timezone(&Utc)
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn window(start: &str, from_ms: i64, to_ms: i64) -> Window {
    Window {
        started_at: at(start, from_ms),
        ended_at: at(start, to_ms),
    }
}

fn video_playback(state: PlaybackState) -> Playback {
    Playback {
        state,
        play_success: state == PlaybackState::Played,
        ended: false,
        canceled: false,
        startup_evidence: match state {
            PlaybackState::Played => Some(StartupEvidence::Rvfc),
            _ => None,
        },
    }
}

fn required_samples(
    sample_prefix: &str,
    task: &super::model::Task,
    attempt_start: &str,
    finished: &str,
    status: SampleStatus,
    reason: ReasonCode,
) -> Vec<Sample> {
    let policy = mode_policy(task.task_type, task.mode);
    let mut samples = Vec::new();
    for metric_id in &task.metric_ids {
        let metric = definition(metric_id).unwrap();
        let (observed, status, reason) = if task.mode == Mode::Quick && status == SampleStatus::Observed {
            match metric_id.as_str() {
                "video.dns_ms" => (Some(0.0), SampleStatus::Observed, None),
                "video.tcp_ms" => (Some(2.5), SampleStatus::Observed, None),
                "video.http_status" => (Some(200.0), SampleStatus::Observed, None),
                "video.startup_ms" => (Some(512.3), SampleStatus::Observed, None),
                "video.media_payload_bytes" => (Some(2048.0), SampleStatus::Observed, None),
                "video.manifest_bytes" => (Some(0.0), SampleStatus::Observed, None),
                "video.segment_count" => (Some(1.0), SampleStatus::Observed, None),
                _ => (None, status, Some(reason)),
            }
        } else {
            (None, status, Some(reason))
        };
        samples.push(Sample {
            sample_id: format!("{sample_prefix}_{}_{}", metric_id.replace('.', "_"), samples.len()),
            metric_id: metric_id.clone(),
            definition_version: metric.version.clone(),
            status,
            value: observed,
            unit: metric.unit,
            source: Source {
                kind: metric.source_kind,
                name: format!("probe.{}", metric.metric_id),
                version: Some("test-1".into()),
            },
            precision_digits: metric.precision_digits,
            observed_window: window(
                attempt_start,
                1,
                std::cmp::max(
                    2,
                    chrono::DateTime::parse_from_rfc3339(finished)
                        .unwrap()
                        .signed_duration_since(chrono::DateTime::parse_from_rfc3339(attempt_start).unwrap())
                        .num_milliseconds(),
                ),
            ),
            reason: reason.map(|code| Reason {
                code,
                message: Some("deterministic integration fixture".into()),
            }),
        });
    }
    for metric_id in &policy.deferred_metric_ids {
        let metric = definition(metric_id).unwrap();
        samples.push(Sample {
            sample_id: format!("{sample_prefix}_{}_{}", metric_id.replace('.', "_"), samples.len()),
            metric_id: metric_id.clone(),
            definition_version: metric.version.clone(),
            status: SampleStatus::NotCollected,
            value: None,
            unit: metric.unit,
            source: Source {
                kind: metric.source_kind,
                name: format!("probe.{}", metric.metric_id),
                version: Some("test-1".into()),
            },
            precision_digits: metric.precision_digits,
            observed_window: window(
                attempt_start,
                1,
                std::cmp::max(
                    2,
                    chrono::DateTime::parse_from_rfc3339(finished)
                        .unwrap()
                        .signed_duration_since(chrono::DateTime::parse_from_rfc3339(attempt_start).unwrap())
                        .num_milliseconds(),
                ),
            ),
            reason: Some(Reason {
                code: ReasonCode::WindowClosed,
                message: None,
            }),
        })
    }
    samples
}

fn attempt_shell(
    task: &super::model::Task,
    attempt_id: &str,
    sequence: u32,
    started_at: &str,
) -> Attempt {
    let playback = (task.task_type == TaskType::Video).then(|| video_playback(PlaybackState::NotStarted));
    Attempt {
        attempt_id: attempt_id.to_string(),
        sequence,
        kind: if sequence == 1 { "initial" } else { "retry" }.into(),
        retry_of_attempt_id: None,
        status: AttemptStatus::Running,
        validity: Validity::Valid,
        invalid_reasons: Vec::new(),
        playback,
        started_at: started_at.to_string(),
        finished_at: None,
        error: None,
        samples: Vec::new(),
        artifacts: Vec::new(),
        events: Vec::new(),
    }
}

#[tokio::test]
async fn real_sqlite_preserves_attempts_repeats_and_summary_rules() {
    let (path, pool) = temporary_database().await;
    validate_catalog().expect("bundled catalog is internally valid");
    let quick = mode_policy(TaskType::Video, Mode::Quick);
    assert_eq!(quick.metric_ids.len(), 7);
    assert_eq!(quick.deferred_metric_ids.len(), 9);
    let web_quick = mode_policy(TaskType::Website, Mode::Quick);
    assert!(web_quick.metric_ids.contains(&"website.fcp_ms".into()));
    assert!(web_quick.metric_ids.contains(&"website.lcp_ms".into()));
    assert!(web_quick.metric_ids.contains(&"website.cls".into()));
    let full = mode_policy(TaskType::Video, Mode::Full);
    assert_eq!(full.window.effective_play_ms, Some(60_000));
    assert_eq!(full.window.max_wall_ms, Some(90_000));

    let request = CreateTaskRequest {
        task_type: Some(TaskType::Video),
        mode: Some(Mode::Quick),
        targets: Some(vec!["https://video.example.test/watch/42".into()]),
        repeat_count: Some(1),
        max_attempts: Some(2),
        metric_ids: None,
    };
    let detail = create_task(&pool, "usr_contract", &request, "2026-01-01T00:00:00.000Z")
        .await
        .expect("task is inserted");
    assert_eq!(detail.task.status, TaskStatus::Queued);
    assert_eq!(detail.items.len(), 1);
    assert_eq!(detail.task.execution.not_started, 1);
    let task_id = detail.task.task_id.clone();
    let item_id = detail.items[0].item_id.clone();
    assert_eq!(detail.items[0].platform.as_deref(), Some("unknown"));
    let resolved = set_item_platform(&pool, &task_id, &item_id, Some("generic"))
        .await
        .expect("video item platform metadata is persisted");
    assert_eq!(resolved.items[0].platform.as_deref(), Some("generic"));
    let running = set_task_status(&pool, &task_id, TaskStatus::Running, "2026-01-01T00:00:01.000Z")
        .await
        .expect("task starts");
    assert_eq!(running.task.status, TaskStatus::Running);

    let first_id = "att_contract_1";
    let first = attempt_shell(&running.task, first_id, 1, "2026-01-01T00:00:02.000Z");
    save_attempt(&pool, &task_id, &item_id, &first)
        .await
        .expect("running attempt is persisted without child rows");
    let first_terminal = Attempt {
        status: AttemptStatus::Failed,
        finished_at: Some(at("2026-01-01T00:00:02.000Z", 1000)),
        error: Some(AttemptError {
            code: "timeout".into(),
            message: "collector exceeded its run budget".into(),
        }),
        playback: Some(video_playback(PlaybackState::Failed)),
        samples: required_samples(
            "smp_attempt1",
            &running.task,
            "2026-01-01T00:00:02.000Z",
            &at("2026-01-01T00:00:02.000Z", 1000),
            SampleStatus::CollectionFailed,
            ReasonCode::Timeout,
        ).into_iter().filter(|sample| running.task.metric_ids.contains(&sample.metric_id)).collect(),
        ..first
    };
    save_attempt(&pool, &task_id, &item_id, &first_terminal)
        .await
        .expect("running attempt transitions to failed");
    let second_start = at("2026-01-01T00:00:02.000Z", 1100);
    let mut second = attempt_shell(&running.task, "att_contract_2", 2, &second_start);
    second.kind = "retry".into();
    second.retry_of_attempt_id = Some(first_id.into());
    second.status = AttemptStatus::Completed;
    second.finished_at = Some(at(&second_start, 1000));
    second.playback = Some(video_playback(PlaybackState::Played));
    second.samples = required_samples(
        "smp_attempt2",
        &running.task,
        &second_start,
        second.finished_at.as_deref().unwrap(),
        SampleStatus::Observed,
        ReasonCode::Timeout,
    );
    second.artifacts = vec![
        Artifact {
            artifact_id: "art_contract_shot".into(),
            kind: ArtifactKind::Screenshot,
            created_at: at(&second_start, 900),
            captured_window: window(&second_start, 100, 900),
            visibility: ArtifactVisibility::User,
            media_type: Some("image/png".into()),
            storage_key: Some("screenshots/contract.png".into()),
            size_bytes: Some(1200),
            sha256: Some("a".repeat(64)),
            requests: None,
        },
        Artifact {
            artifact_id: "art_contract_requests".into(),
            kind: ArtifactKind::RequestSummary,
            created_at: at(&second_start, 950),
            captured_window: window(&second_start, 100, 900),
            visibility: ArtifactVisibility::Restricted,
            media_type: None,
            storage_key: None,
            size_bytes: None,
            sha256: None,
            requests: Some(vec![RequestSummary {
                request_id: "req-1".into(),
                status: Some(200),
                bytes: Some(2048),
                duration_ms: Some(321.5),
                resource_type: "media".into(),
            }]),
        },
    ];
    second.events = vec![
        TimelineEvent {
            at_ms: 0.0,
            kind: TimelineEventKind::NavigateStart,
            source: Source {
                kind: super::model::SourceKind::Browser,
                name: "player.probe".into(),
                version: Some("test-1".into()),
            },
            detail: None,
            metric_ids: Vec::new(),
        },
        TimelineEvent {
            at_ms: 512.3,
            kind: TimelineEventKind::FirstFrame,
            source: Source {
                kind: super::model::SourceKind::Player,
                name: "player.rvfc".into(),
                version: Some("test-1".into()),
            },
            detail: None,
            metric_ids: vec!["video.startup_ms".into()],
        },
    ];
    save_attempt(&pool, &task_id, &item_id, &second)
        .await
        .expect("retry is appended as a new attempt on the same item");
    let completed = set_task_status(&pool, &task_id, TaskStatus::Completed, "2026-01-01T00:00:05.000Z")
        .await
        .expect("task lifecycle closes only after every item has a terminal latest attempt");
    assert_eq!(completed.task.status, TaskStatus::Completed);
    assert_eq!(completed.task.execution.completed, 1);
    assert_eq!(completed.task.completeness.numerator, 1);
    assert_eq!(completed.task.completeness.denominator, 1);
    assert_eq!(completed.task.completeness.rate, Some(1.0));
    let playback = completed.task.playback.as_ref().unwrap();
    assert_eq!(playback.played, 1);
    assert_eq!(playback.denominator, 1);
    assert_eq!(playback.rate, Some(1.0));

    let result = read_task_results(&pool, &task_id, "2026-01-01T00:00:06.000Z")
        .await
        .expect("result set reads back");
    assert_eq!(result.tasks[0].items[0].attempts.len(), 2);
    assert_eq!(result.tasks[0].items[0].latest_attempt_id.as_deref(), Some("att_contract_2"));
    assert_eq!(result.tasks[0].items[0].attempts[1].samples.len(), 16);
    let zero = result.tasks[0].items[0].attempts[1]
        .samples
        .iter()
        .find(|sample| sample.metric_id == "video.manifest_bytes")
        .unwrap();
    assert_eq!(zero.status, SampleStatus::Observed);
    assert_eq!(zero.value, Some(0.0));
    let deferred = result.tasks[0].items[0].attempts[1]
        .samples
        .iter()
        .find(|sample| sample.metric_id == "video.rebuffer_count")
        .unwrap();
    assert_eq!(deferred.status, SampleStatus::NotCollected);
    assert_eq!(deferred.value, None);
    assert_eq!(result.tasks[0].items[0].attempts[1].artifacts.len(), 2);
    assert_eq!(result.tasks[0].items[0].attempts[1].events.len(), 2);
    let replay = read_task_results(&pool, &task_id, "2026-01-01T00:00:06.000Z")
        .await
        .expect("reads are repeatable");
    assert_eq!(replay.tasks[0].items[0].attempts.len(), 2);

    let immutable = save_attempt(&pool, &task_id, &item_id, &first_terminal).await;
    assert!(immutable.is_err());
    let successor = Attempt {
        attempt_id: "att_contract_3".into(),
        sequence: 3,
        kind: "retry".into(),
        retry_of_attempt_id: Some("att_contract_2".into()),
        ..attempt_shell(&running.task, "att_contract_3", 3, "2026-01-01T00:00:10.000Z")
    };
    assert!(save_attempt(&pool, &task_id, &item_id, &successor).await.is_err());

    let repeated = CreateTaskRequest {
        task_type: Some(TaskType::Video),
        mode: Some(Mode::Quick),
        targets: Some(vec!["https://video.example.test/watch/42".into()]),
        repeat_count: Some(2),
        max_attempts: Some(1),
        metric_ids: None,
    };
    let repeated = create_task(&pool, "usr_contract", &repeated, "2026-01-01T00:00:07.000Z")
        .await
        .unwrap();
    assert_eq!(repeated.items.len(), 2);
    assert_eq!(repeated.items[0].repeat_index, 1);
    assert_eq!(repeated.items[1].repeat_index, 2);
    assert_eq!(repeated.task.completeness.denominator, 2);
    let mut duplicate = request;
    duplicate.targets = Some(vec![
        "https://video.example.test/watch/42".into(),
        "https://video.example.test/watch/42".into(),
    ]);
    assert!(resolve_task_request(&duplicate).is_err());

    let metric = definition("video.segment_count").unwrap();
    let sample = Sample {
        sample_id: "smp_bad".into(),
        metric_id: metric.metric_id.clone(),
        definition_version: metric.version.clone(),
        status: SampleStatus::Observed,
        value: Some(1.5),
        unit: metric.unit,
        source: Source {
            kind: metric.source_kind,
            name: "probe".into(),
            version: None,
        },
        precision_digits: metric.precision_digits,
        observed_window: Window {
            started_at: "2026-01-01T00:00:00.000Z".into(),
            ended_at: "2026-01-01T00:00:01.000Z".into(),
        },
        reason: None,
    };
    let (_, _, count) = aggregate_numeric(&[&sample], metric, super::model::Aggregation::Mean);
    assert_eq!(count, 1);
    remove_database(path, pool).await;
}

#[tokio::test]
async fn legacy_rows_are_snapshotted_without_rewriting_old_tables() {
    let (path, pool) = temporary_database().await;
    sqlx::query("INSERT INTO users (id, username, password_hash, role, created_at, updated_at) VALUES ('u-old', 'legacy', 'hash', 'user', '2025-01-01T00:00:00Z', '2025-01-01T00:00:00Z')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO test_task (id, user_id, task_type, status, config, created_at, started_at, finished_at) VALUES ('old-web', 'u-old', 'website', 'completed', ?, '2025-01-01T00:00:00Z', '2025-01-01T00:00:01Z', '2025-01-01T00:00:02Z')")
        .bind(json!({"repeat_count": 3}).to_string())
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO website_result (id, task_id, url, load_event_ms, test_count, created_at) VALUES ('old-w-row', 'old-web', 'https://legacy.example.test', 123.5, 3, '2025-01-01T00:00:02Z')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO video_result (id, task_id, url, play_success, first_play_time_ms, test_count, created_at) VALUES ('old-v-row', 'old-web', 'https://legacy.example.test/video', 1, 432.1, 2, '2025-01-01T00:00:02Z')")
        .execute(&pool)
        .await
        .ok();
    sqlx::query("INSERT INTO task_log (id, task_id, level, message, created_at) VALUES ('old-log', 'old-web', 'info', 'old run finished', '2025-01-01T00:00:02Z')")
        .execute(&pool)
        .await
        .unwrap();
    import_legacy(&pool).await.expect("legacy snapshot imports");
    let first_load: String = sqlx::query_scalar(
        "SELECT result_rows_json FROM v2_legacy_task_snapshot WHERE legacy_task_id = 'old-web'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT json_extract(result_rows_json, '$[0].test_count') FROM v2_legacy_task_snapshot WHERE legacy_task_id = 'old-web'")
            .fetch_one(&pool)
            .await
            .unwrap(),
        3
    );
    let logs: String = sqlx::query_scalar(
        "SELECT logs_json FROM v2_legacy_task_snapshot WHERE legacy_task_id = 'old-web'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(logs.contains("old run finished"));
    sqlx::query("UPDATE website_result SET load_event_ms = 999.0 WHERE id = 'old-w-row'")
        .execute(&pool)
        .await
        .unwrap();
    import_legacy(&pool).await.expect("import is idempotent");
    let second_load: String = sqlx::query_scalar(
        "SELECT result_rows_json FROM v2_legacy_task_snapshot WHERE legacy_task_id = 'old-web'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(first_load, second_load);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT CAST(load_event_ms AS INTEGER) FROM website_result WHERE id = 'old-w-row'")
            .fetch_one(&pool)
            .await
            .unwrap(),
        999
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM v2_legacy_task_snapshot")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
    let owned = read_legacy_task(&pool, "u-old", "old-web")
        .await
        .unwrap()
        .expect("owner reads legacy snapshot");
    assert_eq!(owned.legacy_task_id, "old-web");
    assert_eq!(owned.semantics.repeat_count, Some(3));
    assert!(owned.read_only);
    assert!(read_legacy_task(&pool, "u-other", "old-web").await.unwrap().is_none());
    ensure_schema(&pool).await.expect("new schema migration is idempotent");
    remove_database(path, pool).await;
}

#[tokio::test]
async fn failed_attempt_write_rolls_back_attempt_and_earlier_samples() {
    let (path, pool) = temporary_database().await;
    let request = CreateTaskRequest {
        task_type: Some(TaskType::Video),
        mode: Some(Mode::Quick),
        targets: Some(vec!["https://video.example.test/watch/77".into()]),
        repeat_count: Some(1),
        max_attempts: Some(3),
        metric_ids: None,
    };
    let detail = create_task(&pool, "usr_rollback", &request, "2026-01-01T02:00:00.000Z")
        .await
        .unwrap();
    let task_id = detail.task.task_id;
    let item_id = detail.items[0].item_id.clone();
    let running = set_task_status(&pool, &task_id, TaskStatus::Running, "2026-01-01T02:00:01.000Z")
        .await
        .unwrap();
    let first_start = "2026-01-01T02:00:02.000Z";
    let first = Attempt {
        attempt_id: "att_rollback_1".into(),
        sequence: 1,
        kind: "initial".into(),
        retry_of_attempt_id: None,
        status: AttemptStatus::Failed,
        validity: Validity::Valid,
        invalid_reasons: Vec::new(),
        playback: Some(video_playback(PlaybackState::Failed)),
        started_at: first_start.into(),
        finished_at: Some(at(first_start, 1000)),
        error: Some(AttemptError {
            code: "timeout".into(),
            message: "fixture timeout".into(),
        }),
        samples: required_samples(
            "smp_rollback_1",
            &running.task,
            first_start,
            &at(first_start, 1000),
            SampleStatus::CollectionFailed,
            ReasonCode::Timeout,
        ),
        artifacts: Vec::new(),
        events: Vec::new(),
    };
    save_attempt(&pool, &task_id, &item_id, &first).await.unwrap();
    let second_start = at(first_start, 1100);
    let mut second_samples = required_samples(
        "smp_rollback_2",
        &running.task,
        &second_start,
        &at(&second_start, 1000),
        SampleStatus::Observed,
        ReasonCode::Timeout,
    );
    second_samples.last_mut().unwrap().sample_id = first.samples[0].sample_id.clone();
    let second = Attempt {
        attempt_id: "att_rollback_2".into(),
        sequence: 2,
        kind: "retry".into(),
        retry_of_attempt_id: Some(first.attempt_id.clone()),
        status: AttemptStatus::Completed,
        validity: Validity::Valid,
        invalid_reasons: Vec::new(),
        playback: Some(video_playback(PlaybackState::Played)),
        started_at: second_start.clone(),
        finished_at: Some(at(&second_start, 1000)),
        error: None,
        samples: second_samples,
        artifacts: Vec::new(),
        events: Vec::new(),
    };
    assert!(save_attempt(&pool, &task_id, &item_id, &second).await.is_err());
    let stored = read_task_results(&pool, &task_id, "2026-01-01T02:00:10.000Z")
        .await
        .unwrap();
    assert_eq!(stored.tasks[0].items[0].attempts.len(), 1);
    assert_eq!(stored.tasks[0].items[0].latest_attempt_id.as_deref(), Some("att_rollback_1"));
    assert_eq!(stored.tasks[0].task.execution.failed, 1);
    assert_eq!(stored.tasks[0].task.completeness.rate, Some(0.0));
    let attempt_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM v2_attempt WHERE item_id = ?")
        .bind(&item_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(attempt_count, 1);
    let first_sample_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM v2_sample WHERE attempt_id = 'att_rollback_1'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(first_sample_count, 16);
    let rolled_back_samples: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM v2_sample WHERE attempt_id = 'att_rollback_2'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rolled_back_samples, 0);
    let status: String = sqlx::query_scalar("SELECT status FROM v2_task WHERE id = ?")
        .bind(&task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(status, "running");
    remove_database(path, pool).await;
}

#[tokio::test]
async fn concurrent_retries_append_at_most_one_attempt() {
    let (path, pool) = temporary_database().await;
    let request = CreateTaskRequest {
        task_type: Some(TaskType::Video),
        mode: Some(Mode::Quick),
        targets: Some(vec!["https://video.example.test/watch/88".into()]),
        repeat_count: Some(1),
        max_attempts: Some(3),
        metric_ids: None,
    };
    let detail = create_task(&pool, "usr_race", &request, "2026-01-01T03:00:00.000Z")
        .await
        .unwrap();
    let task_id = detail.task.task_id;
    let item_id = detail.items[0].item_id.clone();
    let running = set_task_status(&pool, &task_id, TaskStatus::Running, "2026-01-01T03:00:01.000Z")
        .await
        .unwrap();
    let first_start = "2026-01-01T03:00:02.000Z";
    let first = Attempt {
        attempt_id: "att_race_1".into(),
        sequence: 1,
        kind: "initial".into(),
        retry_of_attempt_id: None,
        status: AttemptStatus::Failed,
        validity: Validity::Valid,
        invalid_reasons: Vec::new(),
        playback: Some(video_playback(PlaybackState::Failed)),
        started_at: first_start.into(),
        finished_at: Some(at(first_start, 1000)),
        error: Some(AttemptError {
            code: "timeout".into(),
            message: "fixture timeout".into(),
        }),
        samples: required_samples(
            "smp_race_1",
            &running.task,
            first_start,
            &at(first_start, 1000),
            SampleStatus::CollectionFailed,
            ReasonCode::Timeout,
        ),
        artifacts: Vec::new(),
        events: Vec::new(),
    };
    save_attempt(&pool, &task_id, &item_id, &first).await.unwrap();
    let build_retry = |attempt_id: &str, prefix: &str| {
        let start = "2026-01-01T03:00:04.000Z";
        let finish = at(start, 1000);
        Attempt {
            attempt_id: attempt_id.into(),
            sequence: 2,
            kind: "retry".into(),
            retry_of_attempt_id: Some(first.attempt_id.clone()),
            status: AttemptStatus::Completed,
            validity: Validity::Valid,
            invalid_reasons: Vec::new(),
            playback: Some(video_playback(PlaybackState::Played)),
            started_at: start.into(),
            finished_at: Some(finish.clone()),
            error: None,
            samples: required_samples(
                prefix,
                &running.task,
                start,
                &finish,
                SampleStatus::Observed,
                ReasonCode::Timeout,
            ),
            artifacts: Vec::new(),
            events: Vec::new(),
        }
    };
    let left = build_retry("att_race_2a", "smp_race_2a");
    let right = build_retry("att_race_2b", "smp_race_2b");
    let (left_result, right_result) = tokio::join!(
        save_attempt(&pool, &task_id, &item_id, &left),
        save_attempt(&pool, &task_id, &item_id, &right),
    );
    assert_ne!(left_result.is_ok(), right_result.is_ok());
    let stored = read_task_results(&pool, &task_id, "2026-01-01T03:00:10.000Z")
        .await
        .unwrap();
    assert_eq!(stored.tasks[0].items[0].attempts.len(), 2);
    assert_eq!(
        stored.tasks[0].items[0].attempts[0].attempt_id,
        "att_race_1"
    );
    assert!(matches!(
        stored.tasks[0].items[0].attempts[1].attempt_id.as_str(),
        "att_race_2a" | "att_race_2b"
    ));
    remove_database(path, pool).await;
}

#[tokio::test]
async fn cancellation_terminates_running_attempt_atomically_and_blocks_rewrite() {
    let (path, pool) = temporary_database().await;
    let request = CreateTaskRequest {
        task_type: Some(TaskType::Video),
        mode: Some(Mode::Quick),
        targets: Some(vec!["https://video.example.test/watch/99".into()]),
        repeat_count: Some(1),
        max_attempts: Some(3),
        metric_ids: None,
    };
    let detail = create_task(&pool, "usr_cancel", &request, "2026-01-01T04:00:00.000Z")
        .await
        .unwrap();
    let task_id = detail.task.task_id;
    let item_id = detail.items[0].item_id.clone();
    let running = set_task_status(&pool, &task_id, TaskStatus::Running, "2026-01-01T04:00:01.000Z")
        .await
        .unwrap();
    let mut active = attempt_shell(&running.task, "att_cancel_1", 1, "2026-01-01T04:00:02.000Z");
    active.playback = None;
    save_attempt(&pool, &task_id, &item_id, &active)
        .await
        .expect("running video attempt may omit placeholder playback");
    let (completed, cancelled) = tokio::join!(
        set_task_status(&pool, &task_id, TaskStatus::Completed, "2026-01-01T04:00:03.000Z"),
        set_task_status(&pool, &task_id, TaskStatus::Cancelled, "2026-01-01T04:00:03.000Z"),
    );
    assert!(completed.is_err());
    let cancelled = cancelled.expect("cancellation wins and commits atomically");
    assert_eq!(cancelled.task.status, TaskStatus::Cancelled);
    let result = read_task_results(&pool, &task_id, "2026-01-01T04:00:04.000Z")
        .await
        .unwrap();
    let attempt = &result.tasks[0].items[0].attempts[0];
    assert_eq!(attempt.status, AttemptStatus::Cancelled);
    assert_eq!(attempt.validity, Validity::Invalid);
    assert_eq!(attempt.invalid_reasons, vec![InvalidReason::CanceledPartial]);
    assert_eq!(attempt.error.as_ref().unwrap().code, "canceled_by_user");
    assert_eq!(attempt.samples.len(), 7);
    assert!(attempt.samples.iter().all(|sample| {
        sample.status == SampleStatus::NotCollected
            && sample.reason.as_ref().map(|reason| reason.code) == Some(ReasonCode::CanceledPartial)
    }));
    let playback = attempt.playback.as_ref().unwrap();
    assert_eq!(playback.state, PlaybackState::NotStarted);
    assert!(playback.canceled);
    assert!(!playback.ended);
    assert_eq!(attempt.events.last().unwrap().kind, TimelineEventKind::Canceled);
    assert_eq!(result.tasks[0].task.execution.cancelled, 1);
    assert_eq!(result.tasks[0].task.completeness.rate, Some(0.0));
    let playback_summary = result.tasks[0].task.playback.as_ref().unwrap();
    assert_eq!(playback_summary.denominator, 0);
    assert_eq!(playback_summary.rate, None);
    assert_eq!(playback_summary.not_started, 0);

    let retry_start = "2026-01-01T04:00:05.000Z";
    let mut retry = attempt_shell(&running.task, "att_cancel_2", 2, retry_start);
    retry.kind = "retry".into();
    retry.retry_of_attempt_id = Some(active.attempt_id.clone());
    retry.status = AttemptStatus::Completed;
    retry.finished_at = Some(at(retry_start, 1000));
    retry.playback = Some(video_playback(PlaybackState::Played));
    retry.samples = required_samples(
        "smp_cancel_2",
        &running.task,
        retry_start,
        retry.finished_at.as_deref().unwrap(),
        SampleStatus::Observed,
        ReasonCode::Timeout,
    );
    assert!(save_attempt(&pool, &task_id, &item_id, &retry).await.is_err());
    assert!(set_task_status(&pool, &task_id, TaskStatus::Completed, "2026-01-01T04:00:06.000Z")
        .await
        .is_err());
    let stored = read_task_results(&pool, &task_id, "2026-01-01T04:00:07.000Z")
        .await
        .unwrap();
    assert_eq!(stored.tasks[0].items[0].attempts.len(), 1);
    assert_eq!(stored.tasks[0].task.status, TaskStatus::Cancelled);
    let cancel_events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM v2_attempt_event WHERE attempt_id = 'att_cancel_1' AND kind = 'canceled'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(cancel_events, 1);
    let finished_status: Option<String> = sqlx::query_scalar(
        "SELECT json_extract(payload_json, '$.status') FROM v2_event WHERE attempt_id = 'att_cancel_1' AND event_type = 'attempt.finished' ORDER BY sequence DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(finished_status.as_deref(), Some("cancelled"));
    let sample_events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM v2_event WHERE attempt_id = 'att_cancel_1' AND event_type = 'sample.recorded'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(sample_events, 7);
    remove_database(path, pool).await;
}

#[tokio::test]
async fn paged_summaries_match_authoritative_task_results() {
    let (path, pool) = temporary_database().await;
    let request = |target: &str| CreateTaskRequest {
        task_type: Some(TaskType::Video),
        mode: Some(Mode::Quick),
        targets: Some(vec![target.into()]),
        repeat_count: Some(1),
        max_attempts: Some(2),
        metric_ids: None,
    };
    let finished = create_task(&pool, "usr_page", &request("https://video.example.test/page/a"), "2026-01-01T05:00:00.000Z")
        .await
        .unwrap();
    let finished_task_id = finished.task.task_id.clone();
    let finished_item_id = finished.items[0].item_id.clone();
    let finished_running = set_task_status(&pool, &finished_task_id, TaskStatus::Running, "2026-01-01T05:00:01.000Z")
        .await
        .unwrap();
    let attempt_start = "2026-01-01T05:00:02.000Z";
    let terminal = Attempt {
        attempt_id: "att_page_finished_1".into(),
        sequence: 1,
        kind: "initial".into(),
        retry_of_attempt_id: None,
        status: AttemptStatus::Completed,
        validity: Validity::Valid,
        invalid_reasons: Vec::new(),
        playback: Some(video_playback(PlaybackState::Played)),
        started_at: attempt_start.into(),
        finished_at: Some(at(attempt_start, 1000)),
        error: None,
        samples: required_samples(
            "smp_page_finished",
            &finished_running.task,
            attempt_start,
            &at(attempt_start, 1000),
            SampleStatus::Observed,
            ReasonCode::Timeout,
        ),
        artifacts: Vec::new(),
        events: Vec::new(),
    };
    save_attempt(&pool, &finished_task_id, &finished_item_id, &terminal)
        .await
        .unwrap();
    set_task_status(&pool, &finished_task_id, TaskStatus::Completed, "2026-01-01T05:00:04.000Z")
        .await
        .unwrap();
    let queued = create_task(&pool, "usr_page", &request("https://video.example.test/page/b"), "2026-01-01T05:01:00.000Z")
        .await
        .unwrap();
    let active_detail = create_task(&pool, "usr_page", &request("https://video.example.test/page/c"), "2026-01-01T05:02:00.000Z")
        .await
        .unwrap();
    let active_task_id = active_detail.task.task_id.clone();
    let active_item_id = active_detail.items[0].item_id.clone();
    let active_running = set_task_status(&pool, &active_task_id, TaskStatus::Running, "2026-01-01T05:02:01.000Z")
        .await
        .unwrap();
    let mut active_attempt = attempt_shell(&active_running.task, "att_page_active_1", 1, "2026-01-01T05:02:02.000Z");
    active_attempt.playback = None;
    save_attempt(&pool, &active_task_id, &active_item_id, &active_attempt)
        .await
        .unwrap();
    let all = read_task_results(&pool, &finished_task_id, "2026-01-01T05:03:00.000Z")
        .await
        .unwrap();
    assert_eq!(all.tasks[0].task.completeness.rate, Some(1.0));
    let first = read_task_page(&pool, "usr_page", 1, 2).await.unwrap();
    assert_eq!(first.total, 3);
    assert_eq!(first.items.len(), 2);
    assert_eq!(first.items[0].task_id, active_task_id);
    assert_eq!(first.items[1].task_id, queued.task.task_id);
    let second = read_task_page(&pool, "usr_page", 2, 2).await.unwrap();
    assert_eq!(second.total, 3);
    assert_eq!(second.items.len(), 1);
    assert_eq!(second.items[0].task_id, finished_task_id);
    for task in first.items.iter().chain(second.items.iter()) {
        let authoritative = read_task_results(&pool, &task.task_id, "2026-01-01T05:03:00.000Z")
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(task).unwrap(),
            serde_json::to_value(&authoritative.tasks[0].task).unwrap()
        );
    }
    let active_page_task = &first.items[0];
    assert_eq!(active_page_task.execution.running, 1);
    assert_eq!(active_page_task.playback.as_ref().unwrap().denominator, 0);
    remove_database(path, pool).await;
}

#[test]
fn task_limits_enforce_targets_and_checked_planned_items() {
    let targets = |count: usize| -> Vec<String> {
        (0..count)
            .map(|index| format!("https://limit-{index}.example.test/path"))
            .collect()
    };
    let too_many = CreateTaskRequest {
        task_type: Some(TaskType::Website),
        mode: Some(Mode::Quick),
        targets: Some(targets(1001)),
        repeat_count: Some(1),
        max_attempts: Some(1),
        metric_ids: None,
    };
    assert!(resolve_task_request(&too_many).is_err());
    let too_many_items = CreateTaskRequest {
        targets: Some(targets(1000)),
        repeat_count: Some(6),
        ..too_many.clone()
    };
    assert!(resolve_task_request(&too_many_items).is_err());
    let maximum = CreateTaskRequest {
        targets: Some(targets(1000)),
        repeat_count: Some(5),
        ..too_many.clone()
    };
    let resolved = resolve_task_request(&maximum).unwrap();
    assert_eq!(resolved.targets.len(), 1000);
    assert_eq!(resolved.repeat_count, 5);
    let overflow = CreateTaskRequest {
        targets: Some(targets(101)),
        repeat_count: Some(51),
        ..too_many
    };
    assert!(resolve_task_request(&overflow).is_err());
}
