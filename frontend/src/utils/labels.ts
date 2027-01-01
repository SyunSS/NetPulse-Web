import type {
  Aggregation,
  AttemptStatus,
  InvalidReason,
  PlaybackState,
  ReasonCode,
  SampleStatus,
  SourceKind,
  TaskStatus,
  TaskType,
  TimelineEvent,
  Validity,
} from '@/types/contracts'

export const TASK_TYPES: TaskType[] = ['website', 'video', 'download', 'ping']

export const TASK_TYPE_LABELS: Record<TaskType, string> = {
  website: '网页打开',
  video: '视频播放',
  download: '文件下载',
  ping: '网络连通',
}

export const MODE_LABELS = { quick: '快速', full: '完整' } as const

export const TASK_STATUS_LABELS: Record<TaskStatus, string> = {
  queued: '排队中',
  running: '执行中',
  completed: '已结束',
  failed: '执行失败',
  cancelled: '已取消',
}

export const LEGACY_STATUS_LABELS: Record<string, string> = {
  pending: '排队中',
  running: '执行中',
  completed: '已完成',
  failed: '失败',
  cancelled: '已取消',
}

export const ATTEMPT_STATUS_LABELS: Record<AttemptStatus, string> = {
  running: '执行中',
  completed: '已结束',
  failed: '执行失败',
  cancelled: '已取消',
}

export const SAMPLE_STATUS_LABELS: Record<SampleStatus, string> = {
  observed: '已测得',
  nullable: '可空',
  not_collected: '未采集',
  unsupported: '不支持',
  collection_failed: '采集失败',
  blocked: '访问受限',
}

export const PLAYBACK_STATE_LABELS: Record<PlaybackState, string> = {
  played: '已播放',
  failed: '播放失败',
  blocked: '播放受限',
  not_started: '未开始',
}

export const VALIDITY_LABELS: Record<Validity, string> = {
  valid: '有效',
  invalid: '无效',
}

export const INVALID_REASON_LABELS: Record<InvalidReason, string> = {
  document_hidden: '页面隐藏',
  playback_rate_changed: '播放速率改变',
  canceled_partial: '取消时已产生部分观测',
  probe_conflict: '采集冲突',
}

export const REASON_LABELS: Record<ReasonCode, string> = {
  not_applicable: '不适用',
  connect_reused: '连接复用',
  no_candidates: '无候选',
  no_paint: '无绘制',
  no_observation: '无数据',
  bytes_from_cache: '来自缓存',
  bytes_unattributed_mse: 'MSE 无法归因',
  bytes_unattributed_blob: 'Blob 无法归因',
  resource_timing_unavailable: '资源计时不可用',
  window_closed: '采集窗口结束',
  canceled_partial: '部分取消',
  canceled: '已取消',
  collector_not_scheduled: '未安排采集',
  not_reached: '未到达',
  not_exposed: '接口未暴露',
  codec_unsupported: '编码不支持',
  drm_protected: 'DRM 保护',
  timeout: '超时',
  process_exit: '进程退出',
  protocol_error: '协议错误',
  decode_error: '解码错误',
  storage_error: '存储错误',
  engine_not_available: '引擎不可用',
  network_failure: '网络故障',
  permission_denied: '权限不足',
  auth_required: '需要认证',
  anti_bot_blocked: '反爬拦截',
  policy_blocked: '策略限制',
  autoplay_blocked: '自动播放受限',
  region_blocked: '区域限制',
}

export const AGGREGATION_LABELS: Record<Aggregation, string> = {
  mean: '均值',
  sum: '求和',
  min: '最小',
  max: '最大',
  success_ratio: '成功率',
}

export const SOURCE_KIND_LABELS: Record<SourceKind, string> = {
  dns: 'DNS',
  tcp: 'TCP',
  tls: 'TLS',
  http: 'HTTP',
  browser: '浏览器',
  player: '播放器',
  network: '网络',
  derived: '推导',
  import: '导入',
}

export const ANOMALY_KIND_LABELS: Record<string, string> = {
  collection_failed: '采集失败',
  blocked: '访问受限',
  not_collected: '未采集',
  no_data: '无数据',
  value_shift: '指标变化',
}

export const EVENT_TYPE_LABELS: Record<string, string> = {
  'task.created': '任务创建',
  'task.started': '任务开始',
  'task.finished': '任务结束',
  'attempt.started': '执行开始',
  'attempt.finished': '执行结束',
  'sample.recorded': '样本记录',
  'artifact.recorded': '产物记录',
  'plan.run.started': '计划运行开始',
  'plan.run.finished': '计划运行结束',
}

export const TIMELINE_EVENT_LABELS: Record<TimelineEvent['kind'], string> = {
  navigate_start: '开始导航',
  player_ready: '播放器就绪',
  first_frame: '首帧',
  buffer_start: '开始缓冲',
  buffer_end: '缓冲结束',
  playback_end: '播放结束',
  access_block: '访问受限',
  collect_timeout: '采集超时',
  canceled: '已取消',
  download_start: '开始下载',
  first_byte: '首个字节',
  ping_start: '开始 Ping',
}

export const ARTIFACT_KIND_LABELS: Record<string, string> = {
  screenshot: '截图',
  trace: '跟踪记录',
  har: 'HAR 记录',
  request_summary: '请求摘要',
  probe: '探测记录',
}

export const ARTIFACT_VISIBILITY_LABELS: Record<string, string> = {
  user: '用户可见',
  restricted: '受限',
}

export const ATTEMPT_KIND_LABELS: Record<string, string> = {
  initial: '首次执行',
  retry: '重试',
}

export function reasonLabel(code: string | null | undefined): string {
  if (!code) return '—'
  return (REASON_LABELS as Record<string, string>)[code] ?? code
}

export function modeLabel(mode: string): string {
  return (MODE_LABELS as Record<string, string>)[mode] ?? mode
}

export function taskTypeLabel(taskType: string): string {
  return (TASK_TYPE_LABELS as Record<string, string>)[taskType] ?? taskType
}

export function taskStatusTone(status: string): 'neutral' | 'accent' | 'ok' | 'warn' | 'fail' | 'blocked' | 'collect' {
  switch (status) {
    case 'running':
      return 'accent'
    case 'failed':
      return 'fail'
    case 'cancelled':
      return 'warn'
    case 'completed':
    case 'queued':
    default:
      return 'neutral'
  }
}

export function attemptStatusTone(status: string): 'neutral' | 'accent' | 'ok' | 'warn' | 'fail' | 'blocked' | 'collect' {
  switch (status) {
    case 'running':
      return 'accent'
    case 'failed':
      return 'fail'
    case 'cancelled':
      return 'warn'
    default:
      return 'neutral'
  }
}

export function sampleStatusTone(status: string): 'neutral' | 'accent' | 'ok' | 'warn' | 'fail' | 'blocked' | 'collect' {
  switch (status) {
    case 'observed':
      return 'accent'
    case 'nullable':
      return 'neutral'
    case 'not_collected':
      return 'warn'
    case 'unsupported':
      return 'neutral'
    case 'collection_failed':
      return 'collect'
    case 'blocked':
      return 'blocked'
    default:
      return 'neutral'
  }
}

export function playbackTone(state: string | null | undefined): 'ok' | 'warn' | 'fail' | 'blocked' | 'neutral' {
  switch (state) {
    case 'played':
      return 'ok'
    case 'failed':
      return 'fail'
    case 'blocked':
      return 'blocked'
    case 'not_started':
      return 'warn'
    default:
      return 'neutral'
  }
}
