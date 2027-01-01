<script setup lang="ts">
import { nextTick, reactive } from 'vue'
import type { CSSProperties } from 'vue'
import type { Aggregate } from '@/types/contracts'
import type { CellState, TimelineCell, TimelineLane, TimelineModel } from '@/utils/overview'
import { LANE_METRIC_CONFIG } from '@/utils/overview'
import { SAMPLE_STATUS_LABELS, TASK_TYPE_LABELS, modeLabel } from '@/utils/labels'
import { formatPercent, formatUnitValue, defaultPrecisionForUnit, formatBucketLabel, formatAxisLabel, formatCoverage } from '@/utils/format'

const props = withDefaults(defineProps<{
  model: TimelineModel
  interactive?: boolean
  selectedKey?: string | null
  note?: string
}>(), {
  interactive: true,
  selectedKey: null,
  note: '',
})

const emit = defineEmits<{
  (event: 'select', payload: { lane: TimelineLane; cell: TimelineCell }): void
}>()

const focusIndex = reactive<Record<string, number>>({})
const cellElements = new Map<string, HTMLButtonElement>()

const STATE_LABELS: Record<CellState, string> = {
  normal: '正常',
  failed: '业务失败',
  inconclusive: '结果不完整',
  blocked: '访问受限',
  collection_failed: '采集失败',
  untested: '未测试',
}

const LEGEND = [
  { kind: 'normal', label: '正常' },
  { kind: 'failed', label: '业务失败' },
  { kind: 'inconclusive', label: '结果不完整' },
  { kind: 'blocked', label: '访问受限' },
  { kind: 'collection_failed', label: '采集失败' },
  { kind: 'untested', label: '未测试' },
]

function laneKey(lane: TimelineLane): string {
  return lane.taskType
}

function cellKey(lane: TimelineLane, cell: TimelineCell): string {
  return `${lane.taskType}:${cell.bucketStart ?? 'total'}`
}

function cellRef(lane: TimelineLane, cell: TimelineCell) {
  return (element: Element | { $el?: Element } | null) => {
    const node = element && 'nodeType' in element ? (element as HTMLElement) : (element as { $el?: HTMLElement } | null)?.$el
    const key = cellKey(lane, cell)
    if (node instanceof HTMLButtonElement) cellElements.set(key, node)
    else cellElements.delete(key)
  }
}

function focusCell(lane: TimelineLane, index: number): void {
  const cell = lane.cells[index]
  if (!cell) return
  focusIndex[laneKey(lane)] = index
  nextTick(() => cellElements.get(cellKey(lane, cell))?.focus())
}

function onCellKeydown(event: KeyboardEvent, lane: TimelineLane, index: number): void {
  const last = lane.cells.length - 1
  let next = index
  if (event.key === 'ArrowRight') next = Math.min(last, index + 1)
  else if (event.key === 'ArrowLeft') next = Math.max(0, index - 1)
  else if (event.key === 'Home') next = 0
  else if (event.key === 'End') next = last
  else return
  event.preventDefault()
  focusCell(lane, next)
}

function isSelected(lane: TimelineLane, cell: TimelineCell): boolean {
  return props.selectedKey === cellKey(lane, cell)
}

function tabIndex(lane: TimelineLane, index: number): number | undefined {
  if (!props.interactive) return undefined
  return (focusIndex[laneKey(lane)] ?? 0) === index ? 0 : -1
}

function aggregateValue(aggregate: Aggregate | null): { value: string; note: string } {
  if (!aggregate) return { value: '无数据', note: '' }
  if (aggregate.status !== 'observed' || aggregate.value === null) {
    const label = aggregate.status === 'no_data' ? '无数据' : (SAMPLE_STATUS_LABELS[aggregate.status] ?? aggregate.status)
    return { value: label, note: `样本 ${aggregate.denominator}` }
  }
  if (aggregate.aggregation === 'success_ratio' || aggregate.unit === 'ratio') {
    return { value: formatPercent(aggregate.value, 1), note: `样本 ${aggregate.denominator}` }
  }
  return {
    value: formatUnitValue(aggregate.value, aggregate.unit, defaultPrecisionForUnit(aggregate.unit)),
    note: `样本 ${aggregate.denominator}`,
  }
}

function primaryLabelFor(lane: TimelineLane): string {
  return LANE_METRIC_CONFIG[lane.taskType].primaryLabel
}

function primaryValues(lane: TimelineLane): Array<{ mode: string; value: string; note: string }> {
  const config = LANE_METRIC_CONFIG[lane.taskType]
  const sources =
    lane.modeSummaries.length > 0
      ? lane.modeSummaries.map((entry) => ({ mode: modeLabel(entry.mode), summary: entry.summary }))
      : [{ mode: '', summary: lane.summary }]
  return sources.map(({ mode, summary }) => {
    if (lane.taskType === 'video') {
      const playback = summary.playback
      if (!playback || playback.rate === null) return { mode, value: '暂无数据', note: '' }
      return { mode, value: formatPercent(playback.rate, 1), note: `${playback.played}/${playback.denominator}` }
    }
    const aggregate = summary.aggregates.find((item) => item.metric_id === config.primaryMetricId) ?? null
    return { mode, ...aggregateValue(aggregate) }
  })
}

function secondaryFor(lane: TimelineLane): { label: string; value: string; note: string } {
  const config = LANE_METRIC_CONFIG[lane.taskType]
  const aggregate = lane.summary.aggregates.find((item) => item.metric_id === config.secondaryMetricId) ?? null
  return { label: config.secondaryLabel, ...aggregateValue(aggregate) }
}

function cellAria(lane: TimelineLane, cell: TimelineCell): string {
  const bucket = formatBucketLabel(cell.bucketStart, props.model.granularity, props.model.timezone)
  const main = `${TASK_TYPE_LABELS[lane.taskType]}，${bucket}，${STATE_LABELS[cell.state]}`
  if (cell.state === 'untested') return `${main}，该时段没有测试记录`
  return `${main}，完整率 ${formatCoverage(cell.completeness.numerator, cell.completeness.denominator, cell.completeness.rate)}`
}

function cellStyle(cell: TimelineCell): CSSProperties {
  return { '--rate': cell.completeness.rate ?? 0 } as CSSProperties
}

function cellTone(cell: TimelineCell): string | undefined {
  if (cell.state === 'failed') return 'fail'
  if (cell.state === 'inconclusive') return 'warn'
  return undefined
}

function axisLabel(index: number): string {
  const step = Math.max(1, Math.ceil(props.model.buckets.length / 7))
  if (index !== 0 && index !== props.model.buckets.length - 1 && index % step !== 0) return ''
  return formatAxisLabel(props.model.buckets[index], props.model.granularity, props.model.timezone)
}

function gridStyle(): CSSProperties {
  return { '--bins': Math.max(props.model.buckets.length, 1) } as CSSProperties
}
</script>

<template>
  <div v-if="model.buckets.length === 0" class="empty-state panel" style="margin-top:0">
    <h2>所选时段没有测试记录</h2>
    <p>没有测试的时段不会显示为正常。</p>
  </div>
  <div v-else class="timeline" :data-variant="interactive ? 'overview' : 'report'" :style="gridStyle()">
    <div class="tl-scroll" tabindex="0" role="region" aria-label="四类测试共用时间轴，可横向滚动">
      <div class="tl-grid">
        <div class="tl-corner" aria-hidden="true">业务质量</div>
        <div class="tl-axis" aria-hidden="true">
          <span v-for="(bucket, index) in model.buckets" :key="bucket ?? 'total'" class="tl-axis-tick" :title="formatBucketLabel(bucket, model.granularity, model.timezone)">
            {{ axisLabel(index) }}
          </span>
        </div>
        <div class="tl-metric-head" aria-hidden="true">指标</div>
        <template v-for="lane in model.lanes" :key="lane.taskType">
          <div class="tl-label">
            <span class="tl-label-name">{{ TASK_TYPE_LABELS[lane.taskType] }}</span>
            <span class="tl-label-sub">{{ lane.summary.execution.planned }} 个测试项</span>
          </div>
          <div class="tl-strip" role="group" :aria-label="`${TASK_TYPE_LABELS[lane.taskType]}，按时段结果`">
            <template v-for="(cell, index) in lane.cells" :key="cellKey(lane, cell)">
              <button
                v-if="interactive"
                :ref="cellRef(lane, cell)"
                type="button"
                class="tl-cell"
                :class="{ 'is-selected': isSelected(lane, cell) }"
                aria-haspopup="dialog"
                :data-state="cell.state"
                :data-tone="cellTone(cell)"
                :aria-label="cellAria(lane, cell)"
                :title="cellAria(lane, cell)"
                :style="cellStyle(cell)"
                :tabindex="tabIndex(lane, index)"
                @click="emit('select', { lane, cell })"
                @keydown="onCellKeydown($event, lane, index)"
              >
                <span v-if="cell.completeness.rate !== null && cell.state !== 'untested'" class="tl-bar" aria-hidden="true"></span>
                <span v-else-if="cell.state !== 'untested'" class="tl-pattern" aria-hidden="true"></span>
                <span v-if="cell.flags.blocked || cell.flags.collectionFailed || cell.state === 'inconclusive'" class="tl-marks" aria-hidden="true">
                  <i v-if="cell.flags.blocked" class="tl-mark tl-mark--blocked"></i>
                  <i v-if="cell.flags.collectionFailed" class="tl-mark tl-mark--collect"></i>
                  <i v-if="cell.state === 'inconclusive'" class="tl-mark tl-mark--inconclusive"></i>
                </span>
              </button>
              <div
                v-else
                class="tl-cell"
                role="img"
                :data-state="cell.state"
                :data-tone="cellTone(cell)"
                :aria-label="cellAria(lane, cell)"
                :title="cellAria(lane, cell)"
                :style="cellStyle(cell)"
              >
                <span v-if="cell.completeness.rate !== null && cell.state !== 'untested'" class="tl-bar" aria-hidden="true"></span>
                <span v-else-if="cell.state !== 'untested'" class="tl-pattern" aria-hidden="true"></span>
                <span v-if="cell.flags.blocked || cell.flags.collectionFailed || cell.state === 'inconclusive'" class="tl-marks" aria-hidden="true">
                  <i v-if="cell.flags.blocked" class="tl-mark tl-mark--blocked"></i>
                  <i v-if="cell.flags.collectionFailed" class="tl-mark tl-mark--collect"></i>
                  <i v-if="cell.state === 'inconclusive'" class="tl-mark tl-mark--inconclusive"></i>
                </span>
              </div>
            </template>
          </div>
          <div class="tl-metrics">
            <div class="tl-metric">
              <div class="tl-metric-name">{{ primaryLabelFor(lane) }}</div>
              <div v-for="entry in primaryValues(lane)" :key="entry.mode || 'all'" class="tl-metric-line">
                <span v-if="entry.mode" class="tl-mode">{{ entry.mode }}</span>
                <b class="tl-val">{{ entry.value }}</b>
                <span v-if="entry.note" class="tl-n">{{ entry.note }}</span>
              </div>
            </div>
            <div class="tl-metric">
              <div class="tl-metric-name">{{ secondaryFor(lane).label }}</div>
              <div class="tl-metric-line">
                <b class="tl-val">{{ secondaryFor(lane).value }}</b>
                <span v-if="secondaryFor(lane).note" class="tl-n">{{ secondaryFor(lane).note }}</span>
              </div>
            </div>
          </div>
        </template>
      </div>
    </div>
    <ul class="tl-legend" aria-label="图例">
      <li v-for="item in LEGEND" :key="item.kind" class="tl-legend-item" :data-kind="item.kind">
        <span class="tl-legend-swatch" aria-hidden="true"></span><span>{{ item.label }}</span>
      </li>
    </ul>
    <p v-if="note" class="tl-note">{{ note }}</p>
    <div class="tl-mobile-metrics" aria-label="各业务指标摘要">
      <div v-for="lane in model.lanes" :key="lane.taskType" class="tl-mm-row">
        <div class="tl-mm-name">{{ TASK_TYPE_LABELS[lane.taskType] }}<span>{{ lane.summary.execution.planned }} 个测试项</span></div>
        <div class="tl-mm-metrics">
          <div v-for="entry in primaryValues(lane)" :key="entry.mode || 'all'" class="tl-metric-line">
            <span>{{ primaryLabelFor(lane) }}<template v-if="entry.mode"> {{ entry.mode }}</template></span>
            <b class="tl-val">{{ entry.value }}</b>
          </div>
          <div class="tl-metric-line"><span>{{ secondaryFor(lane).label }}</span><b class="tl-val">{{ secondaryFor(lane).value }}</b></div>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.tl-axis {
  display: grid;
  grid-template-columns: repeat(var(--bins), minmax(0, 1fr));
  gap: var(--tl-cell-gap);
}

.tl-axis-tick {
  min-width: 0;
  overflow: visible;
  white-space: nowrap;
}

.tl-cell[data-state="failed"] .tl-pattern {
  border: 1px solid var(--np-fail);
  background: var(--np-fail-tint);
}

.tl-cell[data-state="inconclusive"] .tl-bar {
  background: var(--np-warn);
}

.tl-cell[data-state="blocked"] .tl-bar,
.tl-cell[data-state="collection_failed"] .tl-bar {
  background: var(--np-ink-3);
}
</style>
