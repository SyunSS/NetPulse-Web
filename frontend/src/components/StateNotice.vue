<script setup lang="ts">
withDefaults(defineProps<{
  kind?: 'loading' | 'empty' | 'error' | 'missing' | 'info'
  title?: string
  message?: string
  detail?: string
  compact?: boolean
}>(), {
  kind: 'info',
  compact: false,
})
</script>

<template>
  <div v-if="kind === 'loading'" class="state-loading" :class="{ 'is-compact': compact }" role="status" aria-live="polite">
    <template v-if="compact">
      <span class="spinner" aria-hidden="true"></span>
      <span>{{ title || '正在读取数据' }}</span>
    </template>
    <template v-else>
      <div class="skeleton-card" aria-hidden="true">
        <span class="skeleton-line skeleton-line--title"></span>
        <span class="skeleton-line"></span>
        <span class="skeleton-line skeleton-line--short"></span>
      </div>
      <p class="skeleton-caption">{{ title || '正在读取数据' }}</p>
    </template>
  </div>
  <section v-else class="state-panel" :data-kind="kind" :role="kind === 'error' || kind === 'missing' ? 'alert' : 'status'">
    <h2 v-if="title">{{ title }}</h2>
    <p v-if="message">{{ message }}</p>
    <details v-if="detail" class="error-detail">
      <summary>技术信息</summary>
      <p class="mono muted">{{ detail }}</p>
    </details>
    <slot />
  </section>
</template>

<style scoped>
.error-detail {
  margin-top: 6px;
  font-size: 13px;
  line-height: 1.5;
  color: var(--np-ink-3);
}

.error-detail summary {
  cursor: pointer;
}

.error-detail p {
  margin-top: 6px;
  font-size: 12px;
  word-break: break-all;
}

.state-loading.is-compact {
  flex-direction: row;
  align-items: center;
  padding: 8px 0;
}

.state-loading .skeleton-caption {
  margin-top: 2px;
}
</style>
