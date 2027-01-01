<script setup lang="ts">
import { nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { AnimatePresence, motion } from 'motion-v'
import { fadeFast, resolveMotionElement, springDrawer } from '@/utils/motion'

const props = defineProps<{
  open: boolean
  kicker?: string
  title: string
}>()

const emit = defineEmits<{ (event: 'close'): void }>()

const drawerRef = ref<HTMLElement | null>(null)
function setDrawerRef(value: unknown): void {
  drawerRef.value = resolveMotionElement(value)
}
const closeRef = ref<HTMLButtonElement | null>(null)
let previousFocus: HTMLElement | null = null

function restoreBody(): void {
  document.body.style.overflow = ''
  if (previousFocus && previousFocus.isConnected) previousFocus.focus()
  previousFocus = null
}

watch(
  () => props.open,
  async (open) => {
    if (open) {
      previousFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null
      document.body.style.overflow = 'hidden'
      await nextTick()
      closeRef.value?.focus()
    } else {
      restoreBody()
    }
  },
)

onBeforeUnmount(restoreBody)

function onKeydown(event: KeyboardEvent): void {
  if (event.key === 'Escape') {
    event.preventDefault()
    emit('close')
    return
  }
  if (event.key !== 'Tab' || !drawerRef.value) return
  const focusable = Array.from(
    drawerRef.value.querySelectorAll<HTMLElement>(
      'a[href], button:not([disabled]), textarea, input, select, [tabindex]:not([tabindex="-1"])',
    ),
  )
  if (focusable.length === 0) return
  const first = focusable[0]
  const last = focusable[focusable.length - 1]
  if (event.shiftKey && document.activeElement === first) {
    event.preventDefault()
    last.focus()
  } else if (!event.shiftKey && document.activeElement === last) {
    event.preventDefault()
    first.focus()
  }
}
</script>

<template>
  <Teleport to="body">
    <AnimatePresence :initial="false">
      <motion.div
        v-if="open"
        key="drawer-scrim"
        class="drawer-scrim"
        :initial="{ opacity: 0 }"
        :animate="{ opacity: 1 }"
        :exit="{ opacity: 0 }"
        :transition="fadeFast"
        @click="emit('close')"
      ></motion.div>
      <motion.aside
        v-if="open"
        key="drawer-panel"
        :ref="setDrawerRef"
        class="drawer"
        role="dialog"
        aria-modal="true"
        aria-labelledby="np-drawer-title"
        :initial="{ opacity: 0, x: 56 }"
        :animate="{ opacity: 1, x: 0 }"
        :exit="{ opacity: 0, x: 56 }"
        :transition="springDrawer"
        @keydown="onKeydown"
      >
        <header class="drawer-head">
          <div>
            <p v-if="kicker" class="drawer-kicker">{{ kicker }}</p>
            <h2 id="np-drawer-title">{{ title }}</h2>
          </div>
          <button ref="closeRef" class="icon-btn" type="button" aria-label="关闭详情" @click="emit('close')">
            <svg viewBox="0 0 20 20" aria-hidden="true"><path d="M5 5l10 10M15 5 5 15" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" /></svg>
          </button>
        </header>
        <div class="drawer-body">
          <slot />
        </div>
      </motion.aside>
    </AnimatePresence>
  </Teleport>
</template>
