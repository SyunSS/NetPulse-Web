<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import { v2Api } from '@/api/v2'
import { ApiError, apiErrorDetail, apiErrorMessage, isMissingEndpoint } from '@/api/http'
import StateNotice from '@/components/StateNotice.vue'
import { openGuide } from '@/utils/guide'
import StatusPill from '@/components/StatusPill.vue'
import type { PlanDetail, PlanRun } from '@/types/contracts'
import { TASK_STATUS_LABELS, taskStatusTone } from '@/utils/labels'
import { formatDateTime } from '@/utils/format'

const route = useRoute()
const PAGE_SIZE = 20

const planId = computed(() => String(route.params.id ?? ''))
const highlightRunId = computed(() => (typeof route.query.highlight === 'string' ? route.query.highlight : ''))
const plan = ref<PlanDetail | null>(null)
const runs = ref<PlanRun[] | null>(null)
const total = ref(0)
const page = ref(1)
const loading = ref(true)
const error = ref<unknown>(null)
const actionError = ref<unknown>(null)
const actionHint = ref('')
const busyId = ref('')
const didScroll = ref(false)

const missingEndpoint = computed(() => isMissingEndpoint(error.value))
const totalPages = computed(() => Math.max(1, Math.ceil(total.value / PAGE_SIZE)))
const actionNotice = computed(() => {
  if (!actionError.value) return ''
  return actionHint.value || apiErrorMessage(actionError.value)
})

const TRIGGER_LABELS: Record<string, string> = {
  manual: '手动',
  scheduled: '定时',
}

async function scrollToHighlight(): Promise<void> {
  if (didScroll.value || !highlightRunId.value || !runs.value) return
  didScroll.value = true
  await nextTick()
  document.getElementById(`run-${highlightRunId.value}`)?.scrollIntoView({ block: 'center' })
}

async function loadAll(): Promise<void> {
  loading.value = true
  error.value = null
  runs.value = null
  plan.value = null
  didScroll.value = false
  try {
    const detail = await v2Api.plan(planId.value)
    plan.value = detail
    const result = await v2Api.planRuns(planId.value, 1, PAGE_SIZE)
    runs.value = result.items
    total.value = result.total
    page.value = result.page
    await scrollToHighlight()
  } catch (cause) {
    error.value = cause
  } finally {
    loading.value = false
  }
}

async function loadRuns(targetPage: number): Promise<void> {
  loading.value = true
  error.value = null
  try {
    const result = await v2Api.planRuns(planId.value, targetPage, PAGE_SIZE)
    runs.value = result.items
    total.value = result.total
    page.value = result.page
  } catch (cause) {
    error.value = cause
  } finally {
    loading.value = false
  }
}

function goToPage(target: number): void {
  const next = Math.min(Math.max(1, target), totalPages.value)
  if (next === page.value) return
  void loadRuns(next)
}

function canCancel(run: PlanRun): boolean {
  return run.status === 'queued' || run.status === 'running'
}

async function cancelRun(run: PlanRun): Promise<void> {
  if (!window.confirm('取消这次运行？已启动的子任务会被逐个取消。')) return
  busyId.value = run.plan_run_id
  actionError.value = null
  actionHint.value = ''
  try {
    await v2Api.cancelRun(run.plan_run_id)
    await loadRuns(page.value)
  } catch (cause) {
    actionError.value = cause
    const conflict = cause instanceof ApiError && (cause.status === 409 || cause.code === 'conflict')
    actionHint.value = conflict ? '运行已结束，无法取消。' : ''
  } finally {
    busyId.value = ''
  }
}

function refresh(): void {
  void loadAll()
}

watch(planId, () => {
  void loadAll()
}, { immediate: true })
</script>

<template>
  <header class="page-head">
    <div>
      <h1>运行记录</h1>
      <p class="page-subtitle">
        <template v-if="plan">{{ plan.plan.name }} · </template>
        <span class="mono">{{ planId }}</span>
      </p>
    </div>
    <div class="page-head-actions">
      <router-link class="btn btn--ghost" :to="{ name: 'Plans' }">返回计划列表</router-link>
      <button class="btn btn--secondary" type="button" :disabled="loading" @click="refresh">{{ loading ? '刷新中' : '刷新' }}</button>
    </div>
  </header>

  <StateNotice v-if="actionError" kind="error" class="mb-16" title="操作失败" :message="actionNotice" :detail="apiErrorDetail(actionError)" />

  <StateNotice v-if="missingEndpoint" kind="missing" title="运行记录当前不可用" message="当前部署没有提供计划运行记录所需的接口。页面已按现有接口发起请求；接口可用后，本页会直接读取该计划的运行记录。">
    <button class="btn btn--secondary btn--sm" type="button" @click="refresh">重试</button>
  </StateNotice>

  <StateNotice v-else-if="error" kind="error" title="运行记录读取失败" :message="apiErrorMessage(error)" :detail="apiErrorDetail(error)">
    <button class="btn btn--primary btn--sm" type="button" @click="refresh">重试</button>
  </StateNotice>

  <StateNotice v-else-if="loading && runs === null" kind="loading" title="正在读取运行记录" />

  <template v-else-if="runs && plan">
    <section class="panel panel-pad" aria-label="计划信息">
      <div class="row-between">
        <div>
          <h2 class="section-title">{{ plan.plan.name }}</h2>
          <p class="field-help">编号 <span class="mono">{{ plan.plan.plan_id }}</span></p>
        </div>
        <div class="row">
          <span class="tag" :class="plan.plan.enabled ? 'tag--ok' : 'tag--neutral'">
            <span class="tag-mark" aria-hidden="true"></span>{{ plan.plan.enabled ? '已启用' : '已停用' }}
          </span>
          <router-link class="btn btn--secondary btn--sm" :to="{ name: 'PlanEdit', params: { id: planId } }">编辑计划</router-link>
        </div>
      </div>
      <div class="task-meta-grid mt-16">
        <div class="fact"><span class="fact-name">运行时间</span><span class="fact-value" style="font-size:13px;font-weight:400">{{ plan.plan.schedule ? '定时运行' : '仅手动运行' }}<small v-if="plan.plan.schedule"> {{ plan.plan.schedule.cron }} · {{ plan.plan.schedule.timezone }}</small></span></div>
        <div class="fact"><span class="fact-name">测试项</span><span class="fact-value">{{ plan.items.length }}<small> 项</small></span></div>
        <div class="fact"><span class="fact-name">运行记录</span><span class="fact-value">{{ total }}<small> 条</small></span></div>
      </div>
    </section>

    <StateNotice v-if="runs.length === 0" kind="empty" class="mt-16" title="还没有运行记录" message="可以在计划列表点击「立即运行」马上执行一次，或启用计划后等待到点自动运行。每次运行都会生成一条记录。">
      <div class="empty-actions">
        <router-link class="btn btn--primary" to="/plans">返回计划列表</router-link>
        <button class="btn btn--secondary" type="button" @click="openGuide('share')">查看使用说明</button>
      </div>
    </StateNotice>

    <section v-else class="panel panel-pad mt-16" aria-label="运行记录列表">
      <div class="table-scroll">
        <table class="data-table run-table">
          <caption class="sr-only">计划运行记录</caption>
          <thead>
            <tr>
              <th scope="col">运行</th>
              <th scope="col">触发方式</th>
              <th scope="col">状态</th>
              <th scope="col">创建时间</th>
              <th scope="col">开始 / 结束</th>
              <th scope="col">子任务</th>
              <th scope="col"><span class="sr-only">操作</span></th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="run in runs" :id="`run-${run.plan_run_id}`" :key="run.plan_run_id" :class="{ 'is-highlighted': highlightRunId === run.plan_run_id }">
              <td data-label="运行"><span class="mono">{{ run.plan_run_id }}</span></td>
              <td data-label="触发方式">{{ TRIGGER_LABELS[run.trigger] ?? run.trigger }}</td>
              <td data-label="状态"><StatusPill :tone="taskStatusTone(run.status)" :label="TASK_STATUS_LABELS[run.status]" /></td>
              <td data-label="创建时间" class="time-text">{{ formatDateTime(run.created_at) }}</td>
              <td data-label="开始 / 结束" class="time-text">{{ formatDateTime(run.started_at) }}<br />{{ formatDateTime(run.finished_at) }}</td>
              <td data-label="子任务"><span class="num">{{ run.task_ids.length }}</span> <small>个任务</small></td>
              <td data-label="操作">
                <div class="action-cell">
                  <router-link class="btn btn--secondary btn--xs" :to="{ name: 'RunDetail', params: { id: run.plan_run_id }, query: { plan_id: planId } }">查看结果</router-link>
                  <button v-if="canCancel(run)" class="btn btn--danger btn--xs" type="button" :disabled="busyId === run.plan_run_id" @click="cancelRun(run)">取消运行</button>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>

      <div v-if="total > PAGE_SIZE" class="pagination">
        <span>第 {{ page }} / {{ totalPages }} 页，共 {{ total }} 条</span>
        <div class="row">
          <button class="btn btn--secondary btn--sm" type="button" :disabled="page <= 1 || loading" @click="goToPage(page - 1)">上一页</button>
          <button class="btn btn--secondary btn--sm" type="button" :disabled="page >= totalPages || loading" @click="goToPage(page + 1)">下一页</button>
        </div>
      </div>
    </section>
  </template>
</template>

<style scoped>
.mb-16 {
  margin-bottom: 16px;
}

.section-title {
  font-size: 20px;
  font-weight: 600;
  line-height: 1.4;
}

.run-table tr.is-highlighted td {
  background: var(--np-accent-tint);
}

@media (max-width: 760px) {
  .run-table thead {
    display: none;
  }

  .run-table,
  .run-table tbody,
  .run-table tr,
  .run-table td {
    display: block;
    width: 100%;
  }

  .run-table tr {
    padding: 14px 0;
    border-bottom: 1px solid var(--np-line);
  }

  .run-table tr:last-child {
    border-bottom: 0;
  }

  .run-table td {
    display: grid;
    grid-template-columns: 92px minmax(0, 1fr);
    gap: 10px;
    padding: 5px 0;
    border: 0;
    text-align: left !important;
  }

  .run-table td::before {
    color: var(--np-ink-3);
    font-size: 13px;
    line-height: 1.5;
    content: attr(data-label);
  }

  .run-table td:first-child {
    display: block;
    padding-top: 0;
  }

  .run-table td:first-child::before {
    display: none;
  }

  .run-table td:last-child {
    display: block;
    padding-top: 8px;
  }

  .run-table td:last-child::before {
    display: none;
  }

  .run-table .action-cell {
    justify-content: flex-start;
  }
}
</style>
