import { createMemoryHistory, createRouter } from 'vue-router'
import { useAuthStore } from '@/stores/auth'

declare module 'vue-router' {
  interface RouteMeta {
    requiresAuth?: boolean
    guest?: boolean
    title?: string
  }
}

// 改写 URL 仍会进入浏览器的“最近访问”。站内路由仅保存在当前标签页的历史状态中。
const history = createMemoryHistory()
const entry = window.location.pathname + window.location.search + window.location.hash
const saved = window.history.state?.netpulseView
history.replace(saved?.entry === entry && typeof saved.path === 'string' ? saved.path : entry)
history.push = history.replace

const router = createRouter({
  history,
  scrollBehavior: () => ({ top: 0 }),
  routes: [
    {
      path: '/login',
      name: 'Login',
      component: () => import('@/views/Login.vue'),
      meta: { guest: true, title: '登录' },
    },
    {
      path: '/report',
      name: 'Report',
      component: () => import('@/views/Report.vue'),
      meta: { requiresAuth: true, title: '汇报视图' },
    },
    {
      path: '/',
      component: () => import('@/layouts/MainLayout.vue'),
      meta: { requiresAuth: true },
      children: [
        { path: '', name: 'Overview', component: () => import('@/views/Overview.vue'), meta: { title: '质量概览' } },
        { path: 'tasks', name: 'Tasks', component: () => import('@/views/Tasks.vue'), meta: { title: '测试任务' } },
        { path: 'tasks/new', name: 'TaskCreate', component: () => import('@/views/TaskCreate.vue'), meta: { title: '新建任务' } },
        { path: 'tasks/:id', name: 'TaskDetail', component: () => import('@/views/TaskDetail.vue'), meta: { title: '任务详情' } },
        { path: 'plans', name: 'Plans', component: () => import('@/views/Plans.vue'), meta: { title: '测试计划' } },
        { path: 'plans/new', name: 'PlanNew', component: () => import('@/views/PlanEdit.vue'), meta: { title: '新建计划' } },
        { path: 'plans/:id/edit', name: 'PlanEdit', component: () => import('@/views/PlanEdit.vue'), meta: { title: '编辑计划' } },
        { path: 'plans/:id/runs', name: 'PlanRuns', component: () => import('@/views/PlanRuns.vue'), meta: { title: '运行记录' } },
        { path: 'runs/:id', name: 'RunDetail', component: () => import('@/views/RunDetail.vue'), meta: { title: '运行结果' } },
        { path: 'legacy', name: 'Legacy', component: () => import('@/views/Legacy.vue'), meta: { title: '旧任务' } },
        { path: 'legacy/:id', name: 'LegacyDetail', component: () => import('@/views/LegacyDetail.vue'), meta: { title: '旧任务详情' } },
        { path: 'settings', name: 'Settings', component: () => import('@/views/Settings.vue'), meta: { title: '设置' } },
      ],
    },
    { path: '/:pathMatch(.*)*', redirect: '/' },
  ],
})

router.beforeEach((to) => {
  const auth = useAuthStore()
  if (to.meta.requiresAuth && !auth.isLoggedIn) {
    return { name: 'Login', query: { redirect: to.fullPath } }
  }
  if (to.meta.guest && auth.isLoggedIn) return { name: 'Overview' }
  return true
})

router.afterEach((to, _from, failure) => {
  if (failure) return
  document.title = to.meta.title ? `${to.meta.title} · NetPulse` : 'NetPulse'
  window.history.replaceState({ ...window.history.state, netpulseView: { entry, path: to.fullPath } }, '')
})

export default router
