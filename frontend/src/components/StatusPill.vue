<script setup lang="ts">
defineProps<{
  tone: 'neutral' | 'accent' | 'ok' | 'warn' | 'fail' | 'blocked' | 'collect'
  label: string
}>()
</script>

<template>
  <span class="tag" :class="`tag--${tone}`"><span class="tag-mark" aria-hidden="true"></span>{{ label }}</span>
</template>
