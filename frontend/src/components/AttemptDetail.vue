<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from 'vue'
import DetailFold from './DetailFold.vue'
import StatusPill from './StatusPill.vue'
import type { Attempt, MetricDefinition, Sample } from '@/types/contracts'
import {
  ARTIFACT_KIND_LABELS,
  ARTIFACT_VISIBILITY_LABELS,
  ATTEMPT_KIND_LABELS,
  ATTEMPT_STATUS_LABELS,
  INVALID_REASON_LABELS,
  PLAYBACK_STATE_LABELS,
  SAMPLE_STATUS_LABELS,
  SOURCE_KIND_LABELS,
  TIMELINE_EVENT_LABELS,
  VALIDITY_LABELS,
  attemptStatusTone,
  playbackTone,
  reasonLabel,
} from '@/utils/labels'
import {
  durationBetween,
  formatDateTime,
  formatDateTimeShort,
  formatUnitValue,
} from '@/utils/format'
import { buildMissingGroups, humanizeMessage, sampleGroupTone, type MissingGroup } from './taskOutcome'

const props = defineProps<{
  attempt: Attempt
  definitions: Record<string, MetricDefinition>
  highlightSampleId?: string | null
  highlighted?: boolean
}>()

const activeTab = ref<'metrics' | 'evidence'>('metrics')

const groups = computed(() => buildMissingGroups(props.attempt.samples))
const observed = computed(() => props.attempt.samples.filter((sample) => sample.status === 'observed'))
const nonObservedCount = computed(() => props.attempt.samples.length - observed.value.length)
const highlightGroupKey = computed(() => {
  const sampleId = props.highlightSampleId
  if (!sampleId) return ''
  return groups.value.find((group) => group.samples.some((sample) => sample.sample_id === sampleId))?.key ?? ''
})

watch(
  () => props.highlightSampleId,
  (sampleId) => {
    if (!sampleId) return
    activeTab.value = 'metrics'
    void scrollToHighlight(sampleId)
  },
)

onMounted(() => {
  if (props.highlightSampleId) void scrollToHighlight(props.highlightSampleId)
})

async function scrollToHighlight(sampleId: string): Promise<void> {
  await nextTick()
  const element = document.querySelector<HTMLElement>(`.drawer [data-sample-id="${sampleId}"]`)
  if (element) element.scrollIntoView({ block: 'center' })
}

function metricLabel(sample: Sample): string {
  return props.definitions[sample.metric_id]?.label ?? sample.metric_id
}

function sampleValue(sample: Sample): string {
  if (sample.status !== 'observed') return '—'
  return formatUnitValue(sample.value, sample.unit, sample.precision_digits)
}

function sampleSource(sample: Sample): string {
  const version = sample.source.version ? ` ${sample.source.version}` : ''
  return `${sample.source.name}${version} · ${SOURCE_KIND_LABELS[sample.source.kind]}`
}

function sampleReason(sample: Sample): string {
  if (sample.status === 'observed') return ''
  return humanizeMessage(sample.reason.message) || reasonLabel(sample.reason.code)
}

function sampleExtraReason(sample: Sample, group: MissingGroup): string {
  const text = sampleReason(sample)
  if (!text) return ''
  if (text === group.message || text === group.reasonText) return ''
  return text
}

function eventKind(kind: string): string {
  return (TIMELINE_EVENT_LABELS as Record<string, string>)[kind] ?? kind
}

function visibilityLabel(visibility: string): string {
  return ARTIFACT_VISIBILITY_LABELS[visibility] ?? visibility
}

function artifactKind(kind: string): string {
  return ARTIFACT_KIND_LABELS[kind] ?? kind
}

function bytesText(value: number | null): string {
  if (value === null) return '—'
  return formatUnitValue(value, 'byte', 0)
}

function duration(value: number | null): string {
  if (value === null) return '—'
  return `${value.toLocaleString('zh-CN')} ms`
}

const artifactEmptyReason = computed(() => {
  const attempt = props.attempt
  if (attempt.status === 'running') return '执行仍在进行，产物尚未写入。'
  if (attempt.status === 'cancelled') return '执行被取消，没有生成产物。'
  const authBlocked = attempt.samples.some((sample) => {
    if (sample.status === 'observed') return false
    const code: string = sample.reason.code
    return sample.status === 'blocked' && ['auth_required', 'login_required', 'captcha', 'verification_required'].includes(code)
  })
  if (authBlocked) return '页面在登录或验证提示处停止，没有生成产物。'
  if (attempt.error) {
    const message = humanizeMessage(attempt.error.message)
    return message ? `采集在记录产物前结束：${message}。` : '采集在记录产物前结束。'
  }
  return '本次执行没有产物。'
})

const timelineEmptyReason = computed(() => {
  if (props.attempt.status === 'running') return '执行仍在进行，时间线记录尚未写入。'
  if (props.attempt.status === 'cancelled') return '执行被取消，没有记录时间线事件。'
  return '本次执行没有记录时间线事件。'
})
</script>

<template>
  <section class="attempt" :class="{ 'is-highlighted': highlighted }" :aria-label="`第 ${attempt.sequence} 次执行`">
    <header class="attempt-head">
      <div class="attempt-title">
        <strong>第 {{ attempt.sequence }} 次执行</strong>
        <span class="muted">{{ ATTEMPT_KIND_LABELS[attempt.kind] ?? attempt.kind }}</span>
        <span v-if="attempt.retry_of_attempt_id" class="muted">重试自 <span class="mono">{{ attempt.retry_of_attempt_id }}</span></span>
      </div>
      <div class="attempt-tags">
        <StatusPill :tone="attemptStatusTone(attempt.status)" :label="ATTEMPT_STATUS_LABELS[attempt.status]" />
        <span v-if="attempt.validity === 'invalid'" class="tag tag--warn">
          <span class="tag-mark" aria-hidden="true"></span>{{ VALIDITY_LABELS[attempt.validity] }}
        </span>
      </div>

      <dl class="fact-grid">
        <div class="fact"><dt>开始</dt><dd>{{ formatDateTime(attempt.started_at) }}</dd></div>
        <div class="fact"><dt>结束</dt><dd>{{ attempt.finished_at ? formatDateTime(attempt.finished_at) : '—' }}</dd></div>
        <div class="fact"><dt>耗时</dt><dd>{{ durationBetween(attempt.started_at, attempt.finished_at) }}</dd></div>
        <div class="fact"><dt>样本</dt><dd>{{ attempt.samples.length }}（已测得 {{ observed.length }}）</dd></div>
      </dl>

      <p v-if="attempt.invalid_reasons.length > 0" class="attempt-note">
        无效原因：{{ attempt.invalid_reasons.map((reason) => INVALID_REASON_LABELS[reason] ?? reason).join('、') }}
      </p>

      <div v-if="attempt.playback" class="playback-line">
        <StatusPill :tone="playbackTone(attempt.playback.state)" :label="PLAYBACK_STATE_LABELS[attempt.playback.state]" />
        <span>起播成功：{{ attempt.playback.play_success ? '是' : '否' }}</span>
        <span>播放结束：{{ attempt.playback.ended ? '是' : '否' }}</span>
        <span>取消：{{ attempt.playback.canceled ? '是' : '否' }}</span>
        <span>起播依据：{{ attempt.playback.startup_evidence ?? '—' }}</span>
      </div>

      <p v-if="attempt.error" class="attempt-note attempt-note--error" role="alert">
        执行错误：{{ humanizeMessage(attempt.error.message) || attempt.error.message }}
        <span class="mono">（{{ attempt.error.code }}）</span>
      </p>
    </header>

    <div class="attempt-tabs" role="tablist" aria-label="执行详情">
      <button
        type="button"
        role="tab"
        class="attempt-tab"
        :class="{ 'is-active': activeTab === 'metrics' }"
        :aria-selected="activeTab === 'metrics'"
        @click="activeTab = 'metrics'"
      >
        指标与原因
        <span class="tab-count">{{ observed.length }} / {{ attempt.samples.length }}</span>
      </button>
      <button
        type="button"
        role="tab"
        class="attempt-tab"
        :class="{ 'is-active': activeTab === 'evidence' }"
        :aria-selected="activeTab === 'evidence'"
        @click="activeTab = 'evidence'"
      >
        证据
        <span class="tab-count">产物 {{ attempt.artifacts.length }} · 时间线 {{ attempt.events.length }}</span>
      </button>
    </div>

    <div v-if="activeTab === 'metrics'" class="attempt-panel" role="tabpanel" aria-label="指标与原因">
      <section v-if="groups.length > 0" class="attempt-section">
        <h4>缺失指标（{{ nonObservedCount }}）</h4>
        <ul class="group-list">
          <li v-for="group in groups" :key="group.key">
            <DetailFold :open="group.key === highlightGroupKey">
              <template #summary>
                <StatusPill :tone="sampleGroupTone(group.status)" :label="SAMPLE_STATUS_LABELS[group.status]" />
                <strong>{{ group.summary }}</strong>
              </template>
              <p class="group-detail">
                {{ group.detail }}<template v-if="group.message"> 原因说明：{{ group.message }}。</template>
              </p>
              <ul class="group-samples">
                <li
                  v-for="sample in group.samples"
                  :key="sample.sample_id"
                  :data-sample-id="sample.sample_id"
                  :class="{ 'is-highlighted': highlightSampleId === sample.sample_id }"
                >
                  <span class="sample-name">{{ metricLabel(sample) }}</span>
                  <span class="sample-id mono">{{ sample.metric_id }}</span>
                  <span v-if="sampleExtraReason(sample, group)" class="sample-message">{{ sampleExtraReason(sample, group) }}</span>
                </li>
              </ul>
            </DetailFold>
          </li>
        </ul>
      </section>

      <section class="attempt-section">
        <h4>已测得指标（{{ observed.length }}）</h4>
        <p v-if="observed.length === 0" class="empty-note">本次执行没有已测得的指标。</p>
        <ul v-else class="metric-list">
          <li
            v-for="sample in observed"
            :key="sample.sample_id"
            :data-sample-id="sample.sample_id"
            :class="{ 'is-highlighted': highlightSampleId === sample.sample_id }"
          >
            <div class="metric-row">
              <span class="metric-name">{{ metricLabel(sample) }}</span>
              <span class="metric-value">{{ sampleValue(sample) }}</span>
            </div>
            <div class="metric-meta">
              <span class="mono">{{ sample.metric_id }}</span>
              <span>{{ sampleSource(sample) }}</span>
              <span>{{ formatDateTimeShort(sample.observed_window.started_at) }} → {{ formatDateTimeShort(sample.observed_window.ended_at) }}</span>
            </div>
          </li>
        </ul>
      </section>
    </div>

    <div v-else class="attempt-panel" role="tabpanel" aria-label="证据">
      <section class="attempt-section">
        <h4>产物（{{ attempt.artifacts.length }}）</h4>
        <p v-if="attempt.artifacts.length === 0" class="empty-note">{{ artifactEmptyReason }}</p>
        <ul v-else class="artifact-list">
          <li v-for="artifact in attempt.artifacts" :key="artifact.artifact_id">
            <DetailFold>
              <template #summary>
                <strong>{{ artifactKind(artifact.kind) }}</strong>
                <span class="tag" :class="artifact.visibility === 'restricted' ? 'tag--blocked' : 'tag--neutral'">
                  <span class="tag-mark" aria-hidden="true"></span>{{ visibilityLabel(artifact.visibility) }}
                </span>
                <span class="muted">{{ formatDateTimeShort(artifact.created_at) }}</span>
                <span v-if="artifact.requests && artifact.requests.length > 0" class="muted">{{ artifact.requests.length }} 条请求</span>
              </template>

              <dl class="fact-grid fact-grid--artifact">
                <div class="fact"><dt>创建时间</dt><dd>{{ formatDateTime(artifact.created_at) }}</dd></div>
                <div class="fact">
                  <dt>捕获窗口</dt>
                  <dd>{{ formatDateTimeShort(artifact.captured_window.started_at) }} → {{ formatDateTimeShort(artifact.captured_window.ended_at) }}</dd>
                </div>
                <div class="fact"><dt>媒体类型</dt><dd>{{ artifact.media_type ?? '—' }}</dd></div>
                <div class="fact"><dt>大小</dt><dd>{{ bytesText(artifact.size_bytes) }}</dd></div>
                <div v-if="artifact.sha256" class="fact fact--wide"><dt>SHA-256</dt><dd class="mono">{{ artifact.sha256 }}</dd></div>
                <div v-if="artifact.visibility === 'user'" class="fact fact--wide">
                  <dt>存储键</dt><dd class="mono">{{ artifact.storage_key ?? '—' }}</dd>
                </div>
              </dl>
              <p v-if="artifact.visibility === 'restricted'" class="field-help">受限产物仅显示元数据，不展示存储键与完整日志。</p>

              <DetailFold v-if="artifact.requests && artifact.requests.length > 0" dense>
                <template #summary>请求明细（{{ artifact.requests.length }} 条）</template>
                <ul class="request-list">
                  <li v-for="request in artifact.requests" :key="request.request_id">
                    <div class="request-id mono">{{ request.request_id }}</div>
                    <div class="request-meta">
                      <span>状态码 <strong>{{ request.status ?? '—' }}</strong></span>
                      <span>字节 <strong>{{ bytesText(request.bytes) }}</strong></span>
                      <span>耗时 <strong>{{ duration(request.duration_ms) }}</strong></span>
                      <span>类型 <strong>{{ request.resource_type }}</strong></span>
                    </div>
                  </li>
                </ul>
              </DetailFold>
              <p v-else class="field-help">该产物没有附带请求摘要。</p>
            </DetailFold>
          </li>
        </ul>
      </section>

      <section class="attempt-section">
        <h4>时间线（{{ attempt.events.length }}）</h4>
        <p v-if="attempt.events.length === 0" class="empty-note">{{ timelineEmptyReason }}</p>
        <DetailFold v-else dense>
          <template #summary>时间线事件（{{ attempt.events.length }}）</template>
          <ol class="event-list">
            <li v-for="(event, index) in attempt.events" :key="`${event.at_ms}-${index}`">
              <div class="event-head">
                <span class="event-time mono">+{{ (event.at_ms / 1000).toFixed(2) }} s</span>
                <strong>{{ eventKind(event.kind) }}</strong>
                <span class="muted">{{ event.source.name }}{{ event.source.version ? ` ${event.source.version}` : '' }}</span>
              </div>
              <p v-if="event.metric_ids.length > 0" class="event-meta">关联指标 {{ event.metric_ids.length }} 项</p>
              <DetailFold v-if="event.detail" dense>
                <template #summary>事件详情</template>
                <p class="event-detail mono">{{ event.detail }}</p>
                <p v-if="event.metric_ids.length > 0" class="field-help">{{ event.metric_ids.join('、') }}</p>
              </DetailFold>
              <p v-else-if="event.metric_ids.length > 0" class="field-help">{{ event.metric_ids.join('、') }}</p>
            </li>
          </ol>
        </DetailFold>
      </section>
    </div>

    <p class="attempt-id">执行标识 <span class="mono">{{ attempt.attempt_id }}</span></p>
  </section>
</template>

<style scoped>
.attempt {
  padding: 14px 0 4px;
}

.attempt.is-highlighted {
  margin: 0 -8px;
  padding: 14px 8px 4px;
  border-radius: var(--np-r-md);
  outline: 2px solid var(--np-accent);
  background: var(--np-accent-tint);
}

.attempt-head {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.attempt-title {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px 10px;
  font-size: 14px;
  line-height: 1.5;
}

.attempt-tags {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px 8px;
}

.fact-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(150px, 1fr));
  gap: 4px 14px;
  margin: 2px 0 0;
}

.fact {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 4px 6px;
  min-width: 0;
  font-size: 12.5px;
  line-height: 1.55;
}

.fact--wide {
  grid-column: 1 / -1;
}

.fact dt {
  color: var(--np-ink-3);
}

.fact dd {
  margin: 0;
  color: var(--np-ink-2);
  overflow-wrap: anywhere;
}

.fact-grid--artifact {
  grid-template-columns: repeat(auto-fit, minmax(160px, 1fr));
}

.attempt-note {
  margin: 2px 0 0;
  padding: 7px 10px;
  border-radius: var(--np-r-md);
  background: var(--np-warn-tint);
  color: var(--np-ink-2);
  font-size: 12.5px;
  line-height: 1.55;
}

.attempt-note--error {
  background: var(--np-fail-tint);
}

.playback-line {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px 10px;
  padding: 7px 10px;
  border-radius: var(--np-r-md);
  background: var(--np-surface-2);
  font-size: 12.5px;
  line-height: 1.55;
  color: var(--np-ink-2);
}

.attempt-tabs {
  display: flex;
  flex-wrap: wrap;
  gap: 2px;
  margin-top: 14px;
  border-bottom: 1px solid var(--np-line);
}

.attempt-tab {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 8px 10px;
  border: 0;
  border-bottom: 2px solid transparent;
  background: transparent;
  color: var(--np-ink-2);
  font-size: 13.5px;
  font-weight: 600;
  line-height: 1.45;
  cursor: pointer;
}

.attempt-tab:hover {
  color: var(--np-ink);
}

.attempt-tab.is-active {
  border-bottom-color: var(--np-accent);
  color: var(--np-accent);
}

.attempt-tab:focus-visible {
  border-radius: var(--np-r-sm);
  outline: 2px solid var(--np-focus);
  outline-offset: -2px;
}

.tab-count {
  padding: 0 5px;
  border-radius: var(--np-r-sm);
  background: var(--np-surface-2);
  color: var(--np-ink-3);
  font-size: 11.5px;
  font-weight: 500;
  line-height: 1.6;
}

.attempt-panel {
  padding-top: 4px;
}

.attempt-section {
  margin-top: 14px;
}

.attempt-section h4 {
  margin-bottom: 8px;
  font-size: 13.5px;
  font-weight: 600;
  line-height: 1.45;
  color: var(--np-ink);
}

.empty-note {
  padding: 10px 12px;
  border: 1px dashed var(--np-line);
  border-radius: var(--np-r-md);
  color: var(--np-ink-3);
  font-size: 13px;
  line-height: 1.6;
}

.group-list,
.artifact-list {
  display: flex;
  flex-direction: column;
}

.group-list > li,
.artifact-list > li {
  border-top: 1px solid var(--np-line);
}

.group-list > li:first-child,
.artifact-list > li:first-child {
  border-top: 0;
}

.group-detail {
  margin: 0 0 8px;
  color: var(--np-ink-2);
  font-size: 13px;
  line-height: 1.6;
}

.group-samples {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.group-samples li {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 4px 8px;
  padding: 5px 8px;
  border-radius: var(--np-r-sm);
  background: var(--np-surface-2);
  font-size: 12.5px;
  line-height: 1.5;
}

.group-samples li.is-highlighted,
.metric-list li.is-highlighted {
  outline: 2px solid var(--np-accent);
  background: var(--np-accent-tint);
}

.sample-name {
  color: var(--np-ink);
  font-weight: 600;
}

.sample-id {
  color: var(--np-ink-3);
}

.sample-message {
  color: var(--np-ink-2);
}

.metric-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.metric-list li {
  padding: 8px 10px;
  border: 1px solid var(--np-line);
  border-radius: var(--np-r-md);
  background: var(--np-surface);
}

.metric-row {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  justify-content: space-between;
  gap: 4px 12px;
}

.metric-name {
  min-width: 0;
  color: var(--np-ink);
  font-size: 13.5px;
  font-weight: 600;
  line-height: 1.5;
  overflow-wrap: anywhere;
}

.metric-value {
  flex: none;
  color: var(--np-ink);
  font-size: 14px;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
}

.metric-meta {
  display: flex;
  flex-wrap: wrap;
  gap: 2px 10px;
  margin-top: 3px;
  color: var(--np-ink-3);
  font-size: 11.5px;
  line-height: 1.5;
}

.request-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.request-list li {
  padding: 7px 9px;
  border-radius: var(--np-r-sm);
  background: var(--np-surface-2);
  font-size: 12px;
  line-height: 1.5;
}

.request-id {
  color: var(--np-ink-2);
  overflow-wrap: anywhere;
}

.request-meta {
  display: flex;
  flex-wrap: wrap;
  gap: 2px 12px;
  margin-top: 3px;
  color: var(--np-ink-3);
}

.request-meta strong {
  color: var(--np-ink-2);
  font-weight: 600;
}

.event-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.event-list > li {
  padding: 8px 10px;
  border-radius: var(--np-r-md);
  background: var(--np-surface-2);
}

.event-head {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 4px 8px;
  font-size: 12.5px;
  line-height: 1.5;
}

.event-time {
  color: var(--np-ink-3);
}

.event-meta {
  margin: 2px 0 0;
  color: var(--np-ink-3);
  font-size: 11.5px;
  line-height: 1.5;
}

.event-detail {
  margin: 0 0 6px;
  padding: 8px 10px;
  border-radius: var(--np-r-sm);
  background: var(--np-surface);
  color: var(--np-ink-2);
  overflow-wrap: anywhere;
}

.attempt-id {
  margin: 14px 0 0;
  color: var(--np-ink-3);
  font-size: 11.5px;
  line-height: 1.5;
  overflow-wrap: anywhere;
}
</style>
