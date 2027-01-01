<script setup lang="ts">
import { computed } from 'vue'
import AttemptDetail from './AttemptDetail.vue'
import DetailFold from './DetailFold.vue'
import StatusPill from './StatusPill.vue'
import { retryBudgetNote, type TargetOutcome } from './taskOutcome'
import type { MetricDefinition, Mode } from '@/types/contracts'
import {
  ATTEMPT_KIND_LABELS,
  ATTEMPT_STATUS_LABELS,
  attemptStatusTone,
  modeLabel,
} from '@/utils/labels'
import { formatDateTime } from '@/utils/format'

const props = defineProps<{
  outcome: TargetOutcome
  definitions: Record<string, MetricDefinition>
  displayTarget: string
  mode: Mode
  maxAttempts: number
  busy: boolean
  loginSaved: boolean
  highlightAttemptId?: string
  highlightSampleId?: string | null
}>()

const emit = defineEmits<{
  (event: 'retry', itemId: string): void
  (event: 'login', itemId: string): void
  (event: 'retest', itemId: string): void
}>()

const itemId = computed(() => props.outcome.item.item_id)
const historyHasHighlight = computed(() =>
  props.outcome.oldAttempts.some((attempt) => attempt.attempt_id === props.highlightAttemptId),
)
const latestAttempt = computed(() => props.outcome.latest)
const showLatest = computed(() => latestAttempt.value !== null)
const completedSuccessfully = computed(() => props.outcome.retryExhausted && !props.outcome.needsAttention)
const retestLabel = computed(() => (completedSuccessfully.value ? '再次测量' : '新建复测任务'))
</script>

<template>
  <div class="target-detail">
    <p class="detail-target">{{ displayTarget }}</p>
    <div class="detail-status">
      <StatusPill :tone="outcome.tone" :label="outcome.label" />
      <span class="muted">
        {{ outcome.item.platform ? `平台 ${outcome.item.platform} · ` : '通用 · ' }}{{ modeLabel(mode) }}模式
        <template v-if="outcome.latestSequence !== null"> · 第 {{ outcome.latestSequence }} 次执行</template>
      </span>
    </div>

    <p class="detail-summary">{{ outcome.summary }}</p>
    <p v-if="outcome.nextStep" class="detail-next">
      <span class="next-label">下一步</span>{{ outcome.nextStep }}
    </p>
    <p v-if="outcome.retryExhausted" :class="completedSuccessfully ? 'reuse-note' : 'quota-note'" role="note">
      {{ retryBudgetNote(maxAttempts, completedSuccessfully) }}
    </p>

    <div v-if="outcome.needsLogin || outcome.selectable || outcome.retryExhausted" class="detail-actions">
      <button
        v-if="outcome.needsLogin"
        class="btn btn--primary btn--sm"
        type="button"
        :disabled="busy"
        @click="emit('login', itemId)"
      >
        打开登录浏览器
      </button>
      <button
        v-if="outcome.selectable && !outcome.retryExhausted"
        class="btn btn--secondary btn--sm"
        type="button"
        :disabled="busy"
        @click="emit('retry', itemId)"
      >
        {{ busy ? '处理中…' : '重试这个目标' }}
      </button>
        <button
          v-if="outcome.retryExhausted"
          class="btn btn--sm"
          :class="outcome.needsLogin || completedSuccessfully ? 'btn--secondary' : 'btn--primary'"
          type="button"
          :disabled="busy"
          @click="emit('retest', itemId)"
        >
          {{ busy ? '处理中…' : retestLabel }}
        </button>
    </div>

    <div v-if="loginSaved && outcome.retryExhausted" class="saved-notice" role="status">
      <p><strong>登录状态已保存</strong>，可新建复测任务继续验证。</p>
      <div class="row">
        <button
          class="btn btn--primary btn--sm"
          type="button"
          :disabled="busy"
          @click="emit('retest', itemId)"
        >
          {{ busy ? '处理中…' : retestLabel }}
        </button>
      </div>
    </div>
    <div v-else-if="loginSaved" class="saved-notice" role="status">
      <p><strong>登录状态已保存</strong>，可重试这个目标。</p>
      <div class="row">
        <button
          class="btn btn--primary btn--sm"
          type="button"
          :disabled="busy"
          @click="emit('retry', itemId)"
        >
          {{ busy ? '处理中…' : '重试这个目标' }}
        </button>
      </div>
    </div>

    <p v-if="!showLatest" class="inline-note detail-empty" data-tone="warn">
      该测试目标还没有执行记录，可能仍在排队或尚未开始。
    </p>
    <AttemptDetail
      v-else-if="latestAttempt"
      :attempt="latestAttempt"
      :definitions="definitions"
      :highlighted="latestAttempt.attempt_id === highlightAttemptId"
      :highlight-sample-id="highlightSampleId ?? null"
    />

    <section v-if="outcome.oldAttempts.length > 0" class="history" aria-label="历史执行记录">
      <DetailFold :open="historyHasHighlight">
        <template #summary>
          <span class="fold-title">历史执行（{{ outcome.oldAttempts.length }} 次）</span>
        </template>
        <ul class="history-list">
          <li v-for="attempt in outcome.oldAttempts" :key="attempt.attempt_id">
            <DetailFold :open="attempt.attempt_id === highlightAttemptId">
              <template #summary>
                <StatusPill :tone="attemptStatusTone(attempt.status)" :label="ATTEMPT_STATUS_LABELS[attempt.status]" />
                <span>第 {{ attempt.sequence }} 次执行</span>
                <span class="muted">{{ ATTEMPT_KIND_LABELS[attempt.kind] ?? attempt.kind }}</span>
                <span class="muted">{{ formatDateTime(attempt.started_at) }}</span>
              </template>
              <AttemptDetail
                :attempt="attempt"
                :definitions="definitions"
                :highlighted="attempt.attempt_id === highlightAttemptId"
                :highlight-sample-id="highlightSampleId ?? null"
              />
            </DetailFold>
          </li>
        </ul>
      </DetailFold>
    </section>
  </div>
</template>

<style scoped>
.target-detail {
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.detail-target {
  margin: 0;
  color: var(--np-ink-3);
  font-size: 12.5px;
  line-height: 1.5;
  overflow-wrap: anywhere;
}

.detail-status {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px 10px;
  font-size: 12.5px;
  line-height: 1.5;
}

.detail-summary {
  margin: 0;
  color: var(--np-ink);
  font-size: 14.5px;
  line-height: 1.65;
}

.detail-next {
  margin: 0;
  color: var(--np-ink-2);
  font-size: 13.5px;
  line-height: 1.65;
}

.next-label {
  display: inline-block;
  margin-right: 6px;
  padding: 1px 6px;
  border-radius: var(--np-r-sm);
  background: var(--np-surface-2);
  color: var(--np-ink-3);
  font-size: 11.5px;
  font-weight: 600;
}

.quota-note {
  margin: 0;
  padding: 8px 10px;
  border: 1px solid var(--np-warn);
  border-radius: var(--np-r-md);
  background: var(--np-warn-tint);
  color: var(--np-ink);
  font-size: 13px;
  line-height: 1.55;
}

.reuse-note {
  margin: 0;
  font-size: 13px;
  line-height: 1.55;
  color: var(--np-ink-3);
}

.detail-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}

.saved-notice {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 8px 12px;
  padding: 10px 12px;
  border: 1px solid var(--np-ok);
  border-radius: var(--np-r-md);
  background: var(--np-ok-tint);
}

.saved-notice p {
  margin: 0;
  color: var(--np-ink);
  font-size: 13.5px;
  line-height: 1.5;
}

.saved-notice strong {
  color: var(--np-ok);
}

.detail-empty {
  margin: 0;
}

.history {
  margin-top: 4px;
  border-top: 1px solid var(--np-line);
}

.history-list {
  display: flex;
  flex-direction: column;
}

.history-list > li {
  padding-left: 8px;
  border-left: 2px solid var(--np-line);
}

.fold-title {
  font-size: 13.5px;
}
</style>
