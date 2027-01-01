import type {
  Aggregate,
  Coverage,
  ExecutionSummary,
  Mode,
  Overview,
  OverviewQuery,
  PlaybackSummary,
  SampleStatus,
  Series,
  TaskType,
  Unit,
} from '@/types/contracts'
import { MODE_LABELS, TASK_TYPE_LABELS, TASK_TYPES, modeLabel } from './labels'
import { formatPercent } from './format'
import { generateTimeBuckets } from './timeBuckets'

export const OVERVIEW_METRICS: OverviewQuery['metrics'] = [
  { metric_id: 'website.response_status', aggregation: 'success_ratio' },
  { metric_id: 'website.fcp_ms', aggregation: 'mean' },
  { metric_id: 'video.http_status', aggregation: 'success_ratio' },
  { metric_id: 'video.startup_ms', aggregation: 'mean' },
  { metric_id: 'download.response_status', aggregation: 'success_ratio' },
  { metric_id: 'download.duration_ms', aggregation: 'mean' },
  { metric_id: 'ping.packet_loss_ratio', aggregation: 'mean' },
  { metric_id: 'ping.rtt_mean_ms', aggregation: 'mean' },
]

export interface OverviewOptions {
  from: string
  to: string
  timezone: string
  granularity: OverviewQuery['granularity']
  mode: Mode | 'all'
  platform: string
  taskType: TaskType | 'all'
  comparison: boolean
  anomalyMinimumDenominator: number
  anomalyRelativeThreshold: number
}

export function buildOverviewQuery(options: OverviewOptions): OverviewQuery {
  const filters: OverviewQuery['filters'] = {}
  if (options.mode !== 'all') filters.modes = [options.mode]
  if (options.platform) filters.platforms = [options.platform]
  if (options.taskType !== 'all') filters.task_types = [options.taskType]
  return {
    from: options.from,
    to: options.to,
    timezone: options.timezone,
    granularity: options.granularity,
    dimensions: ['task_type', 'mode', 'platform'],
    metrics: OVERVIEW_METRICS,
    filters,
    comparison: options.comparison ? 'previous_period' : 'none',
    anomaly_rule: {
      minimum_denominator: options.anomalyMinimumDenominator,
      relative_change_threshold: options.anomalyRelativeThreshold,
    },
  }
}

export const LANE_METRIC_CONFIG: Record<
  TaskType,
  {
    primaryLabel: string
    primaryMetricId: string | null
    primaryAggregation: Aggregate['aggregation'] | null
    secondaryLabel: string
    secondaryMetricId: string
    secondaryAggregation: Aggregate['aggregation']
  }
> = {
  website: {
    primaryLabel: '打开成功率',
    primaryMetricId: 'website.response_status',
    primaryAggregation: 'success_ratio',
    secondaryLabel: '首屏绘制耗时',
    secondaryMetricId: 'website.fcp_ms',
    secondaryAggregation: 'mean',
  },
  video: {
    primaryLabel: '起播成功率',
    primaryMetricId: null,
    primaryAggregation: null,
    secondaryLabel: '起播耗时',
    secondaryMetricId: 'video.startup_ms',
    secondaryAggregation: 'mean',
  },
  download: {
    primaryLabel: '下载成功率',
    primaryMetricId: 'download.response_status',
    primaryAggregation: 'success_ratio',
    secondaryLabel: '下载耗时',
    secondaryMetricId: 'download.duration_ms',
    secondaryAggregation: 'mean',
  },
  ping: {
    primaryLabel: '平均丢包率',
    primaryMetricId: 'ping.packet_loss_ratio',
    primaryAggregation: 'mean',
    secondaryLabel: '平均往返耗时',
    secondaryMetricId: 'ping.rtt_mean_ms',
    secondaryAggregation: 'mean',
  },
}

export const OVERVIEW_METRIC_INFO: Record<string, { label: string; unit: Unit }> = {
  'website.response_status': { label: '网页打开结果', unit: 'status_code' },
  'website.fcp_ms': { label: '首屏绘制耗时', unit: 'ms' },
  'video.http_status': { label: '视频内容请求结果', unit: 'status_code' },
  'video.startup_ms': { label: '起播耗时', unit: 'ms' },
  'download.response_status': { label: '下载结果', unit: 'status_code' },
  'download.duration_ms': { label: '下载耗时', unit: 'ms' },
  'ping.packet_loss_ratio': { label: '平均丢包率', unit: 'ratio' },
  'ping.rtt_mean_ms': { label: '平均往返耗时', unit: 'ms' },
}

const MODE_ORDER: Mode[] = ['quick', 'full']

const STATUS_ORDER: SampleStatus[] = [
  'observed',
  'nullable',
  'unsupported',
  'not_collected',
  'blocked',
  'collection_failed',
]

function emptyExecution(): ExecutionSummary {
  return { planned: 0, not_started: 0, running: 0, completed: 0, failed: 0, cancelled: 0 }
}

function emptyCounts(): Record<SampleStatus, number> {
  return {
    observed: 0,
    nullable: 0,
    not_collected: 0,
    unsupported: 0,
    collection_failed: 0,
    blocked: 0,
  }
}

function addCounts(target: Record<SampleStatus, number>, source: Partial<Record<SampleStatus, number>>): void {
  for (const status of STATUS_ORDER) target[status] += source[status] ?? 0
}

export function combineAggregates(aggregates: Aggregate[], metricId: string): Aggregate | null {
  const matches = aggregates.filter((aggregate) => aggregate.metric_id === metricId)
  if (matches.length === 0) return null
  const first = matches[0]
  const counts = emptyCounts()
  let numerator = 0
  let denominator = 0
  let minValue: number | null = null
  let maxValue: number | null = null
  for (const match of matches) {
    addCounts(counts, match.counts)
    numerator += match.numerator
    denominator += match.denominator
    if (match.value !== null) {
      minValue = minValue === null ? match.value : Math.min(minValue, match.value)
      maxValue = maxValue === null ? match.value : Math.max(maxValue, match.value)
    }
  }
  const status = combinedStatus(matches, denominator, counts)
  let value: number | null = null
  if (denominator > 0 || first.aggregation === 'sum') {
    switch (first.aggregation) {
      case 'sum':
        value = numerator
        break
      case 'min':
        value = minValue
        break
      case 'max':
        value = maxValue
        break
      case 'mean':
      case 'success_ratio':
      default:
        value = denominator > 0 ? numerator / denominator : null
        break
    }
  }
  return {
    metric_id: first.metric_id,
    definition_version: first.definition_version,
    unit: first.unit,
    aggregation: first.aggregation,
    value,
    numerator,
    denominator,
    status,
    counts,
  }
}

function combinedStatus(
  matches: Aggregate[],
  denominator: number,
  counts: Record<SampleStatus, number>,
): Aggregate['status'] {
  if (denominator > 0) return 'observed'
  const present = new Set(matches.map((match) => match.status))
  for (const status of ['collection_failed', 'blocked', 'not_collected', 'unsupported', 'nullable'] as const) {
    if (present.has(status)) return status
  }
  if (counts.collection_failed > 0) return 'collection_failed'
  if (counts.blocked > 0) return 'blocked'
  if (counts.not_collected > 0) return 'not_collected'
  if (counts.unsupported > 0) return 'unsupported'
  if (counts.nullable > 0) return 'nullable'
  return 'no_data'
}

export function summarizeSeries(series: Series[]): {
  execution: ExecutionSummary
  completeness: Coverage
  playback: PlaybackSummary | null
  aggregates: Aggregate[]
  flags: { failed: boolean; blocked: boolean; collectionFailed: boolean }
} {
  const execution = emptyExecution()
  let numerator = 0
  let denominator = 0
  let playback: PlaybackSummary | null = null
  const aggregateLists: Aggregate[][] = []
  let hasPlayback = false

  for (const item of series) {
    execution.planned += item.execution.planned
    execution.not_started += item.execution.not_started
    execution.running += item.execution.running
    execution.completed += item.execution.completed
    execution.failed += item.execution.failed
    execution.cancelled += item.execution.cancelled
    numerator += item.completeness.numerator
    denominator += item.completeness.denominator
    aggregateLists.push(item.aggregates)
    if (item.playback) {
      hasPlayback = true
      if (!playback) {
        playback = { played: 0, failed: 0, blocked: 0, not_started: 0, denominator: 0, rate: null }
      }
      playback.played += item.playback.played
      playback.failed += item.playback.failed
      playback.blocked += item.playback.blocked
      playback.not_started += item.playback.not_started
      playback.denominator += item.playback.denominator
    }
  }
  if (playback) {
    playback.rate = playback.denominator > 0 ? playback.played / playback.denominator : null
  } else if (!hasPlayback) {
    playback = null
  }

  const metricIds = new Set<string>()
  for (const list of aggregateLists) for (const aggregate of list) metricIds.add(aggregate.metric_id)
  const flat = aggregateLists.flat()
  const aggregates = [...metricIds].map((metricId) => combineAggregates(flat, metricId)).filter((value): value is Aggregate => value !== null)

  let blocked = (playback?.blocked ?? 0) > 0
  let collectionFailed = execution.failed > 0
  let failed = (playback?.failed ?? 0) > 0
  for (const aggregate of aggregates) {
    if (aggregate.counts.blocked > 0) blocked = true
    if (aggregate.counts.collection_failed > 0) collectionFailed = true
    if (aggregate.aggregation === 'success_ratio' && aggregate.value !== null && aggregate.value < 1) failed = true
  }

  return {
    execution,
    completeness: {
      numerator,
      denominator,
      rate: denominator > 0 ? numerator / denominator : null,
    },
    playback,
    aggregates,
    flags: { failed, blocked, collectionFailed },
  }
}

export type CellState = 'normal' | 'failed' | 'inconclusive' | 'blocked' | 'collection_failed' | 'untested'

export interface TimelineCell {
  bucketStart: string | null
  series: Series[]
  execution: ExecutionSummary
  completeness: Coverage
  playback: PlaybackSummary | null
  aggregates: Aggregate[]
  flags: { failed: boolean; blocked: boolean; collectionFailed: boolean }
  state: CellState
}

export interface TimelineLane {
  taskType: TaskType
  cells: TimelineCell[]
  summary: ReturnType<typeof summarizeSeries>
  modeSummaries: Array<{ mode: Mode; summary: ReturnType<typeof summarizeSeries> }>
}

export interface TimelineModel {
  buckets: Array<string | null>
  lanes: TimelineLane[]
  granularity: string
  timezone: string
}

function deriveState(cell: Omit<TimelineCell, 'state'>): CellState {
  if (cell.series.length === 0) return 'untested'
  if (cell.flags.failed) return 'failed'
  if (cell.flags.collectionFailed) return 'collection_failed'
  if (cell.flags.blocked) return 'blocked'
  if (cell.completeness.rate === 1) return 'normal'
  return 'inconclusive'
}

function sortBuckets(buckets: Array<string | null>): Array<string | null> {
  return [...buckets].sort((left, right) => {
    if (left === null && right === null) return 0
    if (left === null) return 1
    if (right === null) return -1
    return new Date(left).getTime() - new Date(right).getTime()
  })
}

function normalizeBucket(value: string | null): string | null {
  if (value === null) return null
  const date = new Date(value)
  return Number.isNaN(date.getTime()) ? value : date.toISOString()
}

export function buildTimeline(overview: Overview): TimelineModel {
  const bucketSet = new Set<string | null>()
  for (const series of overview.series) bucketSet.add(normalizeBucket(series.bucket_start))
  const generated = generateTimeBuckets(
    overview.query.from,
    overview.query.to,
    overview.query.timezone,
    overview.query.granularity,
  )
  if (generated.length > 0) {
    for (const bucket of generated) bucketSet.add(bucket)
  }
  const buckets = sortBuckets([...bucketSet])

  const lanes: TimelineLane[] = TASK_TYPES.map((taskType) => {
    const typeSeries = overview.series.filter((series) => series.dimensions.task_type === taskType)
    const modeSummaries = MODE_ORDER
      .map((mode) => {
        const modeSeries = typeSeries.filter((series) => series.dimensions.mode === mode)
        return modeSeries.length > 0 ? { mode, summary: summarizeSeries(modeSeries) } : null
      })
      .filter((value): value is { mode: Mode; summary: ReturnType<typeof summarizeSeries> } => value !== null)
    const cells: TimelineCell[] = buckets.map((bucketStart) => {
      const cellSeries = typeSeries.filter((series) => normalizeBucket(series.bucket_start) === bucketStart)
      const summary = summarizeSeries(cellSeries)
      const base = {
        bucketStart,
        series: cellSeries,
        execution: summary.execution,
        completeness: summary.completeness,
        playback: summary.playback,
        aggregates: summary.aggregates,
        flags: summary.flags,
      }
      return { ...base, state: deriveState(base) }
    })
    return {
      taskType,
      cells,
      summary: summarizeSeries(typeSeries),
      modeSummaries,
    }
  })

  return {
    buckets,
    lanes,
    granularity: overview.query.granularity,
    timezone: overview.query.timezone,
  }
}

export function summarizeOverview(overview: Overview): ReturnType<typeof summarizeSeries> & {
  hasData: boolean
  nonObserved: { blocked: number; collectionFailed: number; notCollected: number; nullable: number; unsupported: number }
} {
  const summary = summarizeSeries(overview.series)
  const nonObserved = { blocked: 0, collectionFailed: 0, notCollected: 0, nullable: 0, unsupported: 0 }
  for (const aggregate of summary.aggregates) {
    nonObserved.blocked += aggregate.counts.blocked
    nonObserved.collectionFailed += aggregate.counts.collection_failed
    nonObserved.notCollected += aggregate.counts.not_collected
    nonObserved.nullable += aggregate.counts.nullable
    nonObserved.unsupported += aggregate.counts.unsupported
  }
  return { ...summary, hasData: overview.series.length > 0, nonObserved }
}

export interface ModeBusinessSummary {
  mode: Mode
  planned: number
  judged: number
  successes: number
  failures: number | null
  rate: number | null
  lossRate: number | null
  blocked: number
  collectionFailed: number
  noData: number
  hasFailure: boolean
}

export interface TaskBusinessSummary {
  taskType: TaskType
  modes: ModeBusinessSummary[]
  planned: number
  judged: number
  successes: number
  failures: number
  blocked: number
  collectionFailed: number
  noData: number
  hasFailure: boolean
  hasData: boolean
}

export interface BusinessSummary {
  tasks: TaskBusinessSummary[]
  planned: number
  judged: number
  failures: number
  blocked: number
  collectionFailed: number
  noData: number
  hasFailure: boolean
  hasData: boolean
}

function emptyModeBusiness(mode: Mode): ModeBusinessSummary {
  return {
    mode,
    planned: 0,
    judged: 0,
    successes: 0,
    failures: null,
    rate: null,
    lossRate: null,
    blocked: 0,
    collectionFailed: 0,
    noData: 0,
    hasFailure: false,
  }
}

function statusCounts(aggregate: Aggregate | null | undefined, planned: number): {
  observed: number
  successes: number
  blocked: number
  collectionFailed: number
  noData: number
} {
  if (!aggregate) {
    return { observed: 0, successes: 0, blocked: 0, collectionFailed: 0, noData: planned }
  }
  const counts = aggregate.counts
  const accounted = STATUS_ORDER.reduce((total, status) => total + counts[status], 0)
  const missing = Math.max(0, planned - accounted)
  return {
    observed: counts.observed,
    successes:
      aggregate.aggregation === 'success_ratio'
        ? Math.min(Math.max(0, aggregate.numerator), counts.observed)
        : 0,
    blocked: counts.blocked,
    collectionFailed: counts.collection_failed,
    noData: counts.not_collected + counts.unsupported + counts.nullable + missing,
  }
}

function summarizeModeBusiness(taskType: TaskType, mode: Mode, series: Series[]): ModeBusinessSummary {
  const base = emptyModeBusiness(mode)
  if (series.length === 0) return base
  const summary = summarizeSeries(series)
  base.planned = summary.execution.planned
  if (taskType === 'video') {
    const playback = summary.playback
    const played = playback?.played ?? 0
    const failed = playback?.failed ?? 0
    const blocked = playback?.blocked ?? 0
    const notStarted = playback?.not_started ?? 0
    const states = played + failed + blocked + notStarted
    const missing = Math.max(0, summary.execution.planned - states)
    const collectionFailed = summary.aggregates.reduce(
      (max, aggregate) => Math.max(max, aggregate.counts.collection_failed),
      0,
    )
    const resultPool = missing + notStarted
    base.judged = played + failed
    base.successes = played
    base.failures = failed
    base.rate = playback?.rate ?? null
    base.blocked = blocked
    base.collectionFailed = collectionFailed
    base.noData = Math.max(0, resultPool - collectionFailed)
    base.hasFailure = failed > 0
    return base
  }
  const config = LANE_METRIC_CONFIG[taskType]
  const primary = summary.aggregates.find((aggregate) => aggregate.metric_id === config.primaryMetricId) ?? null
  const counts = statusCounts(primary, summary.execution.planned)
  base.judged = counts.observed
  base.successes = counts.successes
  base.blocked = counts.blocked
  base.collectionFailed = counts.collectionFailed
  base.noData = counts.noData
  if (taskType === 'ping') {
    base.lossRate = primary?.status === 'observed' && primary.value !== null ? primary.value : null
    base.failures = null
    base.hasFailure = false
  } else {
    base.failures = Math.max(0, counts.observed - counts.successes)
    base.rate = primary?.status === 'observed' ? primary.value : null
    base.hasFailure = (base.failures ?? 0) > 0
  }
  return base
}

export function summarizeBusinessSeries(series: Series[]): BusinessSummary {
  const tasks: TaskBusinessSummary[] = TASK_TYPES.map((taskType) => {
    const typeSeries = series.filter((item) => item.dimensions.task_type === taskType)
    const modes = MODE_ORDER.map((mode) =>
      summarizeModeBusiness(
        taskType,
        mode,
        typeSeries.filter((item) => item.dimensions.mode === mode),
      ),
    ).filter((item) => item.planned > 0 || item.judged > 0 || item.blocked > 0 || item.collectionFailed > 0 || item.noData > 0)
    const totals = modes.reduce(
      (accumulator, item) => {
        accumulator.planned += item.planned
        accumulator.judged += item.judged
        accumulator.successes += item.successes
        accumulator.failures += item.failures ?? 0
        accumulator.blocked += item.blocked
        accumulator.collectionFailed += item.collectionFailed
        accumulator.noData += item.noData
        accumulator.hasFailure = accumulator.hasFailure || item.hasFailure
        return accumulator
      },
      {
        planned: 0,
        judged: 0,
        successes: 0,
        failures: 0,
        blocked: 0,
        collectionFailed: 0,
        noData: 0,
        hasFailure: false,
      },
    )
    return {
      taskType,
      modes,
      ...totals,
      hasData: modes.length > 0,
    }
  })
  const totals = tasks.reduce(
    (accumulator, task) => {
      accumulator.planned += task.planned
      accumulator.judged += task.judged
      accumulator.failures += task.failures
      accumulator.blocked += task.blocked
      accumulator.collectionFailed += task.collectionFailed
      accumulator.noData += task.noData
      accumulator.hasFailure = accumulator.hasFailure || task.hasFailure
      return accumulator
    },
    { planned: 0, judged: 0, failures: 0, blocked: 0, collectionFailed: 0, noData: 0, hasFailure: false },
  )
  return { tasks, ...totals, hasData: tasks.some((task) => task.hasData) }
}

export function summarizeBusiness(overview: Overview): BusinessSummary {
  return summarizeBusinessSeries(overview.series)
}

function modeOutcome(taskType: TaskType, item: ModeBusinessSummary): string {
  const prefix = `${modeLabel(item.mode)}模式`
  if (taskType === 'ping') {
    if (item.judged === 0 || item.lossRate === null) return `${prefix} 暂无丢包样本`
    return `${prefix} 平均丢包率 ${formatPercent(item.lossRate, 1)}（${item.judged} 个样本）`
  }
  if (item.judged === 0) {
    return taskType === 'video' ? `${prefix} 暂无可判断播放` : `${prefix} 暂无可判断样本`
  }
  const failure = item.failures ?? 0
  const subject = taskType === 'video' ? '次起播成功' : taskType === 'website' ? '次打开成功' : '次下载成功'
  const base = `${prefix} ${item.successes}/${item.judged} ${subject}`
  return failure > 0 ? `${base}（失败 ${failure}）` : base
}

function restrictedLabel(taskType: TaskType): string {
  return taskType === 'video' ? '播放受限' : '访问受限'
}

export function businessTaskDetail(task: TaskBusinessSummary): string {
  if (!task.hasData) return '所选时段没有测试记录'
  const parts = task.modes.map((item) => modeOutcome(task.taskType, item))
  parts.push(`${restrictedLabel(task.taskType)} ${task.blocked}`)
  parts.push(`采集失败 ${task.collectionFailed}`)
  parts.push(`无数据 ${task.noData}`)
  return parts.join(' · ')
}

export function businessHeadline(business: BusinessSummary): string {
  if (!business.hasData) return '所选时段内没有测试记录。'
  const failureGroups: string[] = []
  const lossParts: string[] = []
  let totalFailures = 0
  for (const task of business.tasks) {
    if (task.taskType === 'ping') {
      for (const item of task.modes) {
        if (item.judged > 0 && item.lossRate !== null && item.lossRate > 0) {
          lossParts.push(
            `${MODE_LABELS[item.mode]}模式平均丢包率 ${formatPercent(item.lossRate, 1)}（${item.judged} 个样本）`,
          )
        }
      }
      continue
    }
    const failedModes = task.modes.filter((item) => item.hasFailure && item.failures !== null)
    if (failedModes.length === 0) continue
    const taskFailures = failedModes.reduce((total, item) => total + (item.failures ?? 0), 0)
    totalFailures += taskFailures
    const modes = failedModes.map((item) => `${MODE_LABELS[item.mode]} ${item.failures}`).join('、')
    failureGroups.push(`${TASK_TYPE_LABELS[task.taskType]} ${taskFailures} 次（${modes}）`)
  }
  const untested = business.tasks.filter((task) => !task.hasData).map((task) => TASK_TYPE_LABELS[task.taskType])
  const sentences: string[] = []
  if (failureGroups.length > 0) {
    sentences.push(`所选时段内 ${totalFailures} 次业务失败：${failureGroups.join('，')}`)
  } else if (business.judged > 0) {
    sentences.push(
      `所选时段内未发现打开、起播或下载失败（共 ${business.planned} 个测试项、${business.judged} 个可判断样本）`,
    )
  } else {
    sentences.push(`所选时段内没有取得可判断的业务结果（共 ${business.planned} 个测试项）`)
  }
  if (lossParts.length > 0) sentences.push(`网络连通${lossParts.join('、')}`)
  if (untested.length > 0) sentences.push(`${untested.join('、')}未测试`)
  return `${sentences.join('；')}。`
}

export function businessIssueLine(business: BusinessSummary): string {
  const playBlocked = business.tasks.find((task) => task.taskType === 'video')?.blocked ?? 0
  const accessBlocked = Math.max(0, business.blocked - playBlocked)
  return [
    `访问受限 ${accessBlocked} 次`,
    `播放受限 ${playBlocked} 次`,
    `采集失败 ${business.collectionFailed} 次`,
    `无数据 ${business.noData} 次`,
  ].join('，') + '。'
}

export function buildComparisonText(overview: Overview): string {
  if (!overview.comparison) return '本次查询未启用前一个等长时段对比。'
  if (overview.comparison.series.length === 0) return '前一个等长时段没有测试记录，无法比较。'
  const current = summarizeBusinessSeries(overview.series)
  const previous = summarizeBusinessSeries(overview.comparison.series)
  const parts: string[] = []
  for (const task of current.tasks) {
    for (const item of task.modes) {
      const previousTask = previous.tasks.find((candidate) => candidate.taskType === task.taskType)
      const previousItem = previousTask?.modes.find((candidate) => candidate.mode === item.mode)
      if (!previousItem || item.judged === 0 || previousItem.judged === 0) continue
      const label = `${TASK_TYPE_LABELS[task.taskType]}${MODE_LABELS[item.mode]}模式`
      if (task.taskType === 'ping') {
        if (item.lossRate === null || previousItem.lossRate === null) continue
        const delta = (item.lossRate - previousItem.lossRate) * 100
        if (Math.abs(delta) < 0.05) continue
        const sign = delta >= 0 ? '+' : ''
        parts.push(
          `${label}平均丢包率 ${formatPercent(previousItem.lossRate, 1)} → ${formatPercent(item.lossRate, 1)}（${sign}${delta.toFixed(1)} 个百分点）`,
        )
        continue
      }
      if (item.rate === null || previousItem.rate === null) continue
      const delta = (item.rate - previousItem.rate) * 100
      if (Math.abs(delta) < 0.05) continue
      const sign = delta >= 0 ? '+' : ''
      const verb = task.taskType === 'video' ? '起播成功率' : task.taskType === 'website' ? '打开成功率' : '下载成功率'
      parts.push(
        `${label}${verb} ${formatPercent(previousItem.rate, 1)} → ${formatPercent(item.rate, 1)}（${sign}${delta.toFixed(1)} 个百分点）`,
      )
    }
  }
  if (parts.length === 0) return '与前一等长时段相比，各模式成功率、丢包率与失败次数保持一致。'
  return `与前一等长时段相比：${parts.join('；')}。`
}
