use serde::{Deserialize, Serialize};

pub type Id = String;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskType {
    Website,
    Video,
    Download,
    Ping,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Quick,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModeKey {
    #[serde(rename = "website.quick")]
    WebsiteQuick,
    #[serde(rename = "website.full")]
    WebsiteFull,
    #[serde(rename = "video.quick")]
    VideoQuick,
    #[serde(rename = "video.full")]
    VideoFull,
    #[serde(rename = "download.quick")]
    DownloadQuick,
    #[serde(rename = "download.full")]
    DownloadFull,
    #[serde(rename = "ping.quick")]
    PingQuick,
    #[serde(rename = "ping.full")]
    PingFull,
}

impl ModeKey {
    pub fn from_task(task_type: TaskType, mode: Mode) -> Self {
        match (task_type, mode) {
            (TaskType::Website, Mode::Quick) => Self::WebsiteQuick,
            (TaskType::Website, Mode::Full) => Self::WebsiteFull,
            (TaskType::Video, Mode::Quick) => Self::VideoQuick,
            (TaskType::Video, Mode::Full) => Self::VideoFull,
            (TaskType::Download, Mode::Quick) => Self::DownloadQuick,
            (TaskType::Download, Mode::Full) => Self::DownloadFull,
            (TaskType::Ping, Mode::Quick) => Self::PingQuick,
            (TaskType::Ping, Mode::Full) => Self::PingFull,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    Ms,
    Byte,
    Count,
    Ratio,
    Score,
    Px,
    BytePerSecond,
    FramePerSecond,
    StatusCode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Dns,
    Tcp,
    Tls,
    Http,
    Browser,
    Player,
    Network,
    Derived,
    Import,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricValueType {
    Integer,
    Number,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Aggregation {
    Mean,
    Sum,
    Min,
    Max,
    SuccessRatio,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SuccessWhen {
    pub operator: String,
    pub lower: f64,
    pub upper: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetricDefinition {
    pub metric_id: String,
    pub version: String,
    pub label: String,
    pub value_type: MetricValueType,
    pub unit: Unit,
    pub precision_digits: u8,
    pub nullable: bool,
    pub minimum: f64,
    pub maximum: Option<f64>,
    pub source_kind: SourceKind,
    pub aggregations: Vec<Aggregation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub success_when: Option<SuccessWhen>,
    pub modes: Vec<ModeKey>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowPolicy {
    pub start_event: String,
    pub stop_event: String,
    pub stop_delay_ms: Option<u64>,
    pub effective_play_ms: Option<u64>,
    pub max_wall_ms: Option<u64>,
    pub max_bytes: Option<u64>,
    pub max_samples: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModePolicy {
    pub mode: ModeKey,
    pub metric_ids: Vec<String>,
    pub deferred_metric_ids: Vec<String>,
    pub window: WindowPolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub catalog_version: String,
    pub modes: Vec<ModePolicy>,
    pub metrics: Vec<MetricDefinition>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub kind: SourceKind,
    pub name: String,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Window {
    pub started_at: String,
    pub ended_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasonCode {
    NotApplicable,
    ConnectReused,
    NoCandidates,
    NoPaint,
    NoObservation,
    BytesFromCache,
    BytesUnattributedMse,
    BytesUnattributedBlob,
    ResourceTimingUnavailable,
    WindowClosed,
    CanceledPartial,
    Canceled,
    CollectorNotScheduled,
    NotReached,
    NotExposed,
    CodecUnsupported,
    DrmProtected,
    Timeout,
    ProcessExit,
    ProtocolError,
    DecodeError,
    StorageError,
    EngineNotAvailable,
    NetworkFailure,
    PermissionDenied,
    AuthRequired,
    AntiBotBlocked,
    PolicyBlocked,
    AutoplayBlocked,
    RegionBlocked,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reason {
    pub code: ReasonCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SampleStatus {
    Observed,
    Nullable,
    NotCollected,
    Unsupported,
    CollectionFailed,
    Blocked,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    pub sample_id: String,
    pub metric_id: String,
    pub definition_version: String,
    pub status: SampleStatus,
    pub value: Option<f64>,
    pub unit: Unit,
    pub source: Source,
    pub precision_digits: u8,
    pub observed_window: Window,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Validity {
    Valid,
    Invalid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InvalidReason {
    DocumentHidden,
    PlaybackRateChanged,
    CanceledPartial,
    ProbeConflict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackState {
    Played,
    Failed,
    Blocked,
    NotStarted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartupEvidence {
    Rvfc,
    Loadeddata,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Playback {
    pub state: PlaybackState,
    pub play_success: bool,
    pub ended: bool,
    pub canceled: bool,
    pub startup_evidence: Option<StartupEvidence>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttemptError {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimelineEventKind {
    NavigateStart,
    PlayerReady,
    FirstFrame,
    BufferStart,
    BufferEnd,
    PlaybackEnd,
    AccessBlock,
    CollectTimeout,
    Canceled,
    DownloadStart,
    FirstByte,
    PingStart,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimelineEvent {
    pub at_ms: f64,
    pub kind: TimelineEventKind,
    pub source: Source,
    pub detail: Option<String>,
    pub metric_ids: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    Screenshot,
    Trace,
    Har,
    RequestSummary,
    Probe,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactVisibility {
    User,
    Restricted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestSummary {
    pub request_id: String,
    pub status: Option<u16>,
    pub bytes: Option<u64>,
    pub duration_ms: Option<f64>,
    pub resource_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub artifact_id: String,
    pub kind: ArtifactKind,
    pub created_at: String,
    pub captured_window: Window,
    pub visibility: ArtifactVisibility,
    pub media_type: Option<String>,
    pub storage_key: Option<String>,
    pub size_bytes: Option<u64>,
    pub sha256: Option<String>,
    pub requests: Option<Vec<RequestSummary>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attempt {
    pub attempt_id: String,
    pub sequence: u32,
    pub kind: String,
    pub retry_of_attempt_id: Option<String>,
    pub status: AttemptStatus,
    pub validity: Validity,
    pub invalid_reasons: Vec<InvalidReason>,
    pub playback: Option<Playback>,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub error: Option<AttemptError>,
    pub samples: Vec<Sample>,
    pub artifacts: Vec<Artifact>,
    pub events: Vec<TimelineEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub item_id: String,
    pub target: String,
    pub platform: Option<String>,
    pub repeat_index: u32,
    pub latest_attempt_id: Option<String>,
    pub attempts: Vec<Attempt>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionSummary {
    pub planned: u32,
    pub not_started: u32,
    pub running: u32,
    pub completed: u32,
    pub failed: u32,
    pub cancelled: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Coverage {
    pub numerator: u32,
    pub denominator: u32,
    pub rate: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackSummary {
    pub played: u32,
    pub failed: u32,
    pub blocked: u32,
    pub not_started: u32,
    pub denominator: u32,
    pub rate: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub task_id: String,
    pub task_type: TaskType,
    pub mode: Mode,
    pub target_count: u32,
    pub repeat_count: u32,
    pub max_attempts: u32,
    pub metric_ids: Vec<String>,
    pub status: TaskStatus,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub plan_id: Option<String>,
    pub plan_run_id: Option<String>,
    pub execution: ExecutionSummary,
    pub completeness: Coverage,
    pub playback: Option<PlaybackSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskResults {
    pub task: Task,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DefinitionRef {
    pub metric_id: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultSummary {
    pub execution: ExecutionSummary,
    pub completeness: Coverage,
    pub playback: Option<PlaybackSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultSet {
    pub scope: String,
    pub scope_id: String,
    pub generated_at: String,
    pub definitions: Vec<DefinitionRef>,
    pub summary: ResultSummary,
    pub tasks: Vec<TaskResults>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskItemState {
    pub item_id: String,
    pub target: String,
    pub platform: Option<String>,
    pub repeat_index: u32,
    pub latest_attempt_id: Option<String>,
    pub attempt_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskDetail {
    pub task: Task,
    pub metric_definitions: Vec<MetricDefinition>,
    pub items: Vec<TaskItemState>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskPage {
    pub items: Vec<Task>,
    pub page: u32,
    pub page_size: u32,
    pub total: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateTaskRequest {
    pub task_type: Option<TaskType>,
    pub mode: Option<Mode>,
    pub targets: Option<Vec<String>>,
    pub repeat_count: Option<u32>,
    pub max_attempts: Option<u32>,
    pub metric_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetryTaskRequest {
    pub item_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    pub cron: String,
    pub timezone: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub plan_id: String,
    pub name: String,
    pub enabled: bool,
    pub schedule: Option<Schedule>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanItem {
    pub plan_item_id: String,
    pub task_type: TaskType,
    pub mode: Mode,
    pub target: String,
    pub repeat_count: u32,
    pub max_attempts: u32,
    pub metric_ids: Vec<String>,
    pub order_index: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanDetail {
    pub plan: Plan,
    pub items: Vec<PlanItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanSnapshot {
    pub run_id: String,
    pub plan_id: String,
    pub trigger: String,
    pub status: TaskStatus,
    pub scheduled_at: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub created_at: String,
    pub task_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LegacyResult {
    pub kind: String,
    pub rows: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LegacyLog {
    pub level: String,
    pub message: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LegacySemantics {
    pub aggregation: String,
    pub repeat_count: Option<u32>,
    pub retry_visible: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LegacyTask {
    pub legacy_task_id: String,
    pub task_type: TaskType,
    pub status: String,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub config: serde_json::Value,
    pub result: Option<LegacyResult>,
    pub logs: Vec<LegacyLog>,
    pub read_only: bool,
    pub semantics: LegacySemantics,
}
