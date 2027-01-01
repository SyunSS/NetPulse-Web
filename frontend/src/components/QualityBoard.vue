<script setup lang="ts">
import { computed } from 'vue'
import type { CSSProperties } from 'vue'
import { LANE_METRIC_CONFIG, type BusinessSummary, type TimelineModel } from '@/utils/overview'
import { TASK_TYPES, TASK_TYPE_LABELS } from '@/utils/labels'
import {
  defaultPrecisionForUnit,
  formatInteger,
  formatPercent,
  formatUnitValue,
} from '@/utils/format'
import type { TaskType } from '@/types/contracts'

const props = withDefaults(
  defineProps<{
    business: BusinessSummary
    timeline: TimelineModel | null
    variant?: 'overview' | 'report'
  }>(),
  { variant: 'overview' },
)

type Tone = 'ok' | 'fail' | 'warn' | 'blocked' | 'collect' | 'neutral'

interface CardCount {
  label: string
  value: string
  tone: Tone
}

interface TaskCard {
  taskType: TaskType
  label: string
  tone: Tone
  status: string
  hasData: boolean
  ringRate: number | null
  primaryValue: string
  primaryLabel: string
  secondaryLabel: string
  secondaryValue: string
  counts: CardCount[]
}

function aggregateFor(taskType: TaskType, metricId: string) {
  const lane = props.timeline?.lanes.find((item) => item.taskType === taskType)
  return lane?.summary.aggregates.find((item) => item.metric_id === metricId) ?? null
}

function ringPercent(rate: number | null): string {
  if (rate === null) return '—'
  return formatPercent(rate, rate === 1 || rate === 0 ? 0 : 1)
}

function secondaryFor(taskType: TaskType): { label: string; value: string } {
  const config = LANE_METRIC_CONFIG[taskType]
  const aggregate = aggregateFor(taskType, config.secondaryMetricId)
  if (!aggregate || aggregate.status !== 'observed' || aggregate.value === null) {
    return { label: config.secondaryLabel, value: '—' }
  }
  return {
    label: config.secondaryLabel,
    value: formatUnitValue(aggregate.value, aggregate.unit, defaultPrecisionForUnit(aggregate.unit)),
  }
}

const cards = computed<TaskCard[]>(() =>
  TASK_TYPES.map((taskType) => {
    const task = props.business.tasks.find((item) => item.taskType === taskType)
    const config = LANE_METRIC_CONFIG[taskType]
    const secondary = secondaryFor(taskType)
    if (!task || !task.hasData) {
      return {
        taskType,
        label: TASK_TYPE_LABELS[taskType],
        tone: 'neutral',
        status: '未测试',
        hasData: false,
        ringRate: null,
        primaryValue: '—',
        primaryLabel: taskType === 'ping' ? '连通正常率' : config.primaryLabel,
        secondaryLabel: secondary.label,
        secondaryValue: '—',
        counts: [],
      }
    }
    const lossRate =
      taskType === 'ping'
        ? (() => {
            const aggregate = aggregateFor(taskType, config.primaryMetricId ?? '')
            return aggregate?.status === 'observed' ? aggregate.value : null
          })()
        : null
    const ringRate =
      taskType === 'ping'
        ? lossRate === null
          ? null
          : Math.max(0, Math.min(1, 1 - lossRate))
        : task.judged > 0
          ? task.successes / task.judged
          : null
    const failures = task.failures ?? 0
    const tone: Tone =
      task.hasFailure
        ? 'fail'
        : task.blocked > 0
          ? 'blocked'
          : task.collectionFailed > 0
            ? 'collect'
            : taskType === 'ping' && lossRate !== null && lossRate > 0
              ? 'warn'
              : ringRate !== null
                ? 'ok'
                : 'neutral'
    const status =
      tone === 'fail'
        ? '需处理'
        : tone === 'blocked'
          ? '有受限'
          : tone === 'collect'
            ? '采集失败'
            : tone === 'warn'
              ? '有丢包'
              : tone === 'ok'
                ? '正常'
                : '无结果'
    const counts: CardCount[] = []
    if (task.judged > 0) counts.push({ label: taskType === 'ping' ? '已测得' : '可判断', value: formatInteger(task.judged), tone: 'neutral' })
    if (taskType === 'ping' && lossRate !== null) {
      counts.push({ label: '丢包', value: formatPercent(lossRate, 1), tone: lossRate > 0 ? 'warn' : 'ok' })
    }
    if (failures > 0) counts.push({ label: '失败', value: formatInteger(failures), tone: 'fail' })
    if (task.blocked > 0) counts.push({ label: '受限', value: formatInteger(task.blocked), tone: 'blocked' })
    if (task.collectionFailed > 0) counts.push({ label: '采集失败', value: formatInteger(task.collectionFailed), tone: 'collect' })
    if (task.noData > 0) counts.push({ label: '缺失', value: formatInteger(task.noData), tone: 'neutral' })
    return {
      taskType,
      label: TASK_TYPE_LABELS[taskType],
      tone,
      status,
      hasData: true,
      ringRate,
      primaryValue: ringPercent(ringRate),
      primaryLabel: taskType === 'ping' ? '连通正常率' : config.primaryLabel,
      secondaryLabel: secondary.label,
      secondaryValue: secondary.value,
      counts,
    }
  }),
)

const hero = computed(() => {
  const failures = props.business.failures
  const missing = props.business.blocked + props.business.collectionFailed + props.business.noData
  const tested = cards.value.filter((card) => card.hasData).length
  const untested = cards.value.length - tested
  const attention = cards.value.filter((card) => ['fail', 'blocked', 'collect', 'warn'].includes(card.tone)).length
  let tone: Tone = 'neutral'
  let title = '暂无可用结果'
  if (props.business.hasData) {
    if (failures > 0) {
      tone = 'fail'
      title = `发现 ${failures} 次业务失败`
    } else if (props.business.blocked > 0) {
      tone = 'blocked'
      title = `存在 ${props.business.blocked} 次受限`
    } else if (props.business.collectionFailed > 0) {
      tone = 'collect'
      title = `存在 ${props.business.collectionFailed} 次采集失败`
    } else if (props.business.noData > 0) {
      tone = 'warn'
      title = `存在 ${props.business.noData} 项缺失`
    } else if (props.business.judged > 0) {
      tone = 'ok'
      title = '业务运行正常'
    } else {
      title = '暂无可判断结果'
    }
  }
  const details = [
    `${tested} 类已测试`,
    ...(attention > 0 ? [`${attention} 类需关注`] : []),
    ...(untested > 0 ? [`${untested} 类未测试`] : []),
  ].join(' · ')
  const kpis = [
    { label: '测试项', value: formatInteger(props.business.planned), tone: 'neutral' as Tone },
    { label: '可判断', value: formatInteger(props.business.judged), tone: 'neutral' as Tone },
    { label: '失败', value: formatInteger(failures), tone: failures > 0 ? ('fail' as Tone) : ('neutral' as Tone) },
    { label: '受限/缺失', value: formatInteger(missing), tone: missing > 0 ? ('warn' as Tone) : ('neutral' as Tone) },
  ]
  return { tone, title, details, kpis, symbol: tone === 'ok' ? '✓' : tone === 'neutral' ? '–' : '!' }
})

function ringStyle(card: TaskCard): CSSProperties {
  return { '--rate': String(Math.round((card.ringRate ?? 0) * 100)) } as CSSProperties
}
</script>

<template>
  <div class="quality-board" :class="{ 'is-report': variant === 'report' }">
    <section class="quality-hero" :data-tone="hero.tone" aria-label="总体质量状态">
      <div class="hero-mark" aria-hidden="true">{{ hero.symbol }}</div>
      <div class="hero-copy">
        <span class="hero-kicker">总体质量</span>
        <h2>{{ hero.title }}</h2>
        <p>{{ hero.details }}</p>
      </div>
      <div class="hero-kpis">
        <div v-for="kpi in hero.kpis" :key="kpi.label" class="hero-kpi" :data-tone="kpi.tone">
          <span>{{ kpi.label }}</span>
          <strong>{{ kpi.value }}</strong>
        </div>
      </div>
    </section>

    <section class="task-cards" aria-label="四类测试状态">
      <article v-for="card in cards" :key="card.taskType" class="task-card" :data-tone="card.tone" :class="{ 'is-empty': !card.hasData }">
        <header class="task-card-head">
          <span class="task-card-name">{{ card.label }}</span>
          <span class="task-card-status"><i aria-hidden="true"></i>{{ card.status }}</span>
        </header>
        <div class="task-card-main">
          <div class="ring" :style="ringStyle(card)" aria-hidden="true">
            <div class="ring-inner">
              <strong>{{ card.primaryValue }}</strong>
              <span>{{ card.primaryLabel }}</span>
            </div>
          </div>
          <div class="task-card-side">
            <span class="task-card-metric-label">{{ card.secondaryLabel }}</span>
            <strong class="task-card-metric-value">{{ card.secondaryValue }}</strong>
            <div v-if="card.counts.length > 0" class="task-card-counts">
              <span v-for="count in card.counts" :key="count.label" class="count-chip" :data-tone="count.tone">
                {{ count.label }} <b>{{ count.value }}</b>
              </span>
            </div>
          </div>
        </div>
      </article>
    </section>
  </div>
</template>

<style scoped>
.quality-board {
  display: flex;
  flex-direction: column;
  gap: 14px;
}

.quality-hero {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr) auto;
  align-items: center;
  gap: 16px;
  padding: 16px 20px;
  border: 1px solid var(--np-line);
  border-radius: var(--np-r-xl);
  background: var(--np-surface);
}

.hero-mark {
  display: grid;
  width: 52px;
  height: 52px;
  place-items: center;
  border: 1px solid var(--np-line);
  border-radius: 50%;
  color: var(--np-ink-3);
  font-family: var(--np-font-serif);
  font-size: 25px;
  font-weight: 600;
  line-height: 1;
}

.quality-hero[data-tone="ok"] .hero-mark {
  border-color: var(--np-ok);
  background: var(--np-ok-tint);
  color: var(--np-ok);
}

.quality-hero[data-tone="fail"] .hero-mark {
  border-color: var(--np-fail);
  background: var(--np-fail-tint);
  color: var(--np-fail);
}

.quality-hero[data-tone="blocked"] .hero-mark,
.quality-hero[data-tone="warn"] .hero-mark {
  border-color: var(--np-warn);
  background: var(--np-warn-tint);
  color: var(--np-warn);
}

.quality-hero[data-tone="collect"] .hero-mark {
  border-color: var(--np-collect);
  background: var(--np-collect-tint);
  color: var(--np-collect);
}

.hero-copy {
  min-width: 0;
}

.hero-kicker {
  color: var(--np-ink-3);
  font-size: 11px;
  font-weight: 600;
  letter-spacing: 0.08em;
}

.hero-copy h2 {
  margin-top: 2px;
  font-family: var(--np-font-serif);
  font-size: clamp(22px, 2vw, 30px);
  font-weight: 600;
  line-height: 1.2;
}

.hero-copy p {
  margin-top: 4px;
  color: var(--np-ink-3);
  font-size: 12.5px;
  line-height: 1.4;
}

.hero-kpis {
  display: flex;
  gap: 8px;
}

.hero-kpi {
  display: flex;
  min-width: 74px;
  flex-direction: column;
  gap: 2px;
  padding: 5px 10px;
  border-left: 1px solid var(--np-line);
}

.hero-kpi span {
  color: var(--np-ink-3);
  font-size: 11px;
  line-height: 1.3;
}

.hero-kpi strong {
  font-family: var(--np-font-serif);
  font-size: 22px;
  font-weight: 600;
  line-height: 1.1;
}

.hero-kpi[data-tone="fail"] strong {
  color: var(--np-fail);
}

.hero-kpi[data-tone="warn"] strong {
  color: var(--np-warn);
}

.task-cards {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: 12px;
}

.task-card {
  --tone-color: var(--np-idle-line);
  --tone-tint: var(--np-surface-2);
  min-width: 0;
  padding: 13px 14px 14px;
  border: 1px solid var(--np-line);
  border-radius: var(--np-r-lg);
  background: var(--np-surface);
}

.task-card[data-tone="ok"] {
  --tone-color: var(--np-ok);
  --tone-tint: var(--np-ok-tint);
}

.task-card[data-tone="fail"] {
  --tone-color: var(--np-fail);
  --tone-tint: var(--np-fail-tint);
}

.task-card[data-tone="warn"] {
  --tone-color: var(--np-warn);
  --tone-tint: var(--np-warn-tint);
}

.task-card[data-tone="blocked"] {
  --tone-color: var(--np-blocked);
  --tone-tint: var(--np-blocked-tint);
}

.task-card[data-tone="collect"] {
  --tone-color: var(--np-collect);
  --tone-tint: var(--np-collect-tint);
}

.task-card-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.task-card-name {
  font-size: 13px;
  font-weight: 600;
  color: var(--np-ink);
}

.task-card-status {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  color: var(--tone-color);
  font-size: 11px;
  white-space: nowrap;
}

.task-card-status i {
  display: block;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--tone-color);
}

.task-card-main {
  display: flex;
  align-items: center;
  gap: 12px;
  margin-top: 10px;
}

.ring {
  position: relative;
  display: grid;
  width: 88px;
  height: 88px;
  flex: none;
  place-items: center;
  border-radius: 50%;
  background: conic-gradient(var(--tone-color) calc(var(--rate) * 1%), var(--np-track) 0);
}

.ring::after {
  position: absolute;
  inset: 8px;
  border-radius: 50%;
  background: var(--np-surface);
  content: "";
}

.ring-inner {
  position: relative;
  z-index: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  line-height: 1.12;
}

.ring-inner strong {
  font-family: var(--np-font-serif);
  font-size: 18px;
  font-weight: 600;
  color: var(--np-ink);
  white-space: nowrap;
}

.ring-inner span {
  margin-top: 3px;
  color: var(--np-ink-3);
  font-size: 9.5px;
  white-space: nowrap;
}

.task-card-side {
  display: flex;
  min-width: 0;
  flex-direction: column;
  gap: 2px;
}

.task-card-metric-label {
  color: var(--np-ink-3);
  font-size: 11px;
  line-height: 1.3;
}

.task-card-metric-value {
  font-family: var(--np-font-serif);
  font-size: 18px;
  font-weight: 600;
  line-height: 1.2;
}

.task-card-counts {
  display: flex;
  flex-wrap: wrap;
  gap: 4px;
  margin-top: 5px;
}

.count-chip {
  padding: 1px 5px;
  border-radius: var(--np-r-sm);
  background: var(--np-surface-2);
  color: var(--np-ink-3);
  font-size: 10.5px;
  line-height: 1.5;
  white-space: nowrap;
}

.count-chip b {
  color: var(--np-ink-2);
  font-weight: 600;
}

.count-chip[data-tone="fail"] {
  background: var(--np-fail-tint);
  color: var(--np-fail);
}

.count-chip[data-tone="blocked"],
.count-chip[data-tone="warn"] {
  background: var(--np-warn-tint);
  color: var(--np-warn);
}

.count-chip[data-tone="collect"] {
  background: var(--np-collect-tint);
  color: var(--np-collect);
}

.task-card.is-empty .ring {
  background: var(--np-track);
}

.quality-board.is-report {
  gap: 9px;
}

.is-report .quality-hero {
  gap: 10px;
  padding: 9px 12px;
  border-radius: var(--np-r-lg);
}

.is-report .hero-mark {
  width: 38px;
  height: 38px;
  font-size: 19px;
}

.is-report .hero-kicker {
  font-size: 9px;
}

.is-report .hero-copy h2 {
  font-size: 21px;
}

.is-report .hero-copy p {
  margin-top: 1px;
  font-size: 10.5px;
}

.is-report .hero-kpis {
  gap: 3px;
}

.is-report .hero-kpi {
  min-width: 54px;
  padding: 2px 7px;
}

.is-report .hero-kpi span {
  font-size: 9px;
}

.is-report .hero-kpi strong {
  font-size: 17px;
}

.is-report .task-cards {
  gap: 8px;
}

.is-report .task-card {
  padding: 7px 9px 8px;
}

.is-report .task-card-name {
  font-size: 11.5px;
}

.is-report .task-card-status {
  font-size: 9.5px;
}

.is-report .task-card-main {
  gap: 8px;
  margin-top: 4px;
}

.is-report .ring {
  width: 58px;
  height: 58px;
}

.is-report .ring::after {
  inset: 6px;
}

.is-report .ring-inner strong {
  font-size: 13px;
}

.is-report .ring-inner span {
  margin-top: 1px;
  font-size: 7.6px;
}

.is-report .task-card-metric-label {
  font-size: 9px;
}

.is-report .task-card-metric-value {
  font-size: 14px;
}

.is-report .task-card-counts {
  gap: 3px;
  margin-top: 2px;
}

.is-report .count-chip {
  padding: 0 4px;
  font-size: 9px;
}

@media (max-width: 1050px) {
  .quality-hero {
    grid-template-columns: auto minmax(0, 1fr);
  }

  .hero-kpis {
    grid-column: 1 / -1;
  }

  .task-cards {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}

@media (max-width: 620px) {
  .quality-hero {
    gap: 10px;
    padding: 13px 14px;
  }

  .hero-mark {
    width: 42px;
    height: 42px;
    font-size: 20px;
  }

  .hero-copy h2 {
    font-size: 21px;
  }

  .hero-kpi {
    flex: 1;
    min-width: 0;
    padding: 4px 8px;
  }

  .hero-kpi strong {
    font-size: 18px;
  }

  .task-cards {
    grid-template-columns: 1fr;
  }
}
</style>
