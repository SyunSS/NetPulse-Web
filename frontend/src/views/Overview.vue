<script setup lang="ts">
import { computed, onBeforeUnmount, reactive, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { v2Api } from '@/api/v2'
import { apiErrorDetail, apiErrorMessage } from '@/api/http'
import DrilldownDrawer from '@/components/DrilldownDrawer.vue'
import QualityBoard from '@/components/QualityBoard.vue'
import QualityTimeline from '@/components/QualityTimeline.vue'
import StateNotice from '@/components/StateNotice.vue'
import StatusPill from '@/components/StatusPill.vue'
import { useOverviewStore } from '@/stores/overview'
import { usePrefsStore } from '@/stores/prefs'
import { openGuide } from '@/utils/guide'
import type { Aggregate, Anomaly, Mode, Overview, TaskType } from '@/types/contracts'
import {
  LANE_METRIC_CONFIG,
  OVERVIEW_METRIC_INFO,
  buildTimeline,
  buildComparisonText,
  buildOverviewQuery,
  summarizeOverview,
  summarizeBusiness,
  type OverviewOptions,
  type TimelineCell,
  type TimelineLane,
} from '@/utils/overview'
import {
  AGGREGATION_LABELS,
  ANOMALY_KIND_LABELS,
  SAMPLE_STATUS_LABELS,
  TASK_TYPE_LABELS,
  modeLabel,
  taskTypeLabel,
} from '@/utils/labels'
import {
  defaultPrecisionForUnit,
  formatBucketLabel,
  formatCoverage,
  formatDateTime,
  formatInteger,
  formatPercent,
  formatRange,
  formatTimestampInput,
  formatUnitValue,
  isoFromLocalInput,
} from '@/utils/format'

const route = useRoute()
const router = useRouter()
const prefs = usePrefsStore()
const overviewStore = useOverviewStore()

const RANGE_PRESETS = [
  { id: '24h', label: '过去 24 小时', hours: 24 },
  { id: '7d', label: '过去 7 天', hours: 24 * 7 },
  { id: '30d', label: '过去 30 天', hours: 24 * 30 },
  { id: 'custom', label: '自定义时段', hours: 0 },
] as const

const TIMEZONE_OPTIONS = [
  'UTC',
  'Asia/Shanghai',
  'Asia/Tokyo',
  'Asia/Singapore',
  'Asia/Kolkata',
  'Europe/London',
  'Europe/Berlin',
  'America/New_York',
  'America/Los_Angeles',
  'Australia/Sydney',
]

const CUSTOM_TASK_TYPES: Array<{ value: TaskType | 'all'; label: string }> = [
  { value: 'all', label: '全部类型' },
  { value: 'website', label: '网页打开' },
  { value: 'video', label: '视频播放' },
  { value: 'download', label: '文件下载' },
  { value: 'ping', label: '网络连通' },
]

interface Filters {
  range: string
  timezone: string
  granularity: 'auto' | OverviewOptions['granularity']
  mode: Mode | 'all'
  platform: string
  taskType: TaskType | 'all'
  compare: boolean
}

interface InitialState {
  filters: Filters
  options: OverviewOptions
  customStart: string
  customEnd: string
  query: Record<string, string>
}

const ANOMALY_MIN_DENOMINATOR = 3
const ANOMALY_RELATIVE_THRESHOLD = 0.2

function resolvePreset(preset: string, now: number): { from: string; to: string } {
  const definition = RANGE_PRESETS.find((item) => item.id === preset)
  const hours = definition && definition.hours > 0 ? definition.hours : 24
  return { from: new Date(now - hours * 3600 * 1000).toISOString(), to: new Date(now).toISOString() }
}

function autoGranularity(from: string, to: string): OverviewOptions['granularity'] {
  const span = new Date(to).getTime() - new Date(from).getTime()
  if (span <= 48 * 3600 * 1000) return 'hour'
  if (span <= 45 * 24 * 3600 * 1000) return 'day'
  if (span <= 365 * 24 * 3600 * 1000) return 'week'
  return 'month'
}

function toQueryRecord(options: OverviewOptions, filters: Filters): Record<string, string> {
  return {
    range: filters.range,
    from: options.from,
    to: options.to,
    tz: options.timezone,
    granularity: filters.granularity,
    mode: filters.mode,
    platform: filters.platform,
    type: filters.taskType,
    compare: options.comparison ? '1' : '0',
  }
}

function textParam(value: unknown, fallback: string): string {
  return typeof value === 'string' && value.length > 0 ? value : fallback
}

function readInitial(): InitialState {
  const q = route.query
  const timezone = textParam(q.tz, prefs.timezone)
  const range = textParam(q.range, '24h')
  const fromParam = typeof q.from === 'string' ? q.from : ''
  const toParam = typeof q.to === 'string' ? q.to : ''
  const validFrom = fromParam && !Number.isNaN(new Date(fromParam).getTime())
  const validTo = toParam && !Number.isNaN(new Date(toParam).getTime())
  const preset = RANGE_PRESETS.some((item) => item.id === range) ? range : '24h'
  const fallback = resolvePreset(preset, Date.now())
  const from = validFrom ? fromParam : fallback.from
  const to = validTo ? toParam : fallback.to
  const granularityParam = textParam(q.granularity, 'auto')
  const granularity = (['auto', 'total', 'hour', 'day', 'week', 'month'] as const).includes(
    granularityParam as Filters['granularity'],
  )
    ? (granularityParam as Filters['granularity'])
    : 'auto'
  const modeParam = textParam(q.mode, 'all')
  const mode: Mode | 'all' = modeParam === 'quick' || modeParam === 'full' ? modeParam : 'all'
  const typeParam = textParam(q.type, 'all')
  const taskType: TaskType | 'all' = ['website', 'video', 'download', 'ping'].includes(typeParam)
    ? (typeParam as TaskType)
    : 'all'
  const filters: Filters = {
    range: preset,
    timezone,
    granularity,
    mode,
    platform: textParam(q.platform, ''),
    taskType,
    compare: q.compare !== '0',
  }
  const resolvedGranularity = filters.granularity === 'auto' ? autoGranularity(from, to) : filters.granularity
  const options: OverviewOptions = {
    from,
    to,
    timezone,
    granularity: resolvedGranularity,
    mode: filters.mode,
    platform: filters.platform,
    taskType: filters.taskType,
    comparison: filters.compare,
    anomalyMinimumDenominator: ANOMALY_MIN_DENOMINATOR,
    anomalyRelativeThreshold: ANOMALY_RELATIVE_THRESHOLD,
  }
  return {
    filters,
    options,
    customStart: formatTimestampInput(from),
    customEnd: formatTimestampInput(to),
    query: toQueryRecord(options, filters),
  }
}

const initial = readInitial()
const filters = reactive<Filters>({ ...initial.filters })

function secondaryCountFor(state: Filters): number {
  let count = 0
  if (state.timezone !== prefs.timezone) count += 1
  if (state.granularity !== 'auto') count += 1
  if (state.platform.trim() !== '') count += 1
  if (!state.compare) count += 1
  return count
}

const showMore = ref(secondaryCountFor(filters) > 0)
const secondaryActiveCount = computed(() => secondaryCountFor(filters))
const customStart = ref(initial.customStart)
const customEnd = ref(initial.customEnd)
const applied = ref<OverviewOptions>(initial.options)
const appliedQuery = ref<Record<string, string>>(initial.query)
const overview = ref<Overview | null>(null)
const loading = ref(false)
const error = ref<unknown>(null)
const filterError = ref('')
const selected = ref<{ lane: TimelineLane; cell: TimelineCell } | null>(null)
let requestSeq = 0

const summary = computed(() => (overview.value ? summarizeOverview(overview.value) : null))
const timeline = computed(() => (overview.value ? buildTimeline(overview.value) : null))
const anomalies = computed(() => overview.value?.anomalies ?? [])
const business = computed(() => (overview.value ? summarizeBusiness(overview.value) : null))
const comparisonText = computed(() => (overview.value ? buildComparisonText(overview.value) : ''))
const showAllAnomalies = ref(false)
const visibleAnomalies = computed(() =>
  showAllAnomalies.value ? anomalies.value : anomalies.value.slice(0, 6),
)
const availablePlatforms = computed(() => {
  const values = new Set<string>()
  for (const series of overview.value?.series ?? []) {
    if (series.dimensions.platform) values.add(series.dimensions.platform)
  }
  return [...values].sort()
})
const timezoneOptions = computed(() => {
  const values = new Set(TIMEZONE_OPTIONS)
  values.add(prefs.timezone)
  values.add(filters.timezone)
  return [...values]
})
const selectedKey = computed(() =>
  selected.value ? `${selected.value.lane.taskType}:${selected.value.cell.bucketStart ?? 'total'}` : null,
)
const currentRangeLabel = computed(() => {
  const found = RANGE_PRESETS.find((item) => item.id === appliedQuery.value.range)
  return found ? found.label : '所选时段'
})

function formatAnomalyValue(metricId: string | null, value: number | null): string {
  if (value === null) return '—'
  if (!metricId) return formatInteger(value)
  const info = OVERVIEW_METRIC_INFO[metricId]
  const selection = buildOverviewQuery(applied.value).metrics.find((item) => item.metric_id === metricId)
  const aggregation = selection?.aggregation
  if (aggregation === 'success_ratio') return formatPercent(value)
  if (info) return formatUnitValue(value, info.unit, defaultPrecisionForUnit(info.unit))
  return formatInteger(value)
}

function anomalyTitle(anomaly: Anomaly): string {
  const kind = ANOMALY_KIND_LABELS[anomaly.kind] ?? anomaly.kind
  if (anomaly.kind === 'value_shift') {
    return `${metricLabel(anomaly.metric_id)}变化`
  }
  if (anomaly.metric_id === null) return `${kind}：任务完整率未达到 100%`
  return `${kind}：${metricLabel(anomaly.metric_id)}`
}

function metricLabel(metricId: string | null): string {
  if (metricId === null) return '任务完整率'
  return OVERVIEW_METRIC_INFO[metricId]?.label ?? metricId
}

function dimensionText(dimensions: Anomaly['dimensions'], includeTarget = false): string {
  const parts: string[] = []
  if (dimensions.task_type) parts.push(TASK_TYPE_LABELS[dimensions.task_type])
  if (dimensions.mode) parts.push(`${modeLabel(dimensions.mode)}模式`)
  if (dimensions.platform) parts.push(`平台 ${dimensions.platform}`)
  if (includeTarget && dimensions.target) parts.push(`目标 ${dimensions.target}`)
  if (dimensions.plan_id) parts.push(`计划 ${dimensions.plan_id}`)
  return parts.join(' · ') || '全部范围'
}

function anomalyDescription(anomaly: Anomaly): string {
  const bucket = formatBucketLabel(anomaly.bucket_start, applied.value.granularity, applied.value.timezone)
  const scope = dimensionText(anomaly.dimensions)
  const head = `${bucket} · ${scope}`
  if (anomaly.kind === 'value_shift') {
    return `${head}。对比值 ${formatAnomalyValue(anomaly.metric_id, anomaly.baseline)}，当前值 ${formatAnomalyValue(anomaly.metric_id, anomaly.current)}。`
  }
  if (anomaly.metric_id === null) {
    return `${head}。结果完整率未达到 100%，已保留对应记录的定位入口。`
  }
  return `${head}。该时段结果为${ANOMALY_KIND_LABELS[anomaly.kind] ?? anomaly.kind}。`
}

function anomalyBrief(anomaly: Anomaly): string {
  const bucket = formatBucketLabel(anomaly.bucket_start, applied.value.granularity, applied.value.timezone)
  if (anomaly.kind === 'value_shift') {
    return `${bucket} · ${metricLabel(anomaly.metric_id)} ${formatAnomalyValue(anomaly.metric_id, anomaly.baseline)} → ${formatAnomalyValue(anomaly.metric_id, anomaly.current)}`
  }
  if (anomaly.metric_id === null) return `${bucket} · 完整率未达 100%`
  return `${bucket} · ${dimensionText(anomaly.dimensions)}`
}

function evidenceRoute(evidence: Anomaly['evidence'][number]) {
  return {
    name: 'TaskDetail',
    params: { id: evidence.task_id },
    query: {
      item: evidence.item_id,
      attempt: evidence.attempt_id,
      ...(evidence.sample_id ? { sample: evidence.sample_id } : {}),
    },
  }
}

function validateDraft(): { options: OverviewOptions | null; error: string } {
  let from: string | null
  let to: string | null
  if (filters.range === 'custom') {
    from = isoFromLocalInput(customStart.value)
    to = isoFromLocalInput(customEnd.value)
    if (!from || !to) return { options: null, error: '请选择完整的开始时间与结束时间。' }
  } else {
    const now = Date.now()
    const range = resolvePreset(filters.range, now)
    from = range.from
    to = range.to
  }
  if (new Date(from).getTime() >= new Date(to).getTime()) {
    return { options: null, error: '结束时间必须晚于开始时间。' }
  }
  const granularity = filters.granularity === 'auto' ? autoGranularity(from, to) : filters.granularity
  return {
    options: {
      from,
      to,
      timezone: filters.timezone,
      granularity,
      mode: filters.mode,
      platform: filters.platform.trim(),
      taskType: filters.taskType,
      comparison: filters.compare,
      anomalyMinimumDenominator: ANOMALY_MIN_DENOMINATOR,
      anomalyRelativeThreshold: ANOMALY_RELATIVE_THRESHOLD,
    },
    error: '',
  }
}

async function load(options: OverviewOptions): Promise<void> {
  const seq = ++requestSeq
  loading.value = true
  error.value = null
  try {
    const data = await v2Api.overview(buildOverviewQuery(options))
    if (seq !== requestSeq) return
    overview.value = data
    applied.value = options
    overviewStore.save(options, data)
  } catch (cause) {
    if (seq !== requestSeq) return
    error.value = cause
  } finally {
    if (seq === requestSeq) loading.value = false
  }
}

function applyFilters(): void {
  const result = validateDraft()
  if (!result.options) {
    filterError.value = result.error
    return
  }
  filterError.value = ''
  selected.value = null
  showAllAnomalies.value = false
  appliedQuery.value = toQueryRecord(result.options, { ...filters })
  void router.replace({ query: appliedQuery.value })
  void load(result.options)
}

function onRangeChange(): void {
  if (filters.range === 'custom' && (!customStart.value || !customEnd.value)) {
    customStart.value = formatTimestampInput(applied.value.from)
    customEnd.value = formatTimestampInput(applied.value.to)
  }
}

function resetFilters(): void {
  filters.range = '24h'
  filters.timezone = prefs.timezone
  filters.granularity = 'auto'
  filters.mode = 'all'
  filters.platform = ''
  filters.taskType = 'all'
  filters.compare = true
  customStart.value = ''
  customEnd.value = ''
  filterError.value = ''
  showMore.value = false
  showAllAnomalies.value = false
  applyFilters()
}

function retry(): void {
  void load(applied.value)
}

function closeDrawer(): void {
  selected.value = null
}

function onSelect(payload: { lane: TimelineLane; cell: TimelineCell }): void {
  selected.value = payload
}

function statusLabelFor(state: string): string {
  switch (state) {
    case 'normal':
      return '正常'
    case 'failed':
      return '业务失败'
    case 'inconclusive':
      return '结果不完整'
    case 'blocked':
      return '访问受限'
    case 'collection_failed':
      return '采集失败'
    default:
      return '未测试'
  }
}

function statusToneFor(state: string): 'ok' | 'fail' | 'warn' | 'blocked' | 'collect' | 'neutral' {
  switch (state) {
    case 'normal':
      return 'ok'
    case 'failed':
      return 'fail'
    case 'inconclusive':
      return 'warn'
    case 'blocked':
      return 'blocked'
    case 'collection_failed':
      return 'collect'
    default:
      return 'neutral'
  }
}

function aggregateDisplay(aggregate: Aggregate): string {
  if (aggregate.status !== 'observed' || aggregate.value === null) {
    return aggregate.status === 'no_data' ? '无数据' : (SAMPLE_STATUS_LABELS[aggregate.status] ?? aggregate.status)
  }
  if (aggregate.aggregation === 'success_ratio' || aggregate.unit === 'ratio') {
    return formatPercent(aggregate.value, 1)
  }
  return formatUnitValue(aggregate.value, aggregate.unit, defaultPrecisionForUnit(aggregate.unit))
}

function aggregateCounts(aggregate: Aggregate): string {
  const entries: string[] = []
  for (const status of ['observed', 'nullable', 'not_collected', 'unsupported', 'collection_failed', 'blocked'] as const) {
    const count = aggregate.counts[status]
    if (count > 0) entries.push(`${SAMPLE_STATUS_LABELS[status]} ${count}`)
  }
  return entries.length > 0 ? entries.join(' · ') : '无样本'
}

function cellAnomalies(lane: TimelineLane, cell: TimelineCell): Anomaly[] {
  return anomalies.value.filter(
    (anomaly) =>
      (anomaly.bucket_start ?? null) === cell.bucketStart &&
      anomaly.dimensions.task_type === lane.taskType,
  )
}

function seriesPlaybackRate(series: TimelineCell['series'][number]): string {
  if (!series.playback) return '—'
  if (series.playback.denominator === 0) return '暂无可判断播放'
  return `${formatPercent(series.playback.rate)}（${series.playback.played}/${series.playback.denominator}）`
}

function seriesPrimary(series: TimelineCell['series'][number], lane: TimelineLane): string {
  if (lane.taskType === 'video') return seriesPlaybackRate(series)
  const config = LANE_METRIC_CONFIG[lane.taskType]
  const aggregate = series.aggregates.find((item) => item.metric_id === config.primaryMetricId)
  return aggregate ? aggregateDisplay(aggregate) : '无数据'
}

function drawerTitle(): string {
  if (!selected.value) return ''
  const bucket = formatBucketLabel(selected.value.cell.bucketStart, applied.value.granularity, applied.value.timezone)
  return `${TASK_TYPE_LABELS[selected.value.lane.taskType]}，${bucket}`
}

onBeforeUnmount(() => {
  requestSeq += 1
})

void load(initial.options)
</script>

<template>
  <header class="page-head overview-head">
    <div>
      <h1>质量概览</h1>
      <p class="page-subtitle">按测试类型看成功率、异常与时段变化。</p>
    </div>
    <div class="page-head-actions">
      <router-link class="btn btn--secondary" :to="{ name: 'Report', query: appliedQuery }">汇报视图</router-link>
      <router-link class="btn btn--primary" to="/tasks/new">新建任务</router-link>
    </div>
  </header>

  <section class="panel filters overview-filters" aria-label="筛选条件">
    <form @submit.prevent="applyFilters">
      <div class="quick-filter-grid">
        <label class="field" for="overview-range">
          <span class="field-label">时段</span>
          <span class="select-wrap">
            <select id="overview-range" v-model="filters.range" @change="onRangeChange">
              <option v-for="item in RANGE_PRESETS" :key="item.id" :value="item.id">{{ item.label }}</option>
            </select>
          </span>
        </label>
        <label class="field" for="overview-type">
          <span class="field-label">测试类型</span>
          <span class="select-wrap">
            <select id="overview-type" v-model="filters.taskType">
              <option v-for="item in CUSTOM_TASK_TYPES" :key="item.value" :value="item.value">{{ item.label }}</option>
            </select>
          </span>
        </label>
        <label class="field" for="overview-mode">
          <span class="field-label">测试模式</span>
          <span class="select-wrap">
            <select id="overview-mode" v-model="filters.mode">
              <option value="all">全部模式</option>
              <option value="quick">快速模式</option>
              <option value="full">完整模式</option>
            </select>
          </span>
        </label>
        <div class="quick-actions">
          <button class="btn btn--primary" type="submit" :disabled="loading">{{ loading ? '正在查询' : '应用筛选' }}</button>
          <button class="btn btn--secondary" type="button" :aria-expanded="showMore" aria-controls="overview-more-filters" @click="showMore = !showMore">更多筛选{{ secondaryActiveCount > 0 ? `（${secondaryActiveCount}）` : '' }}</button>
        </div>
      </div>

      <div v-if="filters.range === 'custom'" class="custom-range">
        <label class="field" for="overview-start">
          <span class="field-label">开始时间（浏览器本地时间）</span>
          <input id="overview-start" v-model="customStart" type="datetime-local" />
        </label>
        <label class="field" for="overview-end">
          <span class="field-label">结束时间（浏览器本地时间）</span>
          <input id="overview-end" v-model="customEnd" type="datetime-local" />
        </label>
      </div>

      <div v-show="showMore" id="overview-more-filters" class="more-filters" role="group" aria-label="更多筛选">
        <div class="more-filter-grid">
          <label class="field" for="overview-timezone">
            <span class="field-label">时区</span>
            <span class="select-wrap">
              <select id="overview-timezone" v-model="filters.timezone">
                <option v-for="zone in timezoneOptions" :key="zone" :value="zone">{{ zone }}</option>
              </select>
            </span>
          </label>
          <label class="field" for="overview-granularity">
            <span class="field-label">时间粒度</span>
            <span class="select-wrap">
              <select id="overview-granularity" v-model="filters.granularity">
                <option value="auto">自动</option>
                <option value="total">合计</option>
                <option value="hour">小时</option>
                <option value="day">天</option>
                <option value="week">周</option>
                <option value="month">月</option>
              </select>
            </span>
          </label>
          <label class="field" for="overview-platform">
            <span class="field-label">视频平台</span>
            <input id="overview-platform" v-model="filters.platform" type="text" list="overview-platform-list" placeholder="留空表示全部" />
            <datalist id="overview-platform-list">
              <option v-for="platform in availablePlatforms" :key="platform" :value="platform"></option>
            </datalist>
          </label>
          <div class="field">
            <span class="field-label">对比</span>
            <label class="field-check">
              <input v-model="filters.compare" type="checkbox" />
              <span>对比前一个等长时段</span>
            </label>
          </div>
        </div>
      </div>

      <p v-if="filterError" class="field-error" role="alert">{{ filterError }}</p>

      <div class="filter-meta">
        <span>当前查询：{{ currentRangeLabel }}，{{ formatRange(applied.from, applied.to, applied.timezone) }}（{{ applied.timezone }}）</span>
        <span>粒度：{{ applied.granularity === 'total' ? '合计' : applied.granularity === 'hour' ? '小时' : applied.granularity === 'day' ? '天' : applied.granularity === 'week' ? '周' : '月' }}</span>
        <span>对比：{{ applied.comparison ? '前一个等长时段' : '关闭' }}</span>
        <span v-if="applied.platform">平台：{{ applied.platform }}</span>
        <span v-if="loading && overview" class="muted" role="status">正在刷新概览数据</span>
        <button class="btn btn--quiet btn--sm" type="button" @click="resetFilters">清除筛选</button>
      </div>
    </form>
  </section>

  <StateNotice v-if="error && !overview" kind="error" title="概览查询失败" :message="apiErrorMessage(error, '无法读取概览数据')" :detail="apiErrorDetail(error)">
    <button class="btn btn--primary btn--sm" type="button" @click="retry">重试</button>
  </StateNotice>

  <StateNotice v-else-if="loading && !overview" kind="loading" title="正在读取概览数据" />

  <template v-else-if="overview && summary">
    <StateNotice v-if="error" kind="error" title="刷新失败，当前显示上一次成功结果" :message="apiErrorMessage(error)" :detail="apiErrorDetail(error)" compact>
      <button class="btn btn--secondary btn--sm" type="button" @click="retry">重试</button>
    </StateNotice>

    <section v-if="!summary.hasData" class="panel empty-state" style="margin-top:20px">
      <span class="tag tag--neutral"><span class="tag-mark" aria-hidden="true"></span>暂无记录</span>
      <h2>所选时段还没有测试记录</h2>
      <p>先发起一次测试，或扩大时段、清除筛选后再看。</p>
      <div class="empty-actions">
        <router-link class="btn btn--primary" to="/tasks/new">新建第一个测试</router-link>
        <button class="btn btn--secondary" type="button" @click="openGuide('start')">查看使用说明</button>
        <button class="btn btn--ghost" type="button" @click="resetFilters">清除筛选</button>
      </div>
      <p class="empty-note">当前查询：{{ currentRangeLabel }}，{{ formatRange(applied.from, applied.to, applied.timezone) }}（{{ applied.timezone }}）。</p>
    </section>

    <template v-else>
      <section v-if="business" class="overview-board" aria-label="总体质量">
        <QualityBoard :business="business" :timeline="timeline" />
      </section>

      <section class="panel quality-section">
        <div class="quality-panel">
          <div class="section-head compact-head">
            <div>
              <h2>时段变化</h2>
              <p class="section-hint">点击格子查看原因</p>
            </div>
          </div>
          <QualityTimeline
            v-if="timeline"
            :model="timeline"
            :selected-key="selectedKey"
            :interactive="true"
            note=""
            @select="onSelect"
          />
        </div>
      </section>

      <section class="attention-section" aria-labelledby="anomaly-title">
        <div class="section-head compact-head">
          <div class="section-title-row">
            <h2 id="anomaly-title">异常</h2>
            <span v-if="anomalies.length > 0" class="count-badge">{{ anomalies.length }}</span>
          </div>
        </div>
        <div v-if="anomalies.length === 0" class="panel panel-pad compact-empty">
          <p class="muted">所选范围内没有异常。</p>
        </div>
        <div v-else class="panel anomaly-list compact-list">
          <article
            v-for="(anomaly, index) in visibleAnomalies"
            :key="`${anomaly.kind}-${anomaly.metric_id ?? 'completeness'}-${anomaly.bucket_start ?? 'total'}-${index}`"
            class="anomaly-row"
            :data-kind="anomaly.kind"
          >
            <span class="anomaly-dot" aria-hidden="true"></span>
            <div class="anomaly-copy">
              <strong>{{ anomalyTitle(anomaly) }}</strong>
              <span class="anomaly-brief">{{ anomalyBrief(anomaly) }}</span>
            </div>
            <router-link
              v-if="anomaly.evidence[0]"
              class="btn btn--secondary btn--xs"
              :to="evidenceRoute(anomaly.evidence[0])"
            >查看</router-link>
          </article>
          <button
            v-if="anomalies.length > 6"
            class="btn btn--ghost btn--sm anomaly-more"
            type="button"
            @click="showAllAnomalies = !showAllAnomalies"
          >{{ showAllAnomalies ? '收起' : `查看全部 ${anomalies.length} 条` }}</button>
        </div>
        <details v-if="comparisonText && applied.comparison" class="comparison-details">
          <summary>与上一时段对比</summary>
          <p>{{ comparisonText }}</p>
        </details>
      </section>
    </template>
  </template>

  <DrilldownDrawer
    :open="selected !== null"
    :title="drawerTitle()"
    kicker="时段明细"
    @close="closeDrawer"
  >
    <template v-if="selected">
      <div class="drawer-status">
        <StatusPill :tone="statusToneFor(selected.cell.state)" :label="statusLabelFor(selected.cell.state)" />
        <p v-if="selected.cell.state === 'untested'">该时间桶没有{{ TASK_TYPE_LABELS[selected.lane.taskType] }}测试记录；时间轴在该位置留白。</p>
        <p v-else>完整率 {{ formatCoverage(selected.cell.completeness.numerator, selected.cell.completeness.denominator, selected.cell.completeness.rate) }}</p>
      </div>

      <template v-if="selected.cell.state !== 'untested'">
        <dl class="drawer-facts">
          <div class="kv"><span class="kv-name">测试项</span><span class="kv-value">{{ selected.cell.execution.planned }}</span></div>
          <div class="kv"><span class="kv-name">流程结束</span><span class="kv-value">{{ selected.cell.execution.completed }}</span></div>
          <div class="kv"><span class="kv-name">执行失败</span><span class="kv-value">{{ selected.cell.execution.failed }}</span></div>
          <div class="kv"><span class="kv-name">已取消</span><span class="kv-value">{{ selected.cell.execution.cancelled }}</span></div>
          <div class="kv"><span class="kv-name">未开始</span><span class="kv-value">{{ selected.cell.execution.not_started }}</span></div>
          <div class="kv"><span class="kv-name">执行中</span><span class="kv-value">{{ selected.cell.execution.running }}</span></div>
          <div class="kv">
            <span class="kv-name">视频起播成功率</span>
            <span class="kv-value">{{ selected.cell.playback ? formatPercent(selected.cell.playback.rate) : '—' }}<small v-if="selected.cell.playback">{{ selected.cell.playback.played }}/{{ selected.cell.playback.denominator }}</small></span>
          </div>
          <div class="kv"><span class="kv-name">访问受限</span><span class="kv-value">{{ selected.cell.flags.blocked ? '有' : '无' }}</span></div>
          <div class="kv"><span class="kv-name">采集失败</span><span class="kv-value">{{ selected.cell.flags.collectionFailed ? '有' : '无' }}</span></div>
        </dl>

        <section class="drawer-section">
          <h3>按模式与平台</h3>
          <div class="table-scroll">
            <table class="drawer-table">
              <caption class="sr-only">按模式与平台拆分</caption>
              <thead>
                <tr><th scope="col">模式</th><th scope="col">平台</th><th scope="col" class="num">测试项</th><th scope="col">完整率</th><th scope="col">主指标</th></tr>
              </thead>
              <tbody>
                <tr v-for="(series, index) in selected.cell.series" :key="index">
                  <th scope="row">{{ series.dimensions.mode ? modeLabel(series.dimensions.mode) : '—' }}</th>
                  <td>{{ series.dimensions.platform || '—' }}</td>
                  <td class="num">{{ series.execution.planned }}</td>
                  <td>{{ formatCoverage(series.completeness.numerator, series.completeness.denominator, series.completeness.rate) }}</td>
                  <td>{{ seriesPrimary(series, selected.lane) }}</td>
                </tr>
              </tbody>
            </table>
          </div>
        </section>

        <section class="drawer-section">
          <h3>详细结果</h3>
          <div class="table-scroll">
            <table class="drawer-table">
              <caption class="sr-only">指标聚合</caption>
              <thead>
                <tr><th scope="col">结果</th><th scope="col">计算方式</th><th scope="col">值</th><th scope="col">成功或合计 / 样本数</th><th scope="col">样本情况</th></tr>
              </thead>
              <tbody>
                <tr v-for="aggregate in selected.cell.aggregates" :key="aggregate.metric_id">
                  <th scope="row">{{ metricLabel(aggregate.metric_id) }}</th>
                  <td>{{ AGGREGATION_LABELS[aggregate.aggregation] }}</td>
                  <td class="num">{{ aggregateDisplay(aggregate) }}</td>
                  <td class="num">{{ aggregate.numerator }} / {{ aggregate.denominator }}</td>
                  <td>{{ aggregateCounts(aggregate) }}</td>
                </tr>
              </tbody>
            </table>
          </div>
        </section>

        <section class="drawer-section">
          <h3>定位记录</h3>
          <div v-if="cellAnomalies(selected.lane, selected.cell).length === 0" class="drawer-metric-lines">
            <p class="muted">该时段没有需要关注的记录。</p>
          </div>
          <div v-else class="drawer-issue-list">
            <div v-for="anomaly in cellAnomalies(selected.lane, selected.cell)" :key="`${anomaly.kind}-${anomaly.metric_id ?? 'coverage'}`" class="drawer-issue">
              <StatusPill :tone="anomaly.kind === 'value_shift' ? 'warn' : 'collect'" :label="ANOMALY_KIND_LABELS[anomaly.kind] ?? anomaly.kind" />
              <strong>{{ anomalyTitle(anomaly) }}</strong>
              <p>{{ anomalyDescription(anomaly) }}</p>
              <router-link v-if="anomaly.evidence[0]" class="btn btn--secondary btn--xs" :to="evidenceRoute(anomaly.evidence[0])">打开记录详情</router-link>
            </div>
          </div>
        </section>
        <p class="drawer-foot-note">数据来自本次查询结果，生成时间 {{ overview ? formatDateTime(overview.generated_at, applied.timezone) : '—' }}。完整率、播放成功率与指标值同时显示分子与分母。</p>
      </template>
    </template>
  </DrilldownDrawer>
</template>

<style scoped>
.overview-head {
  margin-bottom: 10px;
}

.overview-head h1 {
  font-size: clamp(30px, 1.2vw + 24px, 38px);
  line-height: 1.2;
}

.overview-head .page-subtitle {
  margin-top: 2px;
  font-size: 13px;
  line-height: 1.5;
}

.overview-head .page-head-actions .btn {
  min-height: 36px;
}

.overview-filters {
  margin-bottom: 8px;
  padding: 12px 14px 10px;
}

.overview-filters .field {
  gap: 4px;
}

.overview-filters .field-label {
  font-size: 12px;
}

.overview-filters select,
.overview-filters input[type="text"],
.overview-filters input[type="datetime-local"] {
  height: 36px;
  min-height: 36px;
  font-size: 13px;
}

.quick-filter-grid {
  display: grid;
  grid-template-columns: minmax(140px, 1.05fr) minmax(130px, 1fr) minmax(130px, 1fr) auto;
  align-items: end;
  gap: 8px 12px;
}

.quick-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: flex-end;
  gap: 6px;
}

.quick-actions .btn {
  min-height: 36px;
  padding: 0 12px;
  font-size: 13px;
}

.more-filters {
  margin-top: 8px;
  padding-top: 8px;
  border-top: 1px solid var(--np-line);
}

.more-filter-grid {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  align-items: end;
  gap: 8px 12px;
}

.overview-filters .custom-range {
  margin-top: 8px;
  padding: 8px 10px;
}

.overview-filters .field-error {
  min-height: 0;
  margin-top: 4px;
}

.overview-filters .filter-meta {
  gap: 2px 12px;
  margin-top: 8px;
  font-size: 12.5px;
  line-height: 1.45;
}

.overview-filters .filter-meta > span + span {
  padding-left: 12px;
}

.overview-filters .filter-meta .btn {
  margin-left: auto;
  min-height: 28px;
}

.overview-board {
  margin-top: 10px;
}

.compact-head {
  align-items: baseline;
  margin-bottom: 8px;
}

.section-hint {
  margin-top: 2px;
  color: var(--np-ink-3);
  font-size: 12px;
}

.section-title-row {
  display: flex;
  align-items: center;
  gap: 8px;
}

.count-badge {
  display: inline-grid;
  min-width: 22px;
  height: 22px;
  place-items: center;
  padding: 0 6px;
  border-radius: 999px;
  background: var(--np-fail-tint);
  color: var(--np-fail);
  font-size: 12px;
  font-weight: 600;
}

.compact-empty {
  margin-top: 8px;
  padding: 14px 16px;
}

.compact-list {
  margin-top: 8px;
  padding: 4px 16px;
}

.anomaly-row {
  display: grid;
  grid-template-columns: 10px minmax(0, 1fr) auto;
  align-items: center;
  gap: 10px;
  padding: 10px 0;
  border-bottom: 1px solid var(--np-line);
}

.anomaly-row:last-of-type {
  border-bottom: 0;
}

.anomaly-dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--np-warn);
}

.anomaly-row[data-kind="blocked"] .anomaly-dot {
  background: var(--np-blocked);
}

.anomaly-row[data-kind="collection_failed"] .anomaly-dot {
  background: var(--np-collect);
}

.anomaly-row[data-kind="no_data"] .anomaly-dot,
.anomaly-row[data-kind="not_collected"] .anomaly-dot {
  background: var(--np-ink-3);
}

.anomaly-copy {
  display: flex;
  min-width: 0;
  flex-direction: column;
  gap: 2px;
}

.anomaly-copy strong {
  overflow: hidden;
  font-size: 13.5px;
  font-weight: 600;
  line-height: 1.4;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.anomaly-brief {
  overflow: hidden;
  color: var(--np-ink-3);
  font-size: 12px;
  line-height: 1.4;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.anomaly-more {
  display: block;
  margin: 8px auto 4px;
}

.comparison-details {
  margin-top: 12px;
  color: var(--np-ink-3);
  font-size: 12px;
  line-height: 1.6;
}

.comparison-details summary {
  cursor: pointer;
  color: var(--np-ink-2);
  font-weight: 600;
}

.comparison-details p {
  margin-top: 4px;
}

.verdict {
  padding: 10px 0 14px;
}

.verdict-lead {
  font-size: 20px;
  line-height: 1.55;
}

.result-lines {
  display: flex;
  flex-direction: column;
  gap: 4px;
  max-width: 100ch;
  margin-top: 8px;
}

.result-line {
  display: flex;
  align-items: baseline;
  gap: 10px;
  font-size: 14px;
  line-height: 1.55;
  color: var(--np-ink-2);
}

.result-type {
  flex: 0 0 64px;
  font-weight: 600;
  color: var(--np-ink);
}

.result-detail {
  min-width: 0;
}

.verdict-compare {
  margin-top: 6px;
  font-size: 14px;
  line-height: 1.55;
}

.verdict-separate {
  margin-top: 8px;
  font-size: 13px;
  line-height: 1.5;
}

.quality-section {
  margin-top: 10px;
}

.quality-section .quality-panel {
  padding: 14px 18px 12px;
}

.attention-section {
  margin-top: 20px;
}

@media (max-width: 900px) {
  .quick-filter-grid {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }

  .quick-actions {
    grid-column: 1 / -1;
    justify-content: flex-start;
  }

  .more-filter-grid {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}

@media (max-width: 760px) {
  .overview-head h1 {
    font-size: 28px;
  }

  .quick-actions .btn {
    flex: 1 1 auto;
  }

  .result-line {
    flex-direction: column;
    gap: 2px;
  }

  .result-type {
    flex: none;
  }

  .quality-section .quality-panel {
    padding: 12px 12px 10px;
  }
}

@media (max-width: 520px) {
  .quick-filter-grid,
  .more-filter-grid {
    grid-template-columns: 1fr;
  }
}
</style>
