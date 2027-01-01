<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRouter } from 'vue-router'
import { v2Api } from '@/api/v2'
import { ApiError, apiErrorDetail, apiErrorMessage, isMissingEndpoint } from '@/api/http'
import StateNotice from '@/components/StateNotice.vue'
import type { PlanDetail } from '@/types/contracts'
import { TASK_TYPE_LABELS, modeLabel, taskTypeLabel } from '@/utils/labels'
import { formatDateTime } from '@/utils/format'
import { maskTarget } from '@/utils/privacy'
import { openGuide } from '@/utils/guide'

const router = useRouter()
const PAGE_SIZE = 20

const plans = ref<PlanDetail[] | null>(null)
const total = ref(0)
const page = ref(1)
const loading = ref(false)
const error = ref<unknown>(null)
const actionError = ref<unknown>(null)
const actionHint = ref('')
const busyId = ref('')
const showTargets = ref(false)

const missingEndpoint = computed(() => isMissingEndpoint(error.value))
const totalPages = computed(() => Math.max(1, Math.ceil(total.value / PAGE_SIZE)))
const actionNotice = computed(() => {
  if (!actionError.value) return ''
  return actionHint.value || apiErrorMessage(actionError.value)
})

const EXPECTED_ENDPOINTS = [
  'GET /api/v2/plans',
  'POST /api/v2/plans',
  'GET /api/v2/plans/{plan_id}',
  'PUT /api/v2/plans/{plan_id}',
  'DELETE /api/v2/plans/{plan_id}',
  'POST /api/v2/plans/{plan_id}/enable',
  'POST /api/v2/plans/{plan_id}/disable',
  'POST /api/v2/plans/{plan_id}/runs',
  'GET /api/v2/plans/{plan_id}/runs',
  'GET /api/v2/runs/{plan_run_id}/results',
  'GET /api/v2/runs/{plan_run_id}/export',
  'POST /api/v2/runs/{plan_run_id}/cancel',
]

async function load(targetPage: number): Promise<void> {
  loading.value = true
  error.value = null
  try {
    const result = await v2Api.plans(targetPage, PAGE_SIZE)
    plans.value = result.items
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
  void load(next)
}

function refresh(): void {
  void load(page.value)
}

function applyPlanDetail(updated: PlanDetail): void {
  if (!plans.value) return
  const index = plans.value.findIndex((item) => item.plan.plan_id === updated.plan.plan_id)
  if (index >= 0) plans.value.splice(index, 1, updated)
}

function actionFailure(cause: unknown, hint: string): void {
  actionError.value = cause
  const conflict = cause instanceof ApiError && (cause.status === 409 || cause.code === 'conflict')
  const unavailable = cause instanceof ApiError && cause.status === 503
  actionHint.value = conflict ? hint : unavailable ? '执行器不可用，未创建运行记录或任务。' : ''
}

async function toggleEnabled(detail: PlanDetail): Promise<void> {
  busyId.value = detail.plan.plan_id
  actionError.value = null
  actionHint.value = ''
  try {
    const updated = detail.plan.enabled
      ? await v2Api.disablePlan(detail.plan.plan_id)
      : await v2Api.enablePlan(detail.plan.plan_id)
    applyPlanDetail(updated)
  } catch (cause) {
    actionFailure(cause, '计划的启用状态未能更新。')
  } finally {
    busyId.value = ''
  }
}

async function runNow(detail: PlanDetail): Promise<void> {
  busyId.value = detail.plan.plan_id
  actionError.value = null
  actionHint.value = ''
  try {
    const result = await v2Api.runPlan(detail.plan.plan_id)
    await router.push({ name: 'PlanRuns', params: { id: detail.plan.plan_id }, query: { highlight: result.run.plan_run_id } })
  } catch (cause) {
    actionFailure(cause, '该计划已有排队中或执行中的运行，请等待结束或先取消。')
  } finally {
    busyId.value = ''
  }
}

async function removePlan(detail: PlanDetail): Promise<void> {
  const name = detail.plan.name
  if (
    !window.confirm(
      `删除计划“${name}”？计划的历史运行记录及其产生的任务、样本与证据会一并删除，操作后无法恢复。`,
    )
  ) {
    return
  }
  busyId.value = detail.plan.plan_id
  actionError.value = null
  actionHint.value = ''
  try {
    await v2Api.deletePlan(detail.plan.plan_id)
    await load(page.value)
    if (plans.value && plans.value.length === 0 && page.value > 1) await load(page.value - 1)
  } catch (cause) {
    actionFailure(cause, '计划仍有排队中或执行中的运行，请先取消并等待结束后再删除。')
  } finally {
    busyId.value = ''
  }
}

onMounted(() => {
  void load(1)
})
</script>

<template>
  <header class="page-head">
    <div>
      <h1>测试计划</h1>
      <p class="page-subtitle">把一组测试项保存成计划，按固定时间自动执行或随时手动运行；每次运行都有独立记录，可查看结果与导出。</p>
    </div>
    <div class="page-head-actions">
      <label v-if="plans" class="field-check">
        <input v-model="showTargets" type="checkbox" />
        <span>显示完整目标</span>
      </label>
      <button class="btn btn--secondary" type="button" :disabled="loading" @click="refresh">{{ loading ? '刷新中' : '刷新' }}</button>
      <router-link v-if="plans" class="btn btn--primary" to="/plans/new">新建计划</router-link>
    </div>
  </header>

  <section class="plan-guide" aria-label="计划说明">
    <p><strong>计划怎么用？</strong>先新建计划并添加测试项；启用后会按设定时间自动运行，未启用也可以点「立即运行」。运行结果在「运行记录」里查看，旧任务不参与计划运行。</p>
    <div class="inline-guide-actions">
      <button class="btn btn--secondary btn--sm" type="button" @click="openGuide('share')">查看说明</button>
    </div>
  </section>

  <StateNotice v-if="actionError" kind="error" class="mb-16" title="操作失败" :message="actionNotice" :detail="apiErrorDetail(actionError)" />

  <StateNotice v-if="missingEndpoint" kind="missing" title="计划功能当前不可用" message="当前部署没有提供测试计划所需的接口。页面已按现有接口发起请求；接口可用后，本页会直接读取计划列表。">
    <details class="endpoint-detail">
      <summary>技术信息：缺失的接口（{{ EXPECTED_ENDPOINTS.length }}）</summary>
      <ul class="endpoint-list">
        <li v-for="endpoint in EXPECTED_ENDPOINTS" :key="endpoint" class="mono">{{ endpoint }}</li>
      </ul>
    </details>
    <button class="btn btn--secondary btn--sm" type="button" @click="refresh">重试</button>
  </StateNotice>

  <StateNotice v-else-if="error" kind="error" title="计划列表读取失败" :message="apiErrorMessage(error)" :detail="apiErrorDetail(error)">
    <button class="btn btn--primary btn--sm" type="button" @click="refresh">重试</button>
  </StateNotice>

  <StateNotice v-else-if="loading && plans === null" kind="loading" title="正在读取测试计划" />

  <template v-else-if="plans">
    <StateNotice v-if="error" kind="error" title="刷新失败，当前显示上一次成功结果" :message="apiErrorMessage(error)" :detail="apiErrorDetail(error)" compact>
      <button class="btn btn--secondary btn--sm" type="button" @click="refresh">重试</button>
    </StateNotice>

    <StateNotice v-if="plans.length === 0" kind="empty" title="还没有测试计划" message="计划用于按固定时间自动执行测试，也可以随时手动运行；每次运行都会生成独立记录，可查看结果、取消或导出。">
      <div class="empty-actions">
        <router-link class="btn btn--primary" to="/plans/new">新建第一个计划</router-link>
        <button class="btn btn--secondary" type="button" @click="openGuide('share')">查看使用说明</button>
      </div>
      <p class="empty-note">如果只需要测一次，直接用「新建任务」即可；计划适合需要定期复测的场景。</p>
    </StateNotice>

    <div v-else class="plan-list">
      <article v-for="detail in plans" :key="detail.plan.plan_id" class="panel panel-pad">
        <div class="row-between">
          <div>
            <h2 class="plan-title">{{ detail.plan.name }}</h2>
            <p class="field-help">编号 <span class="mono">{{ detail.plan.plan_id }}</span></p>
          </div>
          <span class="tag" :class="detail.plan.enabled ? 'tag--ok' : 'tag--neutral'">
            <span class="tag-mark" aria-hidden="true"></span>{{ detail.plan.enabled ? '已启用' : '已停用' }}
          </span>
        </div>

        <div class="task-meta-grid mt-16">
          <div class="fact"><span class="fact-name">运行时间</span><span class="fact-value" style="font-size:13px;font-weight:400">{{ detail.plan.schedule ? '定时运行' : '仅手动运行' }}<small v-if="detail.plan.schedule"> {{ detail.plan.schedule.cron }} · {{ detail.plan.schedule.timezone }}</small></span></div>
          <div class="fact"><span class="fact-name">创建时间</span><span class="fact-value" style="font-size:13px;font-weight:400">{{ formatDateTime(detail.plan.created_at) }}</span></div>
          <div class="fact"><span class="fact-name">更新时间</span><span class="fact-value" style="font-size:13px;font-weight:400">{{ formatDateTime(detail.plan.updated_at) }}</span></div>
          <div class="fact"><span class="fact-name">测试项</span><span class="fact-value">{{ detail.items.length }}<small> 项</small></span></div>
        </div>

        <details v-if="detail.items.length > 0" class="details mt-16">
          <summary>查看测试项（{{ detail.items.length }}）</summary>
          <div class="details-body table-scroll">
            <table class="data-table">
              <caption class="sr-only">计划测试项</caption>
              <thead><tr><th scope="col">类型</th><th scope="col">模式</th><th scope="col">目标</th><th scope="col">重复</th><th scope="col">最多执行次数</th><th scope="col">指标数</th></tr></thead>
              <tbody>
                <tr v-for="item in detail.items" :key="item.plan_item_id">
                  <td>{{ TASK_TYPE_LABELS[item.task_type] ?? taskTypeLabel(item.task_type) }}</td>
                  <td>{{ modeLabel(item.mode) }}模式</td>
                  <td>{{ showTargets ? item.target : maskTarget(item.target) }}</td>
                  <td class="num">{{ item.repeat_count }}</td>
                  <td class="num">{{ item.max_attempts }}</td>
                  <td class="num">{{ item.metric_ids.length }}</td>
                </tr>
              </tbody>
            </table>
          </div>
        </details>

        <div class="plan-actions">
          <router-link class="btn btn--secondary btn--sm" :to="{ name: 'PlanEdit', params: { id: detail.plan.plan_id } }">编辑</router-link>
          <router-link class="btn btn--secondary btn--sm" :to="{ name: 'PlanRuns', params: { id: detail.plan.plan_id } }">运行记录</router-link>
          <button class="btn btn--secondary btn--sm" type="button" :disabled="busyId === detail.plan.plan_id" @click="runNow(detail)">立即运行</button>
          <button class="btn btn--secondary btn--sm" type="button" :disabled="busyId === detail.plan.plan_id" @click="toggleEnabled(detail)">{{ detail.plan.enabled ? '停用' : '启用' }}</button>
          <button class="btn btn--danger btn--sm" type="button" :disabled="busyId === detail.plan.plan_id" @click="removePlan(detail)">删除</button>
        </div>
      </article>
    </div>

    <div v-if="total > PAGE_SIZE" class="pagination">
      <span>第 {{ page }} / {{ totalPages }} 页，共 {{ total }} 个计划</span>
      <div class="row">
        <button class="btn btn--secondary btn--sm" type="button" :disabled="page <= 1 || loading" @click="goToPage(page - 1)">上一页</button>
        <button class="btn btn--secondary btn--sm" type="button" :disabled="page >= totalPages || loading" @click="goToPage(page + 1)">下一页</button>
      </div>
    </div>
  </template>
</template>

<style scoped>
.mb-16 {
  margin-bottom: 16px;
}

.plan-list {
  display: flex;
  flex-direction: column;
  gap: 14px;
}

.plan-title {
  font-size: 19px;
  font-weight: 600;
  line-height: 1.4;
}

.plan-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  margin-top: 16px;
  padding-top: 14px;
  border-top: 1px solid var(--np-line);
}

.endpoint-detail {
  margin-top: 8px;
}

.endpoint-detail summary {
  cursor: pointer;
  font-size: 13px;
  color: var(--np-ink-3);
}

.endpoint-list {
  display: flex;
  flex-direction: column;
  gap: 4px;
  margin-top: 8px;
  padding-left: 18px;
  list-style: disc;
  font-size: 13px;
  line-height: 1.6;
  color: var(--np-ink-2);
}

@media (max-width: 760px) {
  .plan-actions .btn {
    flex: 1 1 calc(50% - 4px);
  }
}
</style>
