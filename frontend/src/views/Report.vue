<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import { v2Api } from '@/api/v2'
import { apiErrorDetail, apiErrorMessage } from '@/api/http'
import QualityBoard from '@/components/QualityBoard.vue'
import QualityTimeline from '@/components/QualityTimeline.vue'
import StateNotice from '@/components/StateNotice.vue'
import { useOverviewStore } from '@/stores/overview'
import { usePrefsStore } from '@/stores/prefs'
import { openGuide } from '@/utils/guide'
import type { Anomaly, Mode, Overview, TaskType } from '@/types/contracts'
import {
  OVERVIEW_METRIC_INFO,
  buildTimeline,
  buildOverviewQuery,
  summarizeOverview,
  summarizeBusiness,
  type OverviewOptions,
} from '@/utils/overview'
import { ANOMALY_KIND_LABELS, TASK_TYPE_LABELS, modeLabel } from '@/utils/labels'
import {
  defaultPrecisionForUnit,
  formatBucketLabel,
  formatDateTime,
  formatInteger,
  formatPercent,
  formatRange,
  formatUnitValue,
} from '@/utils/format'

const route = useRoute()
const prefs = usePrefsStore()
const overviewStore = useOverviewStore()

const overview = ref<Overview | null>(null)
const loading = ref(false)
const error = ref<unknown>(null)
const applied = ref<OverviewOptions | null>(null)
const reusedSnapshot = ref(false)
const manualFullscreen = ref(false)
const browserFullscreen = ref(false)
const slideRef = ref<HTMLElement | null>(null)
let requestSeq = 0

function autoGranularity(from: string, to: string): OverviewOptions['granularity'] {
  const span = new Date(to).getTime() - new Date(from).getTime()
  if (span <= 48 * 3600 * 1000) return 'hour'
  if (span <= 45 * 24 * 3600 * 1000) return 'day'
  if (span <= 365 * 24 * 3600 * 1000) return 'week'
  return 'month'
}

function textParam(value: unknown, fallback: string): string {
  return typeof value === 'string' && value.length > 0 ? value : fallback
}

function readOptions(): { options: OverviewOptions; query: Record<string, string> } {
  const q = route.query
  const now = Date.now()
  const toParam = typeof q.to === 'string' && !Number.isNaN(new Date(q.to).getTime()) ? q.to : new Date(now).toISOString()
  const fromParam =
    typeof q.from === 'string' && !Number.isNaN(new Date(q.from).getTime())
      ? q.from
      : new Date(new Date(toParam).getTime() - 24 * 3600 * 1000).toISOString()
  const granularityParam = textParam(q.granularity, 'auto')
  const granularity =
    granularityParam === 'total' || granularityParam === 'hour' || granularityParam === 'day' || granularityParam === 'week' || granularityParam === 'month'
      ? granularityParam
      : autoGranularity(fromParam, toParam)
  const modeParam = textParam(q.mode, 'all')
  const mode: Mode | 'all' = modeParam === 'quick' || modeParam === 'full' ? modeParam : 'all'
  const typeParam = textParam(q.type, 'all')
  const taskType: TaskType | 'all' = ['website', 'video', 'download', 'ping'].includes(typeParam)
    ? (typeParam as TaskType)
    : 'all'
  const options: OverviewOptions = {
    from: fromParam,
    to: toParam,
    timezone: textParam(q.tz, prefs.timezone),
    granularity,
    mode,
    platform: textParam(q.platform, ''),
    taskType,
    comparison: q.compare !== '0',
    anomalyMinimumDenominator: 3,
    anomalyRelativeThreshold: 0.2,
  }
  const query: Record<string, string> = {
    range: textParam(q.range, 'custom'),
    from: options.from,
    to: options.to,
    tz: options.timezone,
    granularity: granularityParam,
    mode: options.mode,
    platform: options.platform,
    type: options.taskType,
    compare: options.comparison ? '1' : '0',
  }
  return { options, query }
}

const parsed = readOptions()
const reportQuery = ref<Record<string, string>>(parsed.query)

const summary = computed(() => (overview.value ? summarizeOverview(overview.value) : null))
const timeline = computed(() => (overview.value ? buildTimeline(overview.value) : null))
const anomalies = computed(() => overview.value?.anomalies ?? [])
const reportAnomalies = computed(() => {
  const priority: Record<string, number> = {
    blocked: 0,
    collection_failed: 1,
    value_shift: 2,
    not_collected: 3,
    no_data: 4,
  }
  const seen = new Set<string>()
  return [...anomalies.value]
    .sort((left, right) => {
      const order = (priority[left.kind] ?? 5) - (priority[right.kind] ?? 5)
      if (order !== 0) return order
      if (left.metric_id === null && right.metric_id !== null) return 1
      if (left.metric_id !== null && right.metric_id === null) return -1
      return 0
    })
    .filter((anomaly) => {
      const key = `${anomaly.kind}:${anomaly.dimensions.task_type ?? ''}:${anomaly.dimensions.mode ?? ''}:${anomaly.dimensions.platform ?? ''}:${anomaly.bucket_start ?? 'total'}`
      if (seen.has(key)) return false
      seen.add(key)
      return true
    })
})
const business = computed(() => (overview.value ? summarizeBusiness(overview.value) : null))
const isFullscreen = computed(() => browserFullscreen.value || manualFullscreen.value)

const filterSummary = computed(() => {
  if (!applied.value) return ''
  const parts: string[] = []
  if (applied.value.taskType !== 'all') parts.push(TASK_TYPE_LABELS[applied.value.taskType])
  if (applied.value.mode !== 'all') parts.push(`${modeLabel(applied.value.mode)}模式`)
  if (applied.value.platform) parts.push(`平台 ${applied.value.platform}`)
  parts.push(applied.value.comparison ? '对比前一等长时段' : '未启用对比')
  return parts.join(' · ')
})

function metricLabel(metricId: string | null): string {
  if (!metricId) return '完整率'
  return OVERVIEW_METRIC_INFO[metricId]?.label ?? metricId
}

function formatAnomalyValue(metricId: string | null, value: number | null): string {
  if (value === null) return '—'
  if (!metricId) return formatInteger(value)
  const selection = applied.value ? buildOverviewQuery(applied.value).metrics.find((item) => item.metric_id === metricId) : undefined
  if (selection?.aggregation === 'success_ratio') return formatPercent(value)
  const info = OVERVIEW_METRIC_INFO[metricId]
  return info ? formatUnitValue(value, info.unit, defaultPrecisionForUnit(info.unit)) : formatInteger(value)
}

function anomalyTitle(anomaly: Anomaly): string {
  const kind = ANOMALY_KIND_LABELS[anomaly.kind] ?? anomaly.kind
  if (anomaly.kind === 'value_shift') return `${metricLabel(anomaly.metric_id)}变化`
  if (anomaly.metric_id === null) return `${kind}：完整率未达到 100%`
  return `${kind}：${metricLabel(anomaly.metric_id)}`
}

function anomalyMeta(anomaly: Anomaly): string {
  if (!applied.value) return ''
  const bucket = formatBucketLabel(anomaly.bucket_start, applied.value.granularity, applied.value.timezone)
  if (anomaly.kind === 'value_shift') {
    return `${bucket} · ${metricLabel(anomaly.metric_id)} ${formatAnomalyValue(anomaly.metric_id, anomaly.baseline)} → ${formatAnomalyValue(anomaly.metric_id, anomaly.current)}`
  }
  if (anomaly.metric_id === null) return `${bucket} · 完整率未达 100%`
  const dims: string[] = []
  if (anomaly.dimensions.task_type) dims.push(TASK_TYPE_LABELS[anomaly.dimensions.task_type])
  if (anomaly.dimensions.mode) dims.push(`${modeLabel(anomaly.dimensions.mode)}模式`)
  if (anomaly.dimensions.platform) dims.push(`平台 ${anomaly.dimensions.platform}`)
  return `${bucket} · ${dims.join(' · ') || '全部范围'}`
}

async function load(options: OverviewOptions, forceFetch: boolean): Promise<void> {
  const cached = overviewStore.getSnapshot(options)
  if (cached && !forceFetch) {
    overview.value = cached.overview
    applied.value = options
    reusedSnapshot.value = true
    error.value = null
    return
  }
  const seq = ++requestSeq
  loading.value = true
  error.value = null
  try {
    const data = await v2Api.overview(buildOverviewQuery(options))
    if (seq !== requestSeq) return
    overview.value = data
    applied.value = options
    reusedSnapshot.value = false
    overviewStore.save(options, data)
  } catch (cause) {
    if (seq !== requestSeq) return
    error.value = cause
  } finally {
    if (seq === requestSeq) loading.value = false
  }
}

function retry(): void {
  void load(parsed.options, true)
}

function toggleFullscreen(): void {
  if (document.fullscreenElement) {
    void document.exitFullscreen()
    return
  }
  const root = document.documentElement
  if (typeof root.requestFullscreen === 'function') {
    root.requestFullscreen().then(() => { manualFullscreen.value = false }).catch(() => { manualFullscreen.value = !manualFullscreen.value })
  } else {
    manualFullscreen.value = !manualFullscreen.value
  }
}

function printReport(): void {
  window.print()
}

function syncFullscreenFlag(): void {
  browserFullscreen.value = Boolean(document.fullscreenElement)
}

function onKeydown(event: KeyboardEvent): void {
  if (event.key === 'Escape' && manualFullscreen.value && !document.fullscreenElement) {
    manualFullscreen.value = false
  }
}

watch(isFullscreen, (value) => document.body.classList.toggle('is-fullscreen', value))

onMounted(() => {
  void load(parsed.options, false)
  document.addEventListener('fullscreenchange', syncFullscreenFlag)
  window.addEventListener('keydown', onKeydown)
})

onBeforeUnmount(() => {
  requestSeq += 1
  document.body.classList.remove('is-fullscreen')
  document.removeEventListener('fullscreenchange', syncFullscreenFlag)
  window.removeEventListener('keydown', onKeydown)
  if (document.fullscreenElement) void document.exitFullscreen()
})
</script>

<template>
  <main class="report-shell">
    <div class="report-toolbar">
      <router-link class="btn btn--ghost" :to="{ name: 'Overview', query: reportQuery }">返回质量概览</router-link>
      <div class="report-toolbar-actions">
        <span v-if="reusedSnapshot" class="sample-tag" style="background:var(--np-ok-tint);color:var(--np-ok)">与概览使用同一份结果</span>
        <button class="btn btn--ghost" type="button" @click="openGuide('share')">使用说明</button>
        <button class="btn btn--secondary" type="button" @click="prefs.toggleTheme()">{{ prefs.theme === 'dark' ? '浅色' : '深色' }}</button>
        <button class="btn btn--secondary" type="button" :aria-pressed="isFullscreen" @click="toggleFullscreen">{{ isFullscreen ? '退出全屏' : '全屏查看' }}</button>
        <button class="btn btn--primary" type="button" @click="printReport">打印或另存 PDF</button>
      </div>
    </div>

    <StateNotice v-if="loading && !overview" kind="loading" title="正在读取汇报数据" />
    <StateNotice v-else-if="error && !overview" kind="error" title="汇报数据读取失败" :message="apiErrorMessage(error)" :detail="apiErrorDetail(error)">
      <button class="btn btn--primary btn--sm" type="button" @click="retry">重试</button>
    </StateNotice>

    <div v-else-if="overview && applied && summary" class="stage">
      <article ref="slideRef" class="report-slide" aria-label="网络质量汇报页面">
        <header class="slide-head">
          <div>
            <p class="slide-brand">NetPulse 网络质量监测</p>
            <div class="slide-title">
              <h1>网络质量汇报</h1>
              <p class="slide-window">{{ formatRange(applied.from, applied.to, applied.timezone) }}（{{ applied.timezone }}）</p>
            </div>
          </div>
          <div class="slide-meta">
            <span>{{ filterSummary }}</span>
            <span>查询生成：{{ formatDateTime(overview.generated_at, applied.timezone) }}</span>
            <span>粒度：{{ applied.granularity === 'total' ? '合计' : applied.granularity === 'hour' ? '小时' : applied.granularity === 'day' ? '天' : applied.granularity === 'week' ? '周' : '月' }}</span>
          </div>
        </header>

        <template v-if="!summary.hasData">
          <div class="slide-empty">
            <h2>所选时段没有测试数据</h2>
            <p>调整时段或筛选条件后再看。</p>
          </div>
        </template>

        <template v-else>
          <QualityBoard v-if="business" :business="business" :timeline="timeline" variant="report" />

          <div class="slide-main">
            <section class="slide-quality" aria-labelledby="report-quality-title">
              <div class="slide-section-head compact-head">
                <h2 id="report-quality-title">时段变化</h2>
              </div>
              <QualityTimeline v-if="timeline" :model="timeline" :interactive="false" />
            </section>
            <section class="slide-attention" aria-labelledby="report-attention-title">
              <div class="slide-section-head compact-head">
                <div class="report-attention-title">
                  <h2 id="report-attention-title">异常</h2>
                  <span v-if="reportAnomalies.length > 0" class="report-count">{{ reportAnomalies.length }}</span>
                </div>
              </div>
              <div v-if="reportAnomalies.length === 0" class="rep-empty">没有异常。</div>
              <div v-else class="rep-incidents">
                <article v-for="(anomaly, index) in reportAnomalies.slice(0, 4)" :key="`${anomaly.kind}-${anomaly.metric_id ?? 'coverage'}-${index}`" class="rep-incident" :data-kind="anomaly.kind">
                  <span class="rep-dot" aria-hidden="true"></span>
                  <div class="rep-incident-copy">
                    <strong>{{ anomalyTitle(anomaly) }}</strong>
                    <p>{{ anomalyMeta(anomaly) }}</p>
                  </div>
                </article>
                <p v-if="reportAnomalies.length > 4" class="rep-empty">还有 {{ reportAnomalies.length - 4 }} 条，见质量概览。</p>
              </div>
            </section>
          </div>

          <footer class="slide-foot">
            <span>成功率 = 成功 ÷ 可判断</span>
            <span>测试项 {{ formatInteger(summary.execution.planned) }} · 失败 {{ business?.failures ?? 0 }} · 受限 {{ business?.blocked ?? 0 }} · 采集失败 {{ business?.collectionFailed ?? 0 }} · 缺失 {{ business?.noData ?? 0 }}</span>
          </footer>
        </template>
      </article>
    </div>

    <p class="report-hint">打印时选择横向版面；与质量概览使用同一查询条件。</p>
  </main>
</template>

<style scoped>
.report-slide {
  width: min(100%, calc((100vh - 150px) * 16 / 9));
  aspect-ratio: 16 / 9;
  overflow: hidden;
}

.slide-main {
  display: grid;
  grid-template-columns: minmax(0, 1.55fr) minmax(0, 1fr);
  gap: 22px;
  align-items: start;
}

.compact-head {
  margin-bottom: 6px;
}

.report-attention-title {
  display: flex;
  align-items: center;
  gap: 8px;
}

.report-count {
  display: inline-grid;
  min-width: 21px;
  height: 21px;
  place-items: center;
  padding: 0 6px;
  border-radius: 999px;
  background: var(--np-fail-tint);
  color: var(--np-fail);
  font-size: 11px;
  font-weight: 600;
}

.rep-incidents {
  display: flex;
  flex-direction: column;
}

.rep-incident {
  display: grid;
  grid-template-columns: 8px minmax(0, 1fr);
  align-items: start;
  gap: 9px;
  padding: 9px 0;
  border-bottom: 1px solid var(--np-line);
}

.rep-dot {
  width: 8px;
  height: 8px;
  margin-top: 5px;
  border-radius: 50%;
  background: var(--np-warn);
}

.rep-incident[data-kind="blocked"] .rep-dot {
  background: var(--np-blocked);
}

.rep-incident[data-kind="collection_failed"] .rep-dot {
  background: var(--np-collect);
}

.rep-incident[data-kind="no_data"] .rep-dot,
.rep-incident[data-kind="not_collected"] .rep-dot {
  background: var(--np-ink-3);
}

.rep-incident-copy {
  min-width: 0;
}

.rep-incident-copy strong {
  display: block;
  overflow: hidden;
  font-size: 13px;
  font-weight: 600;
  line-height: 1.4;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.rep-incident-copy p {
  margin-top: 2px;
  overflow: hidden;
  color: var(--np-ink-3);
  font-size: 11px;
  line-height: 1.45;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.slide-quality :deep(.tl-mobile-metrics) {
  display: none;
}

@media (min-width: 761px) {
  .slide-quality :deep(.timeline) {
    --tl-metrics-w: 0px;
  }

  .slide-quality :deep(.tl-metrics),
  .slide-quality :deep(.tl-metric-head) {
    visibility: hidden;
  }
}

.slide-task-line {
  display: flex;
  align-items: baseline;
  gap: 8px;
}

.slide-task-line b {
  flex: none;
  font-weight: 600;
  color: var(--np-ink);
}

.slide-compare {
  color: var(--np-ink-3);
}

.report-shell {
  background: var(--np-bg);
}

.report-slide :deep(.timeline[data-variant="report"] .tl-cell) {
  cursor: default;
}

body.is-fullscreen .report-slide {
  width: min(100vw, calc(100vh * 16 / 9));
}

@media (min-width: 761px) {
  .report-slide .slide-headline {
    max-width: none;
    font-size: 1.95cqw;
    line-height: 1.4;
  }

  .report-slide .slide-sub {
    gap: 0.05cqw;
    font-size: 0.94cqw;
    line-height: 1.5;
  }

  .report-slide .slide-task-line {
    gap: 0.55cqw;
  }

  .report-slide :deep(.tl-metrics) {
    grid-template-columns: 1fr 1fr;
    gap: 0.8cqw;
  }

  .report-slide :deep(.timeline) {
    --tl-metrics-w: 0px;
  }

  .report-slide :deep(.tl-metric-line) {
    gap: 0.25cqw;
    line-height: 1.25;
  }

  .report-slide :deep(.tl-val) {
    font-size: 1cqw;
  }

  .report-slide :deep(.tl-n) {
    font-size: 0.72cqw;
  }
}

@media (max-width: 760px) {
  .report-slide {
    width: 100%;
    aspect-ratio: auto;
    overflow: visible;
  }

  .slide-main {
    grid-template-columns: 1fr;
  }

  .slide-head {
    flex-direction: column;
  }

  .slide-meta {
    align-items: flex-start;
    text-align: left;
  }

  .slide-headline {
    font-size: 20px;
  }
}

@media print {
  .report-slide {
    aspect-ratio: auto;
  }

  .slide-main {
    grid-template-columns: minmax(0, 1.55fr) minmax(0, 1fr);
  }
}
</style>
