<script setup lang="ts">
import { ref, watch } from 'vue'

const props = withDefaults(defineProps<{
  open?: boolean
  dense?: boolean
}>(), {
  open: false,
  dense: false,
})

const emit = defineEmits<{ (event: 'update:open', value: boolean): void }>()

const internalOpen = ref(props.open)

watch(
  () => props.open,
  (value) => {
    internalOpen.value = value
  },
)

function onToggle(event: Event): void {
  const target = event.target
  if (!(target instanceof HTMLDetailsElement)) return
  internalOpen.value = target.open
  emit('update:open', target.open)
}
</script>

<template>
  <details
    class="details fold"
    :class="{ 'fold--dense': dense }"
    :open="internalOpen"
    @toggle="onToggle"
  >
    <summary>
      <span class="fold-summary"><slot name="summary" /></span>
    </summary>
    <div v-if="internalOpen" class="details-body fold-body">
      <slot />
    </div>
  </details>
</template>

<style scoped>
.fold.details > summary {
  padding: 10px 0;
  font-size: 14px;
}

.fold--dense.details > summary {
  padding: 7px 0;
  font-size: 13px;
  font-weight: 500;
}

.fold-summary {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px 8px;
  min-width: 0;
  line-height: 1.5;
}

.fold.details > .details-body {
  padding-bottom: 12px;
}

.fold--dense.details > .details-body {
  padding-bottom: 8px;
}
</style>
