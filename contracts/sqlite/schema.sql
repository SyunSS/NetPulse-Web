CREATE TABLE IF NOT EXISTS v2_plan (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    name TEXT NOT NULL,
    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
    cron_expression TEXT,
    cron_timezone TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    CHECK ((cron_expression IS NULL AND cron_timezone IS NULL) OR (cron_expression IS NOT NULL AND cron_timezone IS NOT NULL))
);

CREATE TABLE IF NOT EXISTS v2_plan_item (
    id TEXT PRIMARY KEY,
    plan_id TEXT NOT NULL REFERENCES v2_plan(id) ON DELETE CASCADE,
    task_type TEXT NOT NULL CHECK (task_type IN ('website', 'video', 'download', 'ping')),
    mode TEXT NOT NULL CHECK (mode IN ('quick', 'full')),
    target TEXT NOT NULL,
    repeat_count INTEGER NOT NULL CHECK (repeat_count BETWEEN 1 AND 100),
    max_attempts INTEGER NOT NULL CHECK (max_attempts BETWEEN 1 AND 100),
    metric_ids_json TEXT NOT NULL CHECK (json_valid(metric_ids_json)),
    order_index INTEGER NOT NULL CHECK (order_index >= 0),
    created_at TEXT NOT NULL,
    UNIQUE (plan_id, order_index)
);

CREATE TABLE IF NOT EXISTS v2_plan_run (
    id TEXT PRIMARY KEY,
    plan_id TEXT NOT NULL REFERENCES v2_plan(id) ON DELETE RESTRICT,
    trigger_kind TEXT NOT NULL CHECK (trigger_kind IN ('manual', 'scheduled')),
    status TEXT NOT NULL CHECK (status IN ('queued', 'running', 'completed', 'failed', 'cancelled')),
    scheduled_at TEXT,
    started_at TEXT,
    finished_at TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS v2_task (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    plan_id TEXT REFERENCES v2_plan(id) ON DELETE RESTRICT,
    plan_run_id TEXT REFERENCES v2_plan_run(id) ON DELETE RESTRICT,
    task_type TEXT NOT NULL CHECK (task_type IN ('website', 'video', 'download', 'ping')),
    mode TEXT NOT NULL CHECK (mode IN ('quick', 'full')),
    target_count INTEGER NOT NULL CHECK (target_count >= 1),
    repeat_count INTEGER NOT NULL CHECK (repeat_count BETWEEN 1 AND 100),
    max_attempts INTEGER NOT NULL CHECK (max_attempts BETWEEN 1 AND 100),
    metric_catalog_version TEXT NOT NULL,
    metric_ids_json TEXT NOT NULL CHECK (json_valid(metric_ids_json)),
    status TEXT NOT NULL CHECK (status IN ('queued', 'running', 'completed', 'failed', 'cancelled')),
    created_at TEXT NOT NULL,
    started_at TEXT,
    finished_at TEXT,
    CHECK (plan_run_id IS NULL OR plan_id IS NOT NULL)
);

CREATE TABLE IF NOT EXISTS v2_item (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES v2_task(id) ON DELETE CASCADE,
    target TEXT NOT NULL,
    platform_key TEXT,
    target_index INTEGER NOT NULL CHECK (target_index >= 0),
    repeat_index INTEGER NOT NULL CHECK (repeat_index >= 1),
    created_at TEXT NOT NULL,
    UNIQUE (task_id, target_index, repeat_index)
);

CREATE TABLE IF NOT EXISTS v2_attempt (
    id TEXT PRIMARY KEY,
    item_id TEXT NOT NULL REFERENCES v2_item(id) ON DELETE CASCADE,
    sequence INTEGER NOT NULL CHECK (sequence >= 1),
    kind TEXT NOT NULL CHECK (kind IN ('initial', 'retry')),
    retry_of_attempt_id TEXT REFERENCES v2_attempt(id) ON DELETE RESTRICT,
    status TEXT NOT NULL CHECK (status IN ('running', 'completed', 'failed', 'cancelled')),
    validity TEXT NOT NULL CHECK (validity IN ('valid', 'invalid')),
    invalid_reasons_json TEXT NOT NULL CHECK (json_valid(invalid_reasons_json)),
    playback_json TEXT CHECK (playback_json IS NULL OR json_valid(playback_json)),
    started_at TEXT NOT NULL,
    finished_at TEXT,
    error_code TEXT,
    error_message TEXT,
    UNIQUE (item_id, sequence),
    CHECK ((kind = 'initial' AND retry_of_attempt_id IS NULL) OR (kind = 'retry' AND retry_of_attempt_id IS NOT NULL)),
    CHECK ((status = 'running' AND finished_at IS NULL) OR (status <> 'running' AND finished_at IS NOT NULL))
);

CREATE TABLE IF NOT EXISTS v2_sample (
    id TEXT PRIMARY KEY,
    attempt_id TEXT NOT NULL REFERENCES v2_attempt(id) ON DELETE CASCADE,
    metric_id TEXT NOT NULL,
    definition_version TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('observed', 'nullable', 'not_collected', 'unsupported', 'collection_failed', 'blocked')),
    value REAL,
    unit TEXT NOT NULL,
    source_kind TEXT NOT NULL,
    source_name TEXT NOT NULL,
    source_version TEXT,
    precision_digits INTEGER NOT NULL CHECK (precision_digits BETWEEN 0 AND 6),
    window_started_at TEXT NOT NULL,
    window_ended_at TEXT NOT NULL,
    reason_code TEXT,
    reason_message TEXT,
    UNIQUE (attempt_id, metric_id),
    CHECK ((status = 'observed' AND value IS NOT NULL AND reason_code IS NULL) OR (status <> 'observed' AND value IS NULL AND reason_code IS NOT NULL))
);

CREATE TABLE IF NOT EXISTS v2_attempt_event (
    attempt_id TEXT NOT NULL REFERENCES v2_attempt(id) ON DELETE CASCADE,
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    at_ms REAL NOT NULL CHECK (at_ms >= 0),
    kind TEXT NOT NULL,
    source_kind TEXT NOT NULL,
    source_name TEXT NOT NULL,
    source_version TEXT,
    detail TEXT,
    metric_ids_json TEXT NOT NULL CHECK (json_valid(metric_ids_json)),
    PRIMARY KEY (attempt_id, ordinal)
);

CREATE TABLE IF NOT EXISTS v2_artifact (
    id TEXT PRIMARY KEY,
    attempt_id TEXT NOT NULL REFERENCES v2_attempt(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('screenshot', 'trace', 'har', 'request_summary', 'probe')),
    created_at TEXT NOT NULL,
    window_started_at TEXT NOT NULL,
    window_ended_at TEXT NOT NULL,
    visibility TEXT NOT NULL CHECK (visibility IN ('user', 'restricted')),
    media_type TEXT,
    storage_key TEXT,
    size_bytes INTEGER CHECK (size_bytes IS NULL OR size_bytes >= 0),
    sha256 TEXT,
    requests_json TEXT CHECK (requests_json IS NULL OR json_valid(requests_json)),
    CHECK ((kind = 'screenshot' AND media_type IS NOT NULL AND storage_key IS NOT NULL AND size_bytes IS NOT NULL AND sha256 IS NOT NULL AND requests_json IS NULL) OR kind <> 'screenshot'),
    CHECK ((kind = 'request_summary' AND requests_json IS NOT NULL AND media_type IS NULL AND storage_key IS NULL AND size_bytes IS NULL AND sha256 IS NULL) OR kind <> 'request_summary')
);

CREATE TABLE IF NOT EXISTS v2_definition (
    metric_id TEXT NOT NULL,
    version TEXT NOT NULL,
    definition_json TEXT NOT NULL CHECK (json_valid(definition_json)),
    PRIMARY KEY (metric_id, version)
);

CREATE TABLE IF NOT EXISTS v2_event (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    occurred_at TEXT NOT NULL,
    event_type TEXT NOT NULL,
    task_id TEXT,
    plan_id TEXT,
    plan_run_id TEXT,
    item_id TEXT,
    attempt_id TEXT,
    sample_id TEXT,
    payload_json TEXT NOT NULL CHECK (json_valid(payload_json))
);

CREATE INDEX IF NOT EXISTS v2_task_created ON v2_task(created_at, id);
CREATE INDEX IF NOT EXISTS v2_task_plan_run ON v2_task(plan_run_id, id);
CREATE INDEX IF NOT EXISTS v2_item_task ON v2_item(task_id, target_index, repeat_index);
CREATE INDEX IF NOT EXISTS v2_attempt_item ON v2_attempt(item_id, sequence);
CREATE INDEX IF NOT EXISTS v2_sample_attempt ON v2_sample(attempt_id, metric_id);
CREATE INDEX IF NOT EXISTS v2_event_type_sequence ON v2_event(event_type, sequence);
CREATE INDEX IF NOT EXISTS v2_event_task_sequence ON v2_event(task_id, sequence);
CREATE INDEX IF NOT EXISTS v2_event_run_sequence ON v2_event(plan_run_id, sequence);
