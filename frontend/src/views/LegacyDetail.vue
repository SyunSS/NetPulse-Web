<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import { v2Api } from '@/api/v2'
import { ApiError, apiErrorDetail, apiErrorMessage } from '@/api/http'
import StateNotice from '@/components/StateNotice.vue'
import StatusPill from '@/components/StatusPill.vue'
import type { LegacyTask } from '@/types/contracts'
import { LEGACY_STATUS_LABELS, TASK_TYPE_LABELS, taskStatusTone, taskTypeLabel } from '@/utils/labels'
import { formatDateTime } from '@/utils/format'

const route = useRoute()
const legacy = ref<LegacyTask | null>(null)
const loading = ref(false)
const error = ref<unknown>(null)
const showSensitive = ref(false)
let loadSeq = 0

const taskId = computed(() => String(route.params.id ?? ''))
const resultKindLabels: Record<string, string> = {
  website_result: '网页结果',
  video_result: '视频结果',
  download_result: '下载结果',
  ping_result: '连通结果',
}

const columns = computed<string[]>(() => {
  const rows = legacy.value?.result?.rows ?? []
  const keys: string[] = []
  const seen = new Set<string>()
  for (const row of rows) {
    for (const key of Object.keys(row)) {
      if (!seen.has(key)) {
        seen.add(key)
        keys.push(key)
      }
    }
  }
  return keys
})

function maskUrls(text: string): string {
  return text.replace(/https?:\/\/[^\s"'<>]+/g, (raw) => {
    try {
      const url = new URL(raw)
      return `${url.protocol}//${url.host}（路径与查询已隐藏）`
    } catch {
      return raw
    }
  })
}

function isSensitiveColumn(column: string): boolean {
  return /user(name)?|account|login|credential|password|cookie|token|authorization/i.test(column)
}

function displayValue(value: unknown): string {
  let text: string
  if (value === null || value === undefined) text = '—'
  else if (typeof value === 'object') text = JSON.stringify(value)
  else text = String(value)
  return showSensitive.value ? text : maskUrls(text)
}

const configText = computed(() => {
  if (!legacy.value) return ''
  const value = legacy.value.config
  const text = typeof value === 'string' ? value : JSON.stringify(value, null, 2)
  return showSensitive.value ? text : maskUrls(text)
})

function errorTitle(): string {
  if (error.value instanceof ApiError && error.value.code === 'not_found') return '旧任务不存在或已删除'
  if (error.value instanceof ApiError && (error.value.status === 403 || error.value.status === 401)) return '无权访问此任务'
  return '旧任务读取失败'
}

async function load(): Promise<void> {
  const seq = ++loadSeq
  loading.value = true
  error.value = null
  try {
    const result = await v2Api.legacyTask(taskId.value)
    if (seq !== loadSeq) return
    legacy.value = result
  } catch (cause) {
    if (seq !== loadSeq) return
    error.value = cause
  } finally {
    if (seq === loadSeq) loading.value = false
  }
}

watch(taskId, () => {
  legacy.value = null
  void load()
}, { immediate: true })
</script>

<template>
  <header class="page-head">
    <div>
      <h1>旧任务详情（只读）</h1>
      <p class="page-subtitle"><span class="mono">{{ taskId }}</span> · 只读记录，字段保持旧表原值。</p>
    </div>
    <div class="page-head-actions">
      <router-link class="btn btn--ghost" to="/legacy">返回旧任务</router-link>
      <label class="field-check">
        <input v-model="showSensitive" type="checkbox" />
        <span>显示原始 URL、账号、配置与日志</span>
      </label>
    </div>
  </header>

  <StateNotice v-if="error && !legacy" kind="error" :title="errorTitle()" :message="apiErrorMessage(error)" :detail="apiErrorDetail(error)">
    <button class="btn btn--primary btn--sm" type="button" @click="load">重试</button>
  </StateNotice>
  <StateNotice v-else-if="loading && !legacy" kind="loading" title="正在读取旧任务详情" />

  <template v-else-if="legacy">
    <p class="inline-note" data-tone="warn">只读记录。汇总方式为旧聚合结果；重试记录不可见；重复次数：{{ legacy.semantics.repeat_count ?? '未记录' }}。旧记录不参与新的总览、计划运行与导出。</p>

    <section class="panel panel-pad mt-16" aria-label="旧任务元数据">
      <div class="row-between">
        <div>
          <h2 class="section-title">旧任务元数据</h2>
          <p class="field-help">只读结果按旧任务记录返回。</p>
        </div>
        <StatusPill :tone="taskStatusTone(legacy.status)" :label="LEGACY_STATUS_LABELS[legacy.status] ?? legacy.status" />
      </div>
      <div class="task-meta-grid mt-16">
        <div class="fact"><span class="fact-name">旧任务 ID</span><span class="fact-value mono" style="font-size:12.5px">{{ legacy.legacy_task_id }}</span></div>
        <div class="fact"><span class="fact-name">类型</span><span class="fact-value">{{ TASK_TYPE_LABELS[legacy.task_type] ?? taskTypeLabel(legacy.task_type) }}</span></div>
        <div class="fact"><span class="fact-name">创建时间</span><span class="fact-value" style="font-size:13px;font-weight:400">{{ formatDateTime(legacy.created_at) }}</span></div>
        <div class="fact"><span class="fact-name">开始 / 结束</span><span class="fact-value" style="font-size:13px;font-weight:400">{{ formatDateTime(legacy.started_at) }} / {{ formatDateTime(legacy.finished_at) }}</span></div>
      </div>
    </section>

    <section class="panel panel-pad mt-16" aria-labelledby="legacy-result-title">
      <h2 id="legacy-result-title" class="section-title">旧结果</h2>
      <p class="field-help">旧任务结果按原始行展示；不做指标推断、补零或重试还原。</p>
      <template v-if="legacy.result">
        <p class="inline-note mt-16">结果类型：{{ resultKindLabels[legacy.result.kind] ?? legacy.result.kind }}（{{ legacy.result.kind }}） · 行数 {{ legacy.result.rows.length }}</p>
        <div v-if="legacy.result.rows.length > 0 && columns.length > 0" class="table-scroll mt-16">
          <table class="data-table legacy-result-table">
            <caption class="sr-only">旧结果行</caption>
            <thead>
              <tr><th v-for="column in columns" :key="column" scope="col">{{ column }}</th></tr>
            </thead>
            <tbody>
              <tr v-for="(row, rowIndex) in legacy.result.rows" :key="rowIndex">
                <td v-for="column in columns" :key="column">{{ isSensitiveColumn(column) && !showSensitive ? '已隐藏（敏感字段）' : displayValue(row[column]) }}</td>
              </tr>
            </tbody>
          </table>
        </div>
        <p v-else class="muted mt-16">旧结果没有可展示的行。</p>
      </template>
      <p v-else class="muted mt-16">旧任务没有结构化结果。</p>
    </section>

    <section class="panel panel-pad mt-16" aria-labelledby="legacy-config-title">
      <div class="row-between">
        <div>
          <h2 id="legacy-config-title" class="section-title">原始配置</h2>
          <p class="field-help">默认隐藏完整 URL、账号与日志；开启“显示原始 URL、账号、配置与日志”后显示。</p>
        </div>
      </div>
      <div v-if="!showSensitive" class="inline-note mt-16" data-tone="warn">原始配置已隐藏。</div>
      <pre v-else class="code-block mt-16">{{ configText }}</pre>
    </section>

    <section class="panel panel-pad mt-16" aria-labelledby="legacy-logs-title">
      <h2 id="legacy-logs-title" class="section-title">旧日志（{{ legacy.logs.length }}）</h2>
      <div v-if="legacy.logs.length === 0" class="muted mt-16">旧任务没有日志。</div>
      <div v-else-if="!showSensitive" class="inline-note mt-16" data-tone="warn">原始日志已隐藏（{{ legacy.logs.length }} 条）。</div>
      <ol v-else class="legacy-logs mt-16">
        <li v-for="(log, index) in legacy.logs" :key="index">
          <span class="time-text">{{ formatDateTime(log.created_at) }}</span>
          <span class="mini-tag">{{ log.level }}</span>
          <p>{{ displayValue(log.message) }}</p>
        </li>
      </ol>
    </section>
  </template>
</template>

<style scoped>
.section-title {
  font-size: 20px;
  font-weight: 600;
  line-height: 1.4;
}

.legacy-result-table {
  min-width: 640px;
}

.legacy-logs {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.legacy-logs li {
  display: grid;
  grid-template-columns: auto auto minmax(0, 1fr);
  align-items: start;
  gap: 8px;
  padding: 8px 10px;
  border-radius: var(--np-r-md);
  background: var(--np-surface-2);
  font-size: 13px;
  line-height: 1.55;
}

.legacy-logs p {
  grid-column: 1 / -1;
  word-break: break-word;
}

@media (max-width: 760px) {
  .legacy-logs li {
    grid-template-columns: 1fr;
  }
}
</style>
