<script setup lang="ts">
import { computed } from 'vue'
import StatusPill from './StatusPill.vue'
import type { TargetOutcome } from './taskOutcome'
import type { Mode } from '@/types/contracts'
import { modeLabel } from '@/utils/labels'
import { maskTarget } from '@/utils/privacy'

const props = defineProps<{
  outcome: TargetOutcome
  mode: Mode
  showTarget: boolean
  checked: boolean
  active: boolean
  busy: boolean
  repeatLabel?: string
}>()

const emit = defineEmits<{
  (event: 'toggle-select', itemId: string): void
  (event: 'open', itemId: string): void
  (event: 'login', itemId: string): void
  (event: 'retest', itemId: string): void
}>()

const displayTarget = computed(() => (props.showTarget ? props.outcome.item.target : maskTarget(props.outcome.item.target)))
const platformText = computed(() => `${props.outcome.item.platform ?? '通用'} · ${modeLabel(props.mode)}模式`)
const itemId = computed(() => props.outcome.item.item_id)
const hasReason = computed(() => props.outcome.rowReason !== '—' && props.outcome.rowReason !== '')
const checkboxLabel = computed(() => {
  if (!props.outcome.selectable) return `${displayTarget.value} 当前不可选择`
  if (props.outcome.retryExhausted) return `选择 ${displayTarget.value} 用于新建复测任务`
  return `选择 ${displayTarget.value} 用于重试`
})
</script>

<template>
  <li
    class="target-row"
    :class="{ 'is-active': active }"
    :aria-current="active ? 'true' : undefined"
    @click="emit('open', itemId)"
  >
    <div class="cell cell--check">
      <input
        type="checkbox"
        :checked="checked"
        :disabled="!outcome.selectable"
        :aria-label="checkboxLabel"
        @click.stop
        @change="emit('toggle-select', itemId)"
      />
    </div>

    <div class="cell cell--target">
      <button
        class="target-link"
        type="button"
        :aria-label="`查看 ${displayTarget} 的详情`"
        :aria-expanded="active"
        @click.stop="emit('open', itemId)"
      >
        {{ displayTarget }}
      </button>
      <span v-if="repeatLabel" class="repeat-tag">{{ repeatLabel }}</span>
    </div>

    <div class="cell cell--platform">
      <span class="cell-label">平台 / 模式</span>
      <span>{{ platformText }}</span>
    </div>

    <div class="cell cell--result">
      <span class="cell-label">最近结果</span>
      <StatusPill :tone="outcome.tone" :label="outcome.label" />
    </div>

    <div class="cell cell--key">
      <span class="cell-label">关键值</span>
      <template v-if="outcome.keyValue">
        <span class="target-key-label">{{ outcome.keyValue.label }}</span>
        <strong class="target-key-value">{{ outcome.keyValue.value }}</strong>
      </template>
      <span v-else class="muted">—</span>
    </div>

    <div class="cell cell--reason">
      <span class="cell-label">异常原因</span>
      <span v-if="hasReason" class="reason-text">{{ outcome.rowReason }}</span>
      <span v-else class="muted">—</span>
      <span v-if="outcome.retryExhausted && outcome.needsAttention" class="quota-flag">达到执行上限</span>
    </div>

    <div class="cell cell--actions">
      <span v-if="active" class="viewing-note">正在查看</span>
      <button
        class="btn btn--ghost btn--xs"
        type="button"
        :aria-label="`查看 ${displayTarget} 的详情`"
        :aria-expanded="active"
        @click.stop="emit('open', itemId)"
      >
        查看
      </button>
      <button
        v-if="outcome.needsLogin"
        class="btn btn--secondary btn--xs"
        type="button"
        :disabled="busy"
        :aria-label="`打开登录浏览器：${displayTarget}`"
        @click.stop="emit('login', itemId)"
      >
        打开登录浏览器
      </button>
      <button
        v-if="outcome.retryExhausted"
        class="btn btn--secondary btn--xs"
        type="button"
        :disabled="busy"
        :aria-label="outcome.needsAttention ? `新建 ${displayTarget} 的复测任务` : `再次测量 ${displayTarget}`"
        @click.stop="emit('retest', itemId)"
      >
        {{ outcome.needsAttention ? '新建复测任务' : '再次测量' }}
      </button>
    </div>
  </li>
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

.target-row.is-active {
  background: var(--np-accent-tint);
  box-shadow: inset 3px 0 0 var(--np-accent);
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

.repeat-tag {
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

.reason-text {
  overflow-wrap: anywhere;
}

.quota-flag {
  flex: none;
  padding: 0 5px;
  border: 1px solid var(--np-line);
  border-radius: var(--np-r-sm);
  background: var(--np-warn-tint);
  color: var(--np-warn);
  font-size: 11.5px;
  line-height: 1.6;
}

.viewing-note {
  flex: none;
  padding: 0 5px;
  border: 1px solid var(--np-line);
  border-radius: var(--np-r-sm);
  color: var(--np-ink-3);
  font-size: 11.5px;
  line-height: 1.6;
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
