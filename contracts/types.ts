export type Timestamp = string;
export type TaskType = "website" | "video" | "download" | "ping";
export type Mode = "quick" | "full";
export type ModeKey = `${TaskType}.${Mode}`;
export type Unit =
  | "ms" | "byte" | "count" | "ratio" | "score" | "px"
  | "byte_per_second" | "frame_per_second" | "status_code";
export type SourceKind =
  | "dns" | "tcp" | "tls" | "http" | "browser" | "player" | "network" | "derived" | "import";
export type SampleStatus =
  | "observed" | "nullable" | "not_collected" | "unsupported" | "collection_failed" | "blocked";
export type AttemptStatus = "running" | "completed" | "failed" | "cancelled";
export type TaskStatus = "queued" | "running" | "completed" | "failed" | "cancelled";
export type Validity = "valid" | "invalid";
export type InvalidReason = "document_hidden" | "playback_rate_changed" | "canceled_partial" | "probe_conflict";
export type PlaybackState = "played" | "failed" | "blocked" | "not_started";
export type StartupEvidence = "rvfc" | "loadeddata";
export type Aggregation = "mean" | "sum" | "min" | "max" | "success_ratio";
export type ReasonCode =
  | "not_applicable" | "connect_reused" | "no_candidates" | "no_paint" | "no_observation"
  | "bytes_from_cache" | "bytes_unattributed_mse" | "bytes_unattributed_blob" | "resource_timing_unavailable"
  | "window_closed" | "canceled_partial" | "canceled" | "collector_not_scheduled" | "not_reached"
  | "not_exposed" | "codec_unsupported" | "drm_protected"
  | "timeout" | "process_exit" | "protocol_error" | "decode_error" | "storage_error" | "engine_not_available" | "network_failure"
  | "permission_denied" | "auth_required" | "anti_bot_blocked" | "policy_blocked" | "autoplay_blocked" | "region_blocked";

export interface Source {
  kind: SourceKind;
  name: string;
  version: string | null;
}

export interface Window {
  started_at: Timestamp;
  ended_at: Timestamp;
}

export interface Reason {
  code: ReasonCode;
  message?: string;
}

interface SampleBase {
  sample_id: string;
  metric_id: string;
  definition_version: string;
  unit: Unit;
  source: Source;
  precision_digits: number;
  observed_window: Window;
}

export type Sample =
  | (SampleBase & {status: "observed"; value: number; reason?: never})
  | (SampleBase & {
      status: "nullable" | "not_collected" | "unsupported" | "collection_failed" | "blocked";
      value: null;
      reason: Reason;
    });

export interface SuccessWhen {
  operator: "between";
  lower: number;
  upper: number;
}

export interface MetricDefinition {
  metric_id: string;
  version: string;
  label: string;
  value_type: "integer" | "number";
  unit: Unit;
  precision_digits: number;
  nullable: boolean;
  minimum: number;
  maximum: number | null;
  source_kind: SourceKind;
  aggregations: Aggregation[];
  success_when?: SuccessWhen;
  modes: ModeKey[];
}

export interface ModePolicy {
  mode: ModeKey;
  metric_ids: string[];
  deferred_metric_ids: string[];
  window: {
    start_event: "navigation_start" | "play_request" | "download_start" | "ping_start";
    stop_event:
      | "navigation_settled" | "navigation_observers_settled" | "first_frame_or_ended"
      | "playback_target_or_ended" | "byte_budget_or_complete" | "sample_budget_or_complete";
    stop_delay_ms: number | null;
    effective_play_ms: number | null;
    max_wall_ms: number | null;
    max_bytes: number | null;
    max_samples: number | null;
  };
}

export interface MetricsCatalog {
  catalog_version: string;
  modes: ModePolicy[];
  metrics: MetricDefinition[];
}

export interface Playback {
  state: PlaybackState;
  play_success: boolean;
  ended: boolean;
  canceled: boolean;
  startup_evidence: StartupEvidence | null;
}

export interface AttemptError {
  code: string;
  message: string;
}

export interface TimelineEvent {
  at_ms: number;
  kind:
    | "navigate_start" | "player_ready" | "first_frame" | "buffer_start" | "buffer_end"
    | "playback_end" | "access_block" | "collect_timeout" | "canceled"
    | "download_start" | "first_byte" | "ping_start";
  source: Source;
  detail: string | null;
  metric_ids: string[];
}

export interface RequestSummary {
  request_id: string;
  status: number | null;
  bytes: number | null;
  duration_ms: number | null;
  resource_type: string;
}

export interface Artifact {
  artifact_id: string;
  kind: "screenshot" | "trace" | "har" | "request_summary" | "probe";
  created_at: Timestamp;
  captured_window: Window;
  visibility: "user" | "restricted";
  media_type: string | null;
  storage_key: string | null;
  size_bytes: number | null;
  sha256: string | null;
  requests: RequestSummary[] | null;
}

export interface Attempt {
  attempt_id: string;
  sequence: number;
  kind: "initial" | "retry";
  retry_of_attempt_id: string | null;
  status: AttemptStatus;
  validity: Validity;
  invalid_reasons: InvalidReason[];
  playback: Playback | null;
  started_at: Timestamp;
  finished_at: Timestamp | null;
  error: AttemptError | null;
  samples: Sample[];
  artifacts: Artifact[];
  events: TimelineEvent[];
}

export interface Item {
  item_id: string;
  target: string;
  platform: string | null;
  repeat_index: number;
  latest_attempt_id: string | null;
  attempts: Attempt[];
}

export interface ExecutionSummary {
  planned: number;
  not_started: number;
  running: number;
  completed: number;
  failed: number;
  cancelled: number;
}

export interface Coverage {
  numerator: number;
  denominator: number;
  rate: number | null;
}

export interface PlaybackSummary {
  played: number;
  failed: number;
  blocked: number;
  not_started: number;
  denominator: number;
  rate: number | null;
}

export interface Task {
  task_id: string;
  task_type: TaskType;
  mode: Mode;
  target_count: number;
  repeat_count: number;
  max_attempts: number;
  metric_ids: string[];
  status: TaskStatus;
  created_at: Timestamp;
  started_at: Timestamp | null;
  finished_at: Timestamp | null;
  plan_id: string | null;
  plan_run_id: string | null;
  execution: ExecutionSummary;
  completeness: Coverage;
  playback: PlaybackSummary | null;
}

export interface TaskResults {
  task: Task;
  items: Item[];
}

export interface DefinitionRef {
  metric_id: string;
  version: string;
}

export interface ResultSummary {
  execution: ExecutionSummary;
  completeness: Coverage;
  playback: PlaybackSummary | null;
}

export interface ResultSet {
  scope: "task" | "run";
  scope_id: string;
  generated_at: Timestamp;
  definitions: DefinitionRef[];
  summary: ResultSummary;
  tasks: TaskResults[];
}

export interface TaskItemState {
  item_id: string;
  target: string;
  platform: string | null;
  repeat_index: number;
  latest_attempt_id: string | null;
  attempt_ids: string[];
}

export interface TaskDetail {
  task: Task;
  metric_definitions: MetricDefinition[];
  items: TaskItemState[];
}

export interface CreateTaskRequest {
  task_type: TaskType;
  mode: Mode;
  targets: string[];
  repeat_count?: number;
  max_attempts?: number;
  metric_ids?: string[];
}

export interface RetryTaskRequest {
  item_ids: string[];
}

export interface Schedule {
  cron: string;
  timezone: string;
}

export interface Plan {
  plan_id: string;
  name: string;
  enabled: boolean;
  schedule: Schedule | null;
  created_at: Timestamp;
  updated_at: Timestamp;
}

export interface PlanItem {
  plan_item_id: string;
  task_type: TaskType;
  mode: Mode;
  target: string;
  repeat_count: number;
  max_attempts: number;
  metric_ids: string[];
  order_index: number;
}

export interface PlanDetail {
  plan: Plan;
  items: PlanItem[];
}

export interface PlanCreateRequest {
  name: string;
  enabled?: boolean;
  schedule?: Schedule | null;
  items: Array<Omit<PlanItem, "plan_item_id" | "order_index" | "repeat_count" | "max_attempts" | "metric_ids"> & {
    repeat_count?: number;
    max_attempts?: number;
    metric_ids?: string[];
  }>;
}

export interface PlanRun {
  plan_run_id: string;
  plan_id: string;
  trigger: "manual" | "scheduled";
  status: TaskStatus;
  scheduled_at: Timestamp | null;
  started_at: Timestamp | null;
  finished_at: Timestamp | null;
  created_at: Timestamp;
  task_ids: string[];
}

export interface Page<T> {
  page: number;
  page_size: number;
  total: number;
  items: T[];
}

export type TaskPage = Page<Task>;
export type PlanPage = Page<PlanDetail>;
export type PlanRunPage = Page<PlanRun>;

export interface OverviewQuery {
  from: Timestamp;
  to: Timestamp;
  timezone: string;
  granularity: "total" | "hour" | "day" | "week" | "month";
  dimensions: Array<"target" | "task_type" | "mode" | "plan_id" | "platform">;
  metrics: Array<{metric_id: string; aggregation: Aggregation}>;
  filters: {task_types?: TaskType[]; modes?: Mode[]; plan_ids?: string[]; targets?: string[]; platforms?: string[]};
  comparison: "none" | "previous_period";
  anomaly_rule: {minimum_denominator: number; relative_change_threshold: number} | null;
}

export interface Aggregate {
  metric_id: string;
  definition_version: string;
  unit: Unit;
  aggregation: Aggregation;
  value: number | null;
  numerator: number;
  denominator: number;
  status: "observed" | "no_data" | "nullable" | "not_collected" | "unsupported" | "collection_failed" | "blocked";
  counts: Record<SampleStatus, number>;
}

export interface OverviewDimensions {
  target?: string;
  task_type?: TaskType;
  mode?: Mode;
  plan_id?: string | null;
  platform?: string | null;
}

export interface Series {
  bucket_start: Timestamp | null;
  dimensions: OverviewDimensions;
  aggregates: Aggregate[];
  completeness: Coverage;
  playback: PlaybackSummary | null;
  execution: ExecutionSummary;
}

export interface Anomaly {
  kind: "collection_failed" | "blocked" | "not_collected" | "no_data" | "value_shift";
  metric_id: string | null;
  bucket_start: Timestamp | null;
  dimensions: OverviewDimensions;
  baseline: number | null;
  current: number | null;
  evidence: Array<{task_id: string; item_id: string; attempt_id: string; sample_id: string | null}>;
}

export interface Overview {
  generated_at: Timestamp;
  query: OverviewQuery;
  series: Series[];
  comparison: {from: Timestamp; to: Timestamp; series: Series[]} | null;
  anomalies: Anomaly[];
}

export interface Event {
  sequence: number;
  occurred_at: Timestamp;
  type:
    | "task.created" | "task.started" | "task.finished" | "attempt.started" | "attempt.finished"
    | "sample.recorded" | "artifact.recorded" | "plan.run.started" | "plan.run.finished";
  task_id: string | null;
  plan_id: string | null;
  plan_run_id: string | null;
  item_id: string | null;
  attempt_id: string | null;
  sample_id: string | null;
  payload: {status: string | null; error_code: string | null};
}

export interface EventPage {
  events: Event[];
  next_cursor: string;
  has_more: boolean;
}

export interface ApiResponse<T> {
  request_id: string;
  data: T;
}

export interface ApiError {
  request_id: string;
  error: {
    code: "invalid_request" | "not_found" | "forbidden" | "conflict" | "cursor_invalid" | "unsupported_mode" | "rate_limited" | "internal";
    message: string;
    retryable: boolean;
  };
}

export interface ExportContext {
  task_id: string;
  task_type: TaskType;
  mode: Mode;
  platform: string | null;
  plan_id: string | null;
  plan_run_id: string | null;
  target: string;
  repeat_index: number;
  item_id: string;
  attempt_id: string;
  attempt_sequence: number;
  attempt_kind: "initial" | "retry";
  attempt_status: AttemptStatus;
  validity: Validity;
  playback_state: PlaybackState | null;
}

export type ExportLine =
  | {
      kind: "export_header";
      export_version: "1.0.0";
      generated_at: Timestamp;
      scope: {kind: "task" | "run"; id: string};
      catalog_version: string;
      selected_metrics: DefinitionRef[];
      task_ids: string[];
      counts: {tasks: number; items: number; attempts: number; samples: number; artifacts: number};
    }
  | {
      kind: "metric";
      export_version: "1.0.0";
      context: ExportContext;
      sample_id: string;
      metric_id: string;
      definition_version: string;
      status: SampleStatus;
      value: number | null;
      unit: Unit;
      source: Source;
      precision_digits: number;
      observed_window: Window;
      reason: Reason | null;
    }
  | {kind: "artifact"; export_version: "1.0.0"; context: ExportContext; artifact: Artifact}
  | {kind: "task_summary"; export_version: "1.0.0"; task: Task};

export interface LegacyTask {
  legacy_task_id: string;
  task_type: TaskType;
  status: "pending" | "running" | "completed" | "failed" | "cancelled";
  created_at: string;
  started_at: string | null;
  finished_at: string | null;
  config: unknown;
  result: {kind: "website_result" | "video_result" | "download_result" | "ping_result"; rows: Array<Record<string, unknown>>} | null;
  logs: Array<{level: string; message: string; created_at: string}>;
  read_only: true;
  semantics: {aggregation: "legacy_preaggregated"; repeat_count: number | null; retry_visible: false};
}
