<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import { v2Api, type RunExportFormat } from '@/api/v2'
import { apiErrorDetail, apiErrorMessage, isMissingEndpoint } from '@/api/http'
import StateNotice from '@/components/StateNotice.vue'
import StatusPill from '@/components/StatusPill.vue'
import type { ResultSet } from '@/types/contracts'
import { TASK_STATUS_LABELS, TASK_TYPE_LABELS, modeLabel, taskStatusTone } from '@/utils/labels'
import { formatCoverage, formatDateTime, formatInteger, formatPercent } from '@/utils/format'

const route = useRoute()
const runId = computed(() => String(route.params.id ?? ''))
const planId = computed(() => (typeof route.query.plan_id === 'string' ? route.query.plan_id : ''))
const results = ref<ResultSet | null>(null)
const loading = ref(true)
const error = ref<unknown>(null)
const exportFormat = ref<RunExportFormat>('xlsx')
const busy = ref('')
const actionError = ref<unknown>(null)

const missingEndpoint = computed(() => isMissingEndpoint(error.value))
const summary = computed(() => results.value?.summary ?? null)
const tasks = computed(() => results.value?.tasks ?? [])
const backRoute = computed(() =>
  planId.value
    ? { name: 'PlanRuns', params: { id: planId.value } }
    : { name: 'Plans' },
)

const headline = computed(() => {
  if (!summary.value) return ''
  const s = summary.value
  const parts = [`本次运行包含 ${formatInteger(tasks.value.length)} 个任务`]
  parts.push(`完整率 ${formatCoverage(s.completeness.numerator, s.completeness.denominator, s.completeness.rate)}`)
  parts.push(`执行失败 ${formatInteger(s.execution.failed)} 项`)
  if (s.playback && s.playback.denominator > 0) {
    parts.push(`视频起播成功率 ${formatPercent(s.playback.rate)}`)
  }
  return `${parts.join('，')}。`
})

async function load(): Promise<void> {
  loading.value = true
  error.value = null
  results.value = null
  try {
    results.value = await v2Api.runResults(runId.value)
  } catch (cause) {
    error.value = cause
  } finally {
    loading.value = false
  }
}

async function exportRun(): Promise<void> {
  busy.value = 'export'
  actionError.value = null
  try {
    const format = exportFormat.value
    const blob = await v2Api.runExport(runId.value, format)
    const mime: Record<RunExportFormat, string> = {
      xlsx: 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
      'xlsx-legacy': 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
      csv: 'text/csv;charset=utf-8',
      json: 'application/json;charset=utf-8',
    }
    const url = URL.createObjectURL(new Blob([blob], { type: mime[format] }))
    const link = document.createElement('a')
    link.href = url
    link.download =
      format === 'xlsx-legacy'
        ? `planrun_${planId.value.slice(0, 8) || 'plan'}_${runId.value.slice(0, 8)}.xlsx`
        : `${runId.value}.${format}`
    document.body.appendChild(link)
    link.click()
    link.remove()
    URL.revokeObjectURL(url)
  } catch (cause) {
    actionError.value = cause
  } finally {
    busy.value = ''
  }
}

watch(runId, () => {
  void load()
}, { immediate: true })
</script>

<template>
  <header class="page-head">
    <div>
      <h1>运行结果</h1>
      <p class="page-subtitle">
        这次计划运行产生的全部任务与汇总；可选择详细摘要或原版分表工作簿，也支持 csv、json 导出。
        <span class="mono run-ref">运行编号 {{ runId }}<template v-if="planId"> · 计划 {{ planId }}</template></span>
      </p>
    </div>
    <div class="page-head-actions">
      <router-link class="btn btn--ghost" :to="backRoute">返回运行记录</router-link>
      <label class="export-format">
        <span class="sr-only">导出格式</span>
        <span class="select-wrap">
          <select v-model="exportFormat" aria-label="导出格式" :disabled="busy !== ''">
            <option value="xlsx">XLSX（中文摘要）</option>
            <option value="xlsx-legacy">XLSX（原版分表）</option>
            <option value="csv">CSV</option>
            <option value="json">JSON</option>
          </select>
        </span>
      </label>
      <button class="btn btn--secondary" type="button" :disabled="busy !== '' || !results" @click="exportRun">{{ busy === 'export' ? '正在导出' : '导出结果' }}</button>
      <button class="btn btn--secondary" type="button" :disabled="loading" @click="load">{{ loading ? '刷新中' : '刷新' }}</button>
    </div>
  </header>

  <StateNotice v-if="actionError" kind="error" class="mb-16" title="导出失败" :message="apiErrorMessage(actionError)" :detail="apiErrorDetail(actionError)" />

  <StateNotice v-if="missingEndpoint" kind="missing" title="运行结果当前不可用" message="当前部署没有提供计划运行结果所需的接口。页面已按现有接口发起请求；接口可用后，本页会直接读取运行结果。">
    <button class="btn btn--secondary btn--sm" type="button" @click="load">重试</button>
  </StateNotice>

  <StateNotice v-else-if="error" kind="error" title="运行结果读取失败" :message="apiErrorMessage(error)" :detail="apiErrorDetail(error)">
    <button class="btn btn--primary btn--sm" type="button" @click="load">重试</button>
  </StateNotice>

  <StateNotice v-else-if="loading && !results" kind="loading" title="正在读取运行结果" />

  <template v-else-if="results && summary">
    <section class="panel panel-pad" aria-label="运行汇总">
      <div class="row-between">
        <div>
          <h2 class="section-title">运行汇总</h2>
          <p class="field-help">汇总取每个测试目标的最近一次执行；结果生成时间 {{ formatDateTime(results.generated_at) }}。</p>
        </div>
      </div>
      <p class="verdict-lead mt-16">{{ headline }}</p>
      <div class="task-meta-grid mt-16">
        <div class="fact"><span class="fact-name">测试项</span><span class="fact-value">{{ formatInteger(summary.execution.planned) }}<small> 项</small></span></div>
        <div class="fact"><span class="fact-name">执行失败 / 取消</span><span class="fact-value">{{ formatInteger(summary.execution.failed) }} / {{ formatInteger(summary.execution.cancelled) }}</span></div>
        <div class="fact"><span class="fact-name">完整率</span><span class="fact-value">{{ formatCoverage(summary.completeness.numerator, summary.completeness.denominator, summary.completeness.rate) }}</span></div>
        <div class="fact"><span class="fact-name">视频起播成功率</span><span class="fact-value">{{ summary.playback ? formatPercent(summary.playback.rate) : '—' }}</span></div>
      </div>
    </section>

    <StateNotice v-if="tasks.length === 0" kind="empty" class="mt-16" title="这次运行没有任务" message="运行没有产生任务，可能未配置执行器或计划没有可执行测试项。" />

    <section v-else class="panel panel-pad mt-16" aria-label="运行内任务">
      <div class="table-scroll">
        <table class="data-table run-task-table">
          <caption class="sr-only">运行内任务</caption>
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
            <tr v-for="taskResult in tasks" :key="taskResult.task.task_id">
              <td data-label="任务"><span class="mono">{{ taskResult.task.task_id }}</span></td>
              <td data-label="类型 / 模式">{{ TASK_TYPE_LABELS[taskResult.task.task_type] }} · {{ modeLabel(taskResult.task.mode) }}模式</td>
              <td data-label="状态"><StatusPill :tone="taskStatusTone(taskResult.task.status)" :label="TASK_STATUS_LABELS[taskResult.task.status]" /></td>
              <td data-label="完整率"><span class="num">{{ formatCoverage(taskResult.task.completeness.numerator, taskResult.task.completeness.denominator, taskResult.task.completeness.rate) }}</span></td>
              <td data-label="执行"><span class="num">结束 {{ taskResult.task.execution.completed }} · 失败 {{ taskResult.task.execution.failed }} · 取消 {{ taskResult.task.execution.cancelled }}</span></td>
              <td data-label="视频播放">
                <template v-if="taskResult.task.playback">{{ formatPercent(taskResult.task.playback.rate) }}（{{ taskResult.task.playback.played }}/{{ taskResult.task.playback.denominator }}）</template>
                <span v-else class="muted">—</span>
              </td>
              <td data-label="创建时间" class="time-text">{{ formatDateTime(taskResult.task.created_at) }}</td>
              <td data-label="操作">
                <div class="action-cell">
                  <router-link class="btn btn--secondary btn--xs" :to="{ name: 'TaskDetail', params: { id: taskResult.task.task_id } }">查看任务</router-link>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </section>
  </template>
</template>

<style scoped>
.run-ref {
  display: block;
  margin-top: 4px;
  font-size: 12px;
  color: var(--np-ink-3);
  word-break: break-all;
}

.mb-16 {
  margin-bottom: 16px;
}

.section-title {
  font-size: 20px;
  font-weight: 600;
  line-height: 1.4;
}

.verdict-lead {
  font-size: 18px;
}

.export-format {
  display: inline-flex;
  align-items: center;
}

.export-format select {
  width: 156px;
  height: 34px;
  padding: 0 26px 0 10px;
  font-size: 13px;
}

@media (max-width: 760px) {
  .run-task-table thead {
    display: none;
  }

  .run-task-table,
  .run-task-table tbody,
  .run-task-table tr,
  .run-task-table td {
    display: block;
    width: 100%;
  }

  .run-task-table tr {
    padding: 14px 0;
    border-bottom: 1px solid var(--np-line);
  }

  .run-task-table td {
    display: grid;
    grid-template-columns: 92px minmax(0, 1fr);
    gap: 10px;
    padding: 5px 0;
    border: 0;
    text-align: left !important;
  }

  .run-task-table td::before {
    color: var(--np-ink-3);
    font-size: 13px;
    line-height: 1.5;
    content: attr(data-label);
  }

  .run-task-table td:first-child {
    display: block;
    padding-top: 0;
  }

  .run-task-table td:first-child::before,
  .run-task-table td:last-child::before {
    display: none;
  }

  .run-task-table td:last-child {
    display: block;
    padding-top: 8px;
  }

  .run-task-table .action-cell {
    justify-content: flex-start;
  }
}
</style>
