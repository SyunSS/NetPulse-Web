<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { v2Api, type TaskPage } from '@/api/v2'
import { apiErrorDetail, apiErrorMessage } from '@/api/http'
import StateNotice from '@/components/StateNotice.vue'
import { openGuide } from '@/utils/guide'
import StatusPill from '@/components/StatusPill.vue'
import type { Task } from '@/types/contracts'
import { TASK_STATUS_LABELS, TASK_TYPE_LABELS, modeLabel, taskStatusTone } from '@/utils/labels'
import { formatCoverage, formatDateTime, formatPercent } from '@/utils/format'

const route = useRoute()
const router = useRouter()
const PAGE_SIZE = 20

const page = ref(1)
const data = ref<TaskPage | null>(null)
const loading = ref(false)
const error = ref<unknown>(null)
const actionError = ref<{ taskId: string; message: string } | null>(null)
const busyId = ref('')
const bulkBusy = ref(false)
const selectedIds = ref<string[]>([])
const bulkNotice = ref<{ tone: 'ok' | 'warn' | 'fail'; text: string } | null>(null)

const totalPages = computed(() => {
  if (!data.value) return 1
  return Math.max(1, Math.ceil(data.value.total / data.value.page_size))
})

const tasks = computed<Task[]>(() => data.value?.items ?? [])
const selectedSet = computed(() => new Set(selectedIds.value))
const deletableTasks = computed(() => tasks.value.filter(canDelete))
const selectedTasks = computed(() => tasks.value.filter((task) => selectedSet.value.has(task.task_id) && canDelete(task)))
const allDeletableSelected = computed(
  () => deletableTasks.value.length > 0 && deletableTasks.value.every((task) => selectedSet.value.has(task.task_id)),
)

function readPage(): number {
  const raw = route.query.page
  const value = typeof raw === 'string' ? Number(raw) : 1
  return Number.isInteger(value) && value > 0 ? value : 1
}

async function load(targetPage: number): Promise<void> {
  loading.value = true
  error.value = null
  try {
    data.value = await v2Api.tasks(targetPage, PAGE_SIZE)
    page.value = data.value.page
    const available = new Set(data.value.items.filter(canDelete).map((task) => task.task_id))
    selectedIds.value = selectedIds.value.filter((taskId) => available.has(taskId))
  } catch (cause) {
    error.value = cause
  } finally {
    loading.value = false
  }
}

function goToPage(target: number): void {
  const next = Math.min(Math.max(1, target), totalPages.value)
  if (next === page.value) return
  bulkNotice.value = null
  page.value = next
  void router.replace({ query: { ...route.query, page: String(next) } })
  void load(next)
}

function canCancel(task: Task): boolean {
  return task.status === 'queued' || task.status === 'running'
}

function canRetry(task: Task): boolean {
  return task.execution.failed > 0 || task.execution.cancelled > 0
}

function canDelete(task: Task): boolean {
  return task.status === 'completed' || task.status === 'failed' || task.status === 'cancelled'
}

function toggleTask(task: Task): void {
  if (!canDelete(task) || bulkBusy.value) return
  bulkNotice.value = null
  if (selectedSet.value.has(task.task_id)) {
    selectedIds.value = selectedIds.value.filter((taskId) => taskId !== task.task_id)
  } else {
    selectedIds.value = [...selectedIds.value, task.task_id]
  }
}

function toggleAllDeletable(): void {
  if (bulkBusy.value) return
  bulkNotice.value = null
  const deletableIds = deletableTasks.value.map((task) => task.task_id)
  if (allDeletableSelected.value) {
    selectedIds.value = selectedIds.value.filter((taskId) => !deletableIds.includes(taskId))
  } else {
    selectedIds.value = Array.from(new Set([...selectedIds.value, ...deletableIds]))
  }
}

async function cancel(task: Task): Promise<void> {
  bulkNotice.value = null
  busyId.value = task.task_id
  actionError.value = null
  try {
    await v2Api.cancelTask(task.task_id)
    await load(page.value)
  } catch (cause) {
    actionError.value = { taskId: task.task_id, message: apiErrorMessage(cause, '取消失败') }
  } finally {
    busyId.value = ''
  }
}

async function retry(task: Task): Promise<void> {
  bulkNotice.value = null
  busyId.value = task.task_id
  actionError.value = null
  try {
    await v2Api.retryTask(task.task_id, [])
    await load(page.value)
  } catch (cause) {
    actionError.value = { taskId: task.task_id, message: apiErrorMessage(cause, '重试失败') }
  } finally {
    busyId.value = ''
  }
}

async function remove(task: Task): Promise<void> {
  bulkNotice.value = null
  const runNote = task.plan_run_id
    ? '这是测试计划运行产生的任务，删除后该次运行的结果中将不再包含它。'
    : ''
  if (!window.confirm(`删除这个任务？任务记录、指标样本与证据将一并删除，操作后无法恢复。${runNote}`)) return
  busyId.value = task.task_id
  actionError.value = null
  try {
    await v2Api.deleteTask(task.task_id)
    const remaining = Math.max(0, (data.value?.total ?? 1) - 1)
    const targetPage = Math.min(page.value, Math.max(1, Math.ceil(remaining / PAGE_SIZE)))
    if (targetPage !== page.value) {
      page.value = targetPage
      await router.replace({ query: { ...route.query, page: String(targetPage) } })
    }
    await load(targetPage)
  } catch (cause) {
    actionError.value = { taskId: task.task_id, message: apiErrorMessage(cause, '删除失败') }
  } finally {
    busyId.value = ''
  }
}

async function removeSelected(): Promise<void> {
  const selected = selectedTasks.value
  if (selected.length === 0 || bulkBusy.value) return
  const planRunCount = selected.filter((task) => task.plan_run_id).length
  const runNote = planRunCount
    ? `其中 ${planRunCount} 个来自计划运行，删除后对应运行记录中将不再包含这些任务。`
    : ''
  if (
    !window.confirm(
      `删除选中的 ${selected.length} 个任务？任务记录、指标样本与证据将一并删除，操作后无法恢复。${runNote}`,
    )
  ) {
    return
  }
  bulkBusy.value = true
  actionError.value = null
  bulkNotice.value = null
  try {
    const result = await v2Api.deleteTasks(selected.map((task) => task.task_id))
    selectedIds.value = result.failed.map((failure) => failure.task_id)
    if (result.deleted_task_ids.length > 0) {
      const remaining = Math.max(0, (data.value?.total ?? selected.length) - result.deleted_task_ids.length)
      const targetPage = Math.min(page.value, Math.max(1, Math.ceil(remaining / PAGE_SIZE)))
      if (targetPage !== page.value) {
        page.value = targetPage
        await router.replace({ query: { ...route.query, page: String(targetPage) } })
      }
      await load(targetPage)
    }
    if (result.failed.length > 0) {
      const reason = result.failed[0]?.message || '部分任务未删除。'
      bulkNotice.value = {
        tone: result.deleted_task_ids.length > 0 ? 'warn' : 'fail',
        text: `${result.deleted_task_ids.length > 0 ? `已删除 ${result.deleted_task_ids.length} 个任务，` : ''}${result.failed.length} 个未删除。${reason}`,
      }
    } else {
      bulkNotice.value = { tone: 'ok', text: `已删除 ${result.deleted_task_ids.length} 个任务。` }
    }
  } catch (cause) {
    bulkNotice.value = { tone: 'fail', text: apiErrorMessage(cause, '批量删除失败') }
  } finally {
    bulkBusy.value = false
  }
}

function refresh(): void {
  bulkNotice.value = null
  void load(page.value)
}

function applyRoutePage(): void {
  const target = readPage()
  if (target !== page.value || data.value === null) {
    bulkNotice.value = null
    page.value = target
    void load(target)
  }
}

watch(() => route.query.page, applyRoutePage)
onMounted(applyRoutePage)
</script>

<template>
  <header class="page-head">
    <div>
      <h1>测试任务</h1>
      <p class="page-subtitle">每次创建的测试都会列在这里，可查看执行状态、结果完整率与最近一次汇总；可取消、重试失败目标，或删除已经结束的任务。</p>
    </div>
    <div class="page-head-actions">
      <button class="btn btn--secondary" type="button" :disabled="loading || bulkBusy" @click="refresh">{{ loading ? '刷新中' : '刷新' }}</button>
      <router-link class="btn btn--primary" to="/tasks/new">新建任务</router-link>
    </div>
  </header>

  <StateNotice v-if="error && !data" kind="error" title="任务列表读取失败" :message="apiErrorMessage(error)" :detail="apiErrorDetail(error)">
    <button class="btn btn--primary btn--sm" type="button" @click="refresh">重试</button>
  </StateNotice>
  <StateNotice v-else-if="loading && !data" kind="loading" title="正在读取任务列表" />

  <template v-else-if="data">
    <StateNotice v-if="error" kind="error" title="刷新失败，当前显示上一次成功结果" :message="apiErrorMessage(error)" :detail="apiErrorDetail(error)" compact>
      <button class="btn btn--secondary btn--sm" type="button" @click="refresh">重试</button>
    </StateNotice>

    <section v-if="tasks.length === 0" class="state-panel">
      <h2>还没有测试任务</h2>
      <p>创建第一个任务后，这里会显示执行状态、完整率与视频播放汇总。任务结束后点进详情可以看每个目标的结果与失败原因。</p>
      <div class="empty-actions">
        <router-link class="btn btn--primary" to="/tasks/new">新建第一个任务</router-link>
        <button class="btn btn--secondary" type="button" @click="openGuide('create')">查看使用说明</button>
      </div>
    </section>

    <section v-else class="panel panel-pad" aria-label="任务列表">
      <div class="task-bulk-bar" role="group" aria-label="批量删除任务">
        <label class="task-select-all">
          <input
            type="checkbox"
            :checked="allDeletableSelected"
            :disabled="deletableTasks.length === 0 || bulkBusy"
            @change="toggleAllDeletable"
          />
          <span>全选本页可删除任务（{{ deletableTasks.length }}）</span>
        </label>
        <span class="task-bulk-status" role="status">
          {{ selectedTasks.length > 0 ? `已选 ${selectedTasks.length} 个任务` : '勾选后可一次删除多个已结束任务' }}
        </span>
        <button
          class="btn btn--danger btn--sm"
          type="button"
          :disabled="selectedTasks.length === 0 || bulkBusy"
          @click="removeSelected"
        >
          {{ bulkBusy ? '删除中…' : selectedTasks.length > 0 ? `删除所选（${selectedTasks.length}）` : '删除所选' }}
        </button>
      </div>
      <p
        v-if="bulkNotice"
        class="inline-note task-bulk-notice"
        :data-tone="bulkNotice.tone"
        :role="bulkNotice.tone === 'ok' ? 'status' : 'alert'"
      >
        {{ bulkNotice.text }}
      </p>
      <div class="table-scroll">
        <table class="data-table task-table">
          <caption class="sr-only">测试任务列表</caption>
          <thead>
            <tr>
              <th scope="col">任务</th>
              <th scope="col">类型 / 模式</th>
              <th scope="col">状态</th>
              <th scope="col">完整率</th>
              <th scope="col">执行</th>
              <th scope="col">视频播放</th>
              <th scope="col">创建时间</th>
              <th scope="col"><span class="sr-only">操作</span></th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="task in tasks" :key="task.task_id">
              <td data-label="任务">
                <div class="task-cell">
                  <input
                    class="task-check"
                    type="checkbox"
                    :checked="selectedSet.has(task.task_id)"
                    :disabled="!canDelete(task) || bulkBusy || busyId === task.task_id"
                    :title="canDelete(task) ? '选择任务' : '任务结束后可删除'"
                    :aria-label="`选择任务 ${task.task_id}`"
                    @change="toggleTask(task)"
                  />
                  <div class="task-cell-body">
                    <router-link class="mono task-id-link" :to="{ name: 'TaskDetail', params: { id: task.task_id } }">{{ task.task_id }}</router-link>
                    <small>{{ task.target_count }} 个目标 · 重复 {{ task.repeat_count }} 次 · 最多执行 {{ task.max_attempts }} 次</small>
                  </div>
                </div>
              </td>
              <td data-label="类型 / 模式">{{ TASK_TYPE_LABELS[task.task_type] }} · {{ modeLabel(task.mode) }}模式</td>
              <td data-label="状态">
                <StatusPill :tone="taskStatusTone(task.status)" :label="TASK_STATUS_LABELS[task.status]" />
              </td>
              <td data-label="完整率">
                <span class="num">{{ formatCoverage(task.completeness.numerator, task.completeness.denominator, task.completeness.rate) }}</span>
                <div class="meter" :data-tone="task.completeness.rate === 1 ? undefined : task.completeness.rate === null ? 'fail' : 'warn'" aria-hidden="true">
                  <span :style="{ width: `${(task.completeness.rate ?? 0) * 100}%` }"></span>
                </div>
              </td>
              <td data-label="执行">
                <span class="num">结束 {{ task.execution.completed }} · 失败 {{ task.execution.failed }}</span>
                <small>取消 {{ task.execution.cancelled }} · 运行中 {{ task.execution.running }} · 未开始 {{ task.execution.not_started }}</small>
              </td>
              <td data-label="视频播放">
                <template v-if="task.playback">
                  <span class="num">{{ formatPercent(task.playback.rate) }}（{{ task.playback.played }}/{{ task.playback.denominator }}）</span>
                  <small>失败 {{ task.playback.failed }} · 受限 {{ task.playback.blocked }}</small>
                </template>
                <span v-else class="muted">—</span>
              </td>
              <td data-label="创建时间">
                <span class="time-text">{{ formatDateTime(task.created_at) }}</span>
                <small v-if="task.finished_at">结束 {{ formatDateTime(task.finished_at) }}</small>
              </td>
              <td data-label="操作">
                <div class="action-cell">
                  <router-link class="btn btn--secondary btn--xs" :to="{ name: 'TaskDetail', params: { id: task.task_id } }">查看</router-link>
                  <button v-if="canCancel(task)" class="btn btn--danger btn--xs" type="button" :disabled="bulkBusy || busyId === task.task_id" @click="cancel(task)">取消</button>
                  <button v-if="canRetry(task)" class="btn btn--secondary btn--xs" type="button" :disabled="bulkBusy || busyId === task.task_id" @click="retry(task)">重试失败目标</button>
                  <button v-if="canDelete(task)" class="btn btn--danger btn--xs" type="button" :disabled="bulkBusy || busyId === task.task_id" @click="remove(task)">{{ busyId === task.task_id ? '删除中' : '删除' }}</button>
                </div>
                <p v-if="actionError?.taskId === task.task_id" class="field-error" role="alert">{{ actionError.message }}</p>
              </td>
            </tr>
          </tbody>
        </table>
      </div>

      <div class="pagination">
        <span>第 {{ page }} / {{ totalPages }} 页，共 {{ data.total }} 条</span>
        <div class="row">
          <button class="btn btn--secondary btn--sm" type="button" :disabled="page <= 1 || loading" @click="goToPage(page - 1)">上一页</button>
          <button class="btn btn--secondary btn--sm" type="button" :disabled="page >= totalPages || loading" @click="goToPage(page + 1)">下一页</button>
        </div>
      </div>
    </section>
  </template>
</template>

<style scoped>
.task-id-link {
  color: var(--np-accent);
  text-decoration: underline;
  text-underline-offset: 2px;
}

.task-table td .meter {
  margin-top: 5px;
  min-width: 110px;
}

.task-bulk-bar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 10px 14px;
  margin-bottom: 14px;
  padding-bottom: 14px;
  border-bottom: 1px solid var(--np-line);
}

.task-select-all {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 13px;
  line-height: 1.5;
  color: var(--np-ink-2);
  cursor: pointer;
}

.task-select-all input,
.task-check {
  flex: none;
  width: 16px;
  height: 16px;
  min-height: 0;
  margin: 0;
  accent-color: var(--np-action);
}

.task-bulk-status {
  flex: 1 1 180px;
  font-size: 12.5px;
  color: var(--np-ink-3);
}

.task-bulk-bar .btn {
  margin-left: auto;
}

.task-bulk-notice {
  margin-bottom: 14px;
}

.task-cell {
  display: flex;
  align-items: flex-start;
  gap: 10px;
}

.task-check {
  margin-top: 3px;
}

.task-cell-body {
  min-width: 0;
}

@media (max-width: 760px) {
  .task-table thead {
    display: none;
  }

  .task-table,
  .task-table tbody,
  .task-table tr,
  .task-table td {
    display: block;
    width: 100%;
  }

  .task-table tr {
    padding: 14px 0;
    border-bottom: 1px solid var(--np-line);
  }

  .task-table tr:last-child {
    border-bottom: 0;
  }

  .task-table td {
    display: grid;
    grid-template-columns: 92px minmax(0, 1fr);
    gap: 10px;
    padding: 5px 0;
    border: 0;
    text-align: left !important;
  }

  .task-table td::before {
    color: var(--np-ink-3);
    font-size: 13px;
    line-height: 1.5;
    content: attr(data-label);
  }

  .task-table td:first-child {
    display: block;
    margin-bottom: 6px;
    padding-top: 0;
  }

  .task-table td:first-child::before {
    display: none;
  }

  .task-table td:last-child {
    display: block;
    padding-top: 10px;
  }

  .task-table td:last-child::before {
    display: none;
  }

  .task-table .action-cell {
    justify-content: flex-start;
  }

  .task-table .action-cell .btn {
    flex: 1 1 auto;
  }

  .task-bulk-bar {
    align-items: flex-start;
  }

  .task-bulk-status {
    flex-basis: 100%;
    order: 3;
  }

  .task-bulk-bar .btn {
    margin-left: auto;
  }
}
</style>
