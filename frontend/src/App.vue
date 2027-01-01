<script setup lang="ts">
import { onBeforeUnmount, onMounted, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { AnimatePresence, MotionConfig, motion } from 'motion-v'
import GuideDrawer from '@/components/GuideDrawer.vue'
import { useAuthStore } from '@/stores/auth'
import { closeGuide } from '@/utils/guide'
import { fadeFast } from '@/utils/motion'

const route = useRoute()
const router = useRouter()
const auth = useAuthStore()

function handleUnauthorized(): void {
  if (!auth.isLoggedIn) return
  auth.logout()
  const current = router.currentRoute.value
  if (current.name !== 'Login') {
    router.replace({ name: 'Login', query: { redirect: current.fullPath } })
  }
}

watch(
  () => route.name,
  (name) => {
    if (name === 'Login') closeGuide()
  },
)

onMounted(() => window.addEventListener('netpulse:unauthorized', handleUnauthorized))
onBeforeUnmount(() => window.removeEventListener('netpulse:unauthorized', handleUnauthorized))
</script>

<template>
  <MotionConfig reduced-motion="user">
    <router-view v-slot="{ Component, route: appRoute }">
      <AnimatePresence mode="wait" :initial="false">
        <motion.div
          :key="appRoute.matched[0]?.path ?? appRoute.path"
          class="route-shell"
          :initial="{ opacity: 0 }"
          :animate="{ opacity: 1 }"
          :exit="{ opacity: 0 }"
          :transition="fadeFast"
        >
          <component :is="Component" />
        </motion.div>
      </AnimatePresence>
    </router-view>
    <GuideDrawer />
  </MotionConfig>
</template>

<style scoped>
.route-shell {
  min-height: 100vh;
}
</style>
