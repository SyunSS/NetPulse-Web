<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { AnimatePresence, motion } from 'motion-v'
import { useAuthStore } from '@/stores/auth'
import { usePrefsStore } from '@/stores/prefs'
import { dismissStartTip, guideState, openGuide } from '@/utils/guide'
import { pageExit, pageSpring, springSnappy } from '@/utils/motion'

const route = useRoute()
const router = useRouter()
const auth = useAuthStore()
const prefs = usePrefsStore()

const NAV_KEY = 'np.nav.collapsed'
const collapsed = ref(localStorage.getItem(NAV_KEY) === 'true')
const navOpen = ref(false)
const navRef = ref<HTMLElement | null>(null)
const pill = ref({ y: 0, height: 36, opacity: 0 })
let navObserver: ResizeObserver | null = null

const pageTitle = computed(() => route.meta.title || 'NetPulse')
const showStartTip = computed(() => !guideState.tipDismissed && !guideState.open)

watch(collapsed, (value) => localStorage.setItem(NAV_KEY, value ? 'true' : 'false'))
watch(() => route.fullPath, () => { navOpen.value = false })
watch(navOpen, (open) => document.body.classList.toggle('nav-open', open))

function updatePill(): void {
  const nav = navRef.value
  if (!nav) return
  const active = nav.querySelector<HTMLElement>('.nav-item.is-active')
  if (!active) {
    pill.value = { ...pill.value, opacity: 0 }
    return
  }
  const navRect = nav.getBoundingClientRect()
  const rect = active.getBoundingClientRect()
  pill.value = {
    y: rect.top - navRect.top,
    height: rect.height,
    opacity: 1,
  }
}

function closeStartTip(): void {
  dismissStartTip()
}

function focusMain(): void {
  document.getElementById('main')?.focus()
}

function toggleNav(): void {
  collapsed.value = !collapsed.value
}

function closeNav(): void {
  navOpen.value = false
}

function onWindowKeydown(event: KeyboardEvent): void {
  if (event.key === 'Escape' && navOpen.value) closeNav()
}

function onResize(): void {
  if (window.innerWidth >= 1024) navOpen.value = false
  updatePill()
}

function logout(): void {
  auth.logout()
  router.push({ name: 'Login' })
}

watch([() => route.fullPath, collapsed, navOpen], async () => {
  await nextTick()
  updatePill()
})

onMounted(() => {
  window.addEventListener('keydown', onWindowKeydown)
  window.addEventListener('resize', onResize)
  void nextTick().then(updatePill)
  if (typeof ResizeObserver !== 'undefined' && navRef.value) {
    navObserver = new ResizeObserver(() => updatePill())
    navObserver.observe(navRef.value)
  }
})
onBeforeUnmount(() => {
  window.removeEventListener('keydown', onWindowKeydown)
  window.removeEventListener('resize', onResize)
  navObserver?.disconnect()
  document.body.classList.remove('nav-open')
})
</script>

<template>
  <a class="skip-link" href="#main" @click.prevent="focusMain">跳到主要内容</a>
  <div class="app" :data-nav-collapsed="collapsed ? 'true' : 'false'" :data-nav-open="navOpen ? 'true' : 'false'">
    <aside id="sidebar" class="sidebar" aria-label="主导航">
      <div class="sidebar-head">
        <router-link class="brand" to="/" :aria-label="'NetPulse 首页'">
          <svg class="brand-glyph" viewBox="0 0 24 24" aria-hidden="true">
            <rect x="3" y="4.5" width="18" height="3.4" rx="1.7" />
            <rect x="3" y="10.3" width="12.6" height="3.4" rx="1.7" />
            <rect x="3" y="16.1" width="15.6" height="3.4" rx="1.7" />
          </svg>
          <span class="brand-text">
            <span class="brand-name">NetPulse</span>
            <span class="brand-sub">网络质量监测</span>
          </span>
        </router-link>
        <button class="icon-btn nav-collapse" type="button" :aria-label="collapsed ? '展开导航' : '收起导航'" :aria-expanded="!collapsed" @click="toggleNav">
          <svg viewBox="0 0 20 20" aria-hidden="true"><path d="M12.5 5l-5 5 5 5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" /></svg>
        </button>
        <button class="icon-btn nav-close" type="button" aria-label="关闭导航" @click="closeNav">
          <svg viewBox="0 0 20 20" aria-hidden="true"><path d="M5 5l10 10M15 5 5 15" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" /></svg>
        </button>
      </div>

      <nav ref="navRef" class="nav" aria-label="页面">
        <motion.span
          class="nav-pill"
          aria-hidden="true"
          :initial="false"
          :animate="{ y: pill.y, height: pill.height, opacity: pill.opacity }"
          :transition="springSnappy"
        ></motion.span>
        <span class="nav-label">概览</span>
        <router-link class="nav-item" :class="{ 'is-active': route.name === 'Overview' }" to="/" exact-active-class="is-active">
          <span class="nav-icon" aria-hidden="true"><svg viewBox="0 0 20 20"><path d="M3 5h14M3 10h9M3 15h11" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" /></svg></span>
          <span class="nav-text">质量概览</span>
        </router-link>
        <router-link class="nav-item" :class="{ 'is-active': route.name === 'Report' }" to="/report" active-class="">
          <span class="nav-icon" aria-hidden="true"><svg viewBox="0 0 20 20"><rect x="2.5" y="4" width="15" height="10" rx="1.4" fill="none" stroke="currentColor" stroke-width="1.6" /><path d="M7 17h6" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" /></svg></span>
          <span class="nav-text">汇报视图</span>
        </router-link>

        <span class="nav-label">测试</span>
        <router-link class="nav-item" :class="{ 'is-active': route.name === 'Tasks' || route.name === 'TaskDetail' }" to="/tasks" active-class="">
          <span class="nav-icon" aria-hidden="true"><svg viewBox="0 0 20 20"><path d="M7 5h10M7 10h10M7 15h10M3.6 5h.1M3.6 10h.1M3.6 15h.1" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" /></svg></span>
          <span class="nav-text">测试任务</span>
        </router-link>
        <router-link class="nav-item" :class="{ 'is-active': route.name === 'TaskCreate' }" to="/tasks/new" active-class="">
          <span class="nav-icon" aria-hidden="true"><svg viewBox="0 0 20 20"><path d="M10 4v12M4 10h12" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" /></svg></span>
          <span class="nav-text">新建任务</span>
        </router-link>

        <span class="nav-label">管理</span>
        <router-link class="nav-item" :class="{ 'is-active': ['Plans', 'PlanNew', 'PlanEdit', 'PlanRuns', 'RunDetail'].includes(String(route.name)) }" to="/plans" active-class="">
          <span class="nav-icon" aria-hidden="true"><svg viewBox="0 0 20 20"><rect x="3" y="4.5" width="14" height="12" rx="1.6" fill="none" stroke="currentColor" stroke-width="1.6" /><path d="M3 8h14M7 3v3M13 3v3" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" /></svg></span>
          <span class="nav-text">测试计划</span>
        </router-link>
        <router-link class="nav-item" :class="{ 'is-active': route.name === 'Legacy' || route.name === 'LegacyDetail' }" to="/legacy" active-class="">
          <span class="nav-icon" aria-hidden="true"><svg viewBox="0 0 20 20"><path d="M4 5.5h12M4 10h12M4 14.5h7" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" /><circle cx="15.5" cy="14.5" r="2" fill="none" stroke="currentColor" stroke-width="1.4" /></svg></span>
          <span class="nav-text">旧任务</span>
        </router-link>
        <router-link class="nav-item" :class="{ 'is-active': route.name === 'Settings' }" to="/settings" active-class="">
          <span class="nav-icon" aria-hidden="true"><svg viewBox="0 0 20 20"><circle cx="10" cy="10" r="2.6" fill="none" stroke="currentColor" stroke-width="1.6" /><path d="M10 2.8v2M10 15.2v2M2.8 10h2M15.2 10h2M4.9 4.9l1.4 1.4M13.7 13.7l1.4 1.4M15.1 4.9l-1.4 1.4M6.3 13.7l-1.4 1.4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" /></svg></span>
          <span class="nav-text">设置</span>
        </router-link>
      </nav>

      <div class="sidebar-foot">
        <p class="sidebar-note">每个结论同时给出样本数与状态。</p>
        <div class="theme-switch" role="group" aria-label="界面主题">
          <button type="button" :aria-pressed="prefs.theme === 'light'" @click="prefs.setTheme('light')">
            <svg viewBox="0 0 20 20" aria-hidden="true"><circle cx="10" cy="10" r="3.1" fill="none" stroke="currentColor" stroke-width="1.6" /><path d="M10 2.6v1.6M10 15.8v1.6M2.6 10h1.6M15.8 10h1.6M4.8 4.8l1.1 1.1M14.1 14.1l1.1 1.1M15.2 4.8l-1.1 1.1M5.9 14.1l-1.1 1.1" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" /></svg>
            <span>浅色</span>
          </button>
          <button type="button" :aria-pressed="prefs.theme === 'dark'" @click="prefs.setTheme('dark')">
            <svg viewBox="0 0 20 20" aria-hidden="true"><path d="M15.8 12.6A6.8 6.8 0 017.4 4.2a5.8 5.8 0 108.4 8.4z" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round" /></svg>
            <span>深色</span>
          </button>
        </div>
        <div class="sidebar-account">
          <div class="sidebar-account-name">{{ auth.user?.username || '当前用户' }}</div>
          <div class="sidebar-account-role">{{ auth.isAdmin ? '管理员' : '用户' }}</div>
          <button class="btn btn--secondary btn--sm" type="button" @click="logout">退出登录</button>
        </div>
      </div>
    </aside>

    <button v-if="navOpen" class="nav-scrim" type="button" aria-label="关闭导航" @click="closeNav"></button>

    <header class="mobilebar">
      <router-link class="brand brand--mobile" to="/" aria-label="NetPulse 首页">
        <svg class="brand-glyph" viewBox="0 0 24 24" aria-hidden="true">
          <rect x="3" y="4.5" width="18" height="3.4" rx="1.7" />
          <rect x="3" y="10.3" width="12.6" height="3.4" rx="1.7" />
          <rect x="3" y="16.1" width="15.6" height="3.4" rx="1.7" />
        </svg>
        <span class="brand-text"><span class="brand-name">NetPulse</span></span>
      </router-link>
      <div class="row">
        <button class="icon-btn" type="button" aria-label="使用说明" title="使用说明" @click="openGuide()">
          <svg viewBox="0 0 20 20" aria-hidden="true"><path d="M4.5 4.6c2.1-.7 3.9-.4 5.5.9v10c-1.6-1.3-3.4-1.6-5.5-.9zM15.5 4.6c-2.1-.7-3.9-.4-5.5.9v10c1.6-1.3 3.4-1.6 5.5-.9z" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round" /></svg>
        </button>
        <button class="icon-btn" type="button" :aria-label="prefs.theme === 'dark' ? '切换为浅色模式' : '切换为深色模式'" @click="prefs.toggleTheme()">
          <svg v-if="prefs.theme === 'dark'" viewBox="0 0 20 20" aria-hidden="true"><circle cx="10" cy="10" r="3.1" fill="none" stroke="currentColor" stroke-width="1.6" /><path d="M10 2.6v1.6M10 15.8v1.6M2.6 10h1.6M15.8 10h1.6M4.8 4.8l1.1 1.1M14.1 14.1l1.1 1.1M15.2 4.8l-1.1 1.1M5.9 14.1l-1.1 1.1" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" /></svg>
          <svg v-else viewBox="0 0 20 20" aria-hidden="true"><path d="M15.8 12.6A6.8 6.8 0 017.4 4.2a5.8 5.8 0 108.4 8.4z" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round" /></svg>
        </button>
        <button class="icon-btn" type="button" aria-label="打开导航" :aria-expanded="navOpen" @click="navOpen = true">
          <svg viewBox="0 0 20 20" aria-hidden="true"><path d="M3.5 6h13M3.5 10h13M3.5 14h13" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" /></svg>
        </button>
      </div>
    </header>

    <main id="main" class="main" tabindex="-1">
      <header class="topbar">
        <div class="topbar-inner">
          <p class="topbar-crumb">
            <span class="topbar-mark">测量日志</span>
            <span class="topbar-sep" aria-hidden="true">/</span>
            <router-link class="topbar-title" :to="route.fullPath" title="右键复制当前页面链接">{{ pageTitle }}</router-link>
          </p>
          <button class="guide-trigger" type="button" :aria-expanded="guideState.open" @click="openGuide()">
            <svg viewBox="0 0 20 20" aria-hidden="true"><path d="M4.5 4.6c2.1-.7 3.9-.4 5.5.9v10c-1.6-1.3-3.4-1.6-5.5-.9zM15.5 4.6c-2.1-.7-3.9-.4-5.5.9v10c1.6-1.3 3.4-1.6 5.5-.9z" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round" /></svg>
            <span>使用说明</span>
          </button>
        </div>
      </header>
      <router-view v-slot="{ Component, route: viewRoute }">
        <AnimatePresence mode="wait" :initial="false">
          <motion.div
            :key="viewRoute.path"
            class="main-inner"
            :initial="{ opacity: 0, y: 14 }"
            :animate="{ opacity: 1, y: 0 }"
            :exit="{ opacity: 0, y: -6, transition: pageExit }"
            :transition="pageSpring"
          >
            <component :is="Component" />
          </motion.div>
        </AnimatePresence>
      </router-view>
    </main>

    <Transition name="tip">
      <aside v-if="showStartTip" class="start-tip" role="note" aria-label="起步提示">
        <button class="icon-btn start-tip-close" type="button" aria-label="关闭起步提示" @click="closeStartTip">
          <svg viewBox="0 0 20 20" aria-hidden="true"><path d="M5 5l10 10M15 5 5 15" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" /></svg>
        </button>
        <p class="start-tip-kicker">起步提示</p>
        <h2>第一次使用 NetPulse？</h2>
        <p class="start-tip-text">先建一个测试任务，再回来看结果。五步说明可以随时从顶部「使用说明」打开。</p>
        <div class="start-tip-actions">
          <button class="btn btn--primary btn--sm" type="button" @click="openGuide()">花一分钟了解</button>
          <button class="btn btn--ghost btn--sm" type="button" @click="closeStartTip">先自己看看</button>
        </div>
      </aside>
    </Transition>
  </div>
</template>

<style scoped>
.sidebar-account {
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 12px 4px 0;
  border-top: 1px solid var(--np-line);
}

.sidebar-account-name {
  overflow: hidden;
  font-family: var(--np-font-serif);
  font-size: 17px;
  font-weight: 600;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.sidebar-account-role {
  margin-bottom: 6px;
  font-size: 12px;
  color: var(--np-ink-3);
}

.app[data-nav-collapsed="true"] .sidebar-account {
  display: none;
}

.topbar-title {
  text-decoration: none;
}

.topbar-title:hover {
  text-decoration: underline;
  text-underline-offset: 3px;
}
</style>
