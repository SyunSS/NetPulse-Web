<script setup lang="ts">
import { computed } from 'vue'
import StatusPill from './StatusPill.vue'
import type { TargetGroup, TargetGroupSummary } from './taskOutcome'
import type { Mode } from '@/types/contracts'
import { modeLabel } from '@/utils/labels'
import { maskTarget } from '@/utils/privacy'

const props = defineProps<{
  group: TargetGroup
  summary: TargetGroupSummary
  mode: Mode
  showTarget: boolean
  selectedItemIds: string[]
  busy: boolean
  expanded: boolean
}>()

const emit = defineEmits<{
  (event: 'toggle-expand'): void
  (event: 'toggle-group-select', itemIds: string[]): void
}>()

const displayTarget = computed(() => (props.showTarget ? props.group.target : maskTarget(props.group.target)))
const selectableIds = computed(() =>
  props.group.outcomes.filter((outcome) => outcome.selectable).map((outcome) => outcome.item.item_id),
)
const selectedCount = computed(
  () => selectableIds.value.filter((itemId) => props.selectedItemIds.includes(itemId)).length,
)
const allSelected = computed(
  () => selectableIds.value.length > 0 && selectedCount.value === selectableIds.value.length,
)
const someSelected = computed(() => selectedCount.value > 0 && !allSelected.value)
const platformText = computed(
  () => `${props.group.platform ?? '通用'} · ${modeLabel(props.mode)}模式 · ${props.group.outcomes.length} 次测试`,
)
const hasReason = computed(() => props.summary.rowReason !== '—' && props.summary.rowReason !== '')

function toggleGroupSelection(): void {
  if (props.busy || selectableIds.value.length === 0) return
  emit('toggle-group-select', selectableIds.value)
}
</script>

<template>
  <div class="target-row target-row--group" :class="{ 'is-expanded': expanded }" @click="emit('toggle-expand')">
    <div class="cell cell--check">
      <input
        type="checkbox"
        :checked="allSelected"
        :indeterminate.prop="someSelected"
        :disabled="busy || selectableIds.length === 0"
        :aria-label="`选择 ${displayTarget} 的全部可重试测试`"
        @click.stop
        @change="toggleGroupSelection"
      />
    </div>

    <div class="cell cell--target">
      <button
        class="target-expand"
        type="button"
        :aria-expanded="expanded"
        :aria-label="expanded ? `收起 ${displayTarget} 的每次结果` : `展开 ${displayTarget} 的每次结果`"
        @click.stop="emit('toggle-expand')"
      >
        <svg viewBox="0 0 12 12" aria-hidden="true">
          <path d="M4.2 2.4 9 6l-4.8 3.6" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" />
        </svg>
      </button>
      <button class="target-link" type="button" :aria-expanded="expanded" @click.stop="emit('toggle-expand')">
        {{ displayTarget }}
      </button>
      <span class="target-average-tag">平均值</span>
    </div>

    <div class="cell cell--platform">
      <span class="cell-label">平台 / 模式</span>
      <span>{{ platformText }}</span>
    </div>

    <div class="cell cell--result">
      <span class="cell-label">最近结果</span>
      <StatusPill :tone="summary.tone" :label="summary.label" />
      <span v-if="summary.latestCount < summary.totalCount" class="muted">
        {{ summary.latestCount }}/{{ summary.totalCount }} 次
      </span>
    </div>

    <div class="cell cell--key">
      <span class="cell-label">关键值</span>
      <template v-if="summary.keyValue">
        <span class="target-key-label">{{ summary.keyValue.label }}</span>
        <strong class="target-key-value">{{ summary.keyValue.value }}</strong>
        <span v-if="summary.keyValue.note" class="target-key-note">{{ summary.keyValue.note }}</span>
      </template>
      <span v-else class="muted">—</span>
    </div>

    <div class="cell cell--reason">
      <span class="cell-label">异常原因</span>
      <span v-if="hasReason" class="reason-text">{{ summary.rowReason }}</span>
      <span v-else class="muted">—</span>
    </div>

    <div class="cell cell--actions">
      <button class="btn btn--ghost btn--xs" type="button" :aria-expanded="expanded" @click.stop="emit('toggle-expand')">
        {{ expanded ? '收起' : `展开（${group.outcomes.length}）` }}
      </button>
    </div>
  </div>
</template>

<style scoped>
.target-row {
  display: grid;
  grid-template-columns: var(--target-cols);
  grid-template-areas: var(--target-areas);
  gap: 6px 12px;
  align-items: start;
  padding: 10px 14px;
  border-top: 1px solid var(--np-line);
  cursor: pointer;
}

.target-row:hover {
  background: var(--np-surface-2);
}

.target-row--group {
  background: var(--np-surface);
}

.cell {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px 8px;
  min-width: 0;
  font-size: 13.5px;
  line-height: 1.5;
  color: var(--np-ink-2);
}

.cell--check {
  grid-area: check;
  justify-content: center;
  padding-top: 2px;
}

.cell--check input {
  margin-top: 0;
}

.cell--target {
  grid-area: target;
  align-items: flex-start;
}

.cell--platform {
  grid-area: platform;
}

.cell--result {
  grid-area: result;
}

.cell--key {
  grid-area: key;
}

.cell--reason {
  grid-area: reason;
}

.cell--actions {
  grid-area: actions;
  justify-content: flex-end;
  align-self: center;
  gap: 6px;
}

.target-expand {
  display: inline-flex;
  flex: none;
  align-items: center;
  justify-content: center;
  width: 24px;
  height: 24px;
  padding: 0;
  border: 0;
  border-radius: 50%;
  background: transparent;
  color: var(--np-ink-3);
  cursor: pointer;
}

.target-expand:hover {
  background: var(--np-surface-3);
  color: var(--np-ink);
}

.target-expand:focus-visible {
  outline: 2px solid var(--np-focus);
  outline-offset: 1px;
}

.target-expand svg {
  width: 12px;
  height: 12px;
  transition: transform 180ms var(--np-ease-spring);
}

.target-row--group.is-expanded .target-expand svg {
  transform: rotate(90deg);
}

.target-link {
  padding: 0;
  border: 0;
  background: none;
  color: var(--np-ink);
  font: inherit;
  font-weight: 600;
  line-height: 1.45;
  text-align: left;
  overflow-wrap: anywhere;
  cursor: pointer;
}

.target-link:hover {
  color: var(--np-accent);
  text-decoration: underline;
}

.target-link:focus-visible {
  border-radius: var(--np-r-sm);
  outline: 2px solid var(--np-focus);
  outline-offset: 2px;
}

.target-average-tag {
  flex: none;
  padding: 0 5px;
  border: 1px solid var(--np-line);
  border-radius: var(--np-r-sm);
  color: var(--np-ink-3);
  font-size: 11.5px;
  line-height: 1.6;
}

.cell-label {
  display: none;
  color: var(--np-ink-3);
  font-size: 12px;
}

.target-key-label {
  color: var(--np-ink-3);
  font-size: 12px;
}

.target-key-value {
  color: var(--np-ink);
  font-size: 13.5px;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

.target-key-note {
  color: var(--np-ink-3);
  font-size: 11.5px;
}

.reason-text {
  overflow-wrap: anywhere;
}

@media (max-width: 1180px) {
  .target-row {
    padding: 12px 14px;
  }

  .cell-label {
    display: inline;
  }

  .cell--check {
    align-self: start;
    justify-content: flex-start;
    padding-top: 0;
  }

  .cell--target {
    align-items: center;
  }

  .cell--actions {
    justify-content: flex-start;
    align-self: start;
    margin-top: 2px;
  }
}
</style>
