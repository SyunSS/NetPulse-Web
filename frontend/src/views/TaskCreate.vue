<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { v2Api } from '@/api/v2'
import { apiErrorDetail, apiErrorMessage } from '@/api/http'
import StateNotice from '@/components/StateNotice.vue'
import type { CreateTaskRequest, MetricsCatalog, Mode, TaskType } from '@/types/contracts'
import { SOURCE_KIND_LABELS, TASK_TYPE_LABELS } from '@/utils/labels'
import { validateTarget } from '@/utils/targets'
import { openGuide } from '@/utils/guide'

const router = useRouter()

const TASK_TYPES: TaskType[] = ['website', 'video', 'download', 'ping']
const MODE_DESCRIPTIONS: Record<Mode, string> = {
  quick: '采集窗口较短，只取基础指标。适合日常巡检、先确认能不能打开。',
  full: '采集窗口完整，覆盖该模式全部指标。适合复核问题、留存证据与汇报。',
}

const taskType = ref<TaskType>('website')
const mode = ref<Mode>('quick')
const repeatCount = ref(1)
const maxAttempts = ref(1)
const targetsText = ref('')
const selectedMetricIds = ref<string[]>([])
const catalog = ref<MetricsCatalog | null>(null)
const catalogLoading = ref(false)
const catalogError = ref<unknown>(null)
const importNotice = ref<{ tone: 'ok' | 'fail'; text: string } | null>(null)
const submitError = ref<unknown>(null)
const submitting = ref(false)

const targetEntries = computed(() => {
  return targetsText.value
    .split(/\r?\n/)
    .map((line, index) => ({ line: index + 1, value: line.trim() }))
    .filter((entry) => entry.value.length > 0)
})

const targetValidation = computed(() => {
  const issues: Array<{ line: number; value: string; reason: string }> = []
  const valid: string[] = []
  const seen = new Set<string>()
  for (const entry of targetEntries.value) {
    const reason = validateTarget(taskType.value, entry.value)
    if (reason) {
      issues.push({ line: entry.line, value: entry.value, reason })
      continue
    }
    if (seen.has(entry.value)) {
      issues.push({ line: entry.line, value: entry.value, reason: '目标重复；同一目标请使用重复次数。' })
      continue
    }
    seen.add(entry.value)
    valid.push(entry.value)
  }
  return { issues, valid, total: targetEntries.value.length }
})

const modePolicy = computed(() => {
  if (!catalog.value) return null
  return catalog.value.modes.find((policy) => policy.mode === `${taskType.value}.${mode.value}`) ?? null
})

const availableMetrics = computed(() => {
  if (!catalog.value || !modePolicy.value) return []
  const byId = new Map(catalog.value.metrics.map((definition) => [definition.metric_id, definition]))
  return modePolicy.value.metric_ids
    .map((metricId) => byId.get(metricId))
    .filter((definition): definition is NonNullable<typeof definition> => definition !== undefined)
})

const canSubmit = computed(() => {
  return (
    !submitting.value &&
    targetValidation.value.issues.length === 0 &&
    targetValidation.value.valid.length > 0 &&
    repeatCount.value >= 1 &&
    repeatCount.value <= 100 &&
    maxAttempts.value >= 1 &&
    maxAttempts.value <= 100 &&
    (catalog.value === null || selectedMetricIds.value.length > 0)
  )
})

function setDefaultMetrics(): void {
  selectedMetricIds.value = availableMetrics.value.map((definition) => definition.metric_id)
}

watch([taskType, mode], () => {
  if (catalog.value) setDefaultMetrics()
})

async function loadCatalog(): Promise<void> {
  catalogLoading.value = true
  catalogError.value = null
  try {
    catalog.value = await v2Api.metrics()
    setDefaultMetrics()
  } catch (cause) {
    catalogError.value = cause
  } finally {
    catalogLoading.value = false
  }
}

function parseJsonTargets(text: string): { items: string[] | null; error: string } {
  let parsed: unknown
  try {
    parsed = JSON.parse(text)
  } catch {
    return { items: null, error: 'JSON 文件无法解析。' }
  }
  if (Array.isArray(parsed) && parsed.every((item) => typeof item === 'string')) {
    return { items: parsed as string[], error: '' }
  }
  if (parsed && typeof parsed === 'object' && Array.isArray((parsed as { targets?: unknown }).targets)) {
    const items = (parsed as { targets: unknown[] }).targets
    if (items.every((item) => typeof item === 'string')) return { items: items as string[], error: '' }
  }
  return { items: null, error: 'JSON 需要是字符串数组，或包含 targets 字符串数组的对象。' }
}

async function onFileSelected(event: Event): Promise<void> {
  const input = event.target as HTMLInputElement
  const file = input.files?.[0]
  input.value = ''
  if (!file) return
  if (file.size > 512 * 1024) {
    importNotice.value = { tone: 'fail', text: '文件超过 512 KiB，未读取。' }
    return
  }
  try {
    const text = await file.text()
    const trimmed = text.trim()
    let items: string[]
    if (file.name.toLowerCase().endsWith('.json') || trimmed.startsWith('[') || trimmed.startsWith('{')) {
      const parsed = parseJsonTargets(trimmed)
      if (!parsed.items) {
        importNotice.value = { tone: 'fail', text: parsed.error }
        return
      }
      items = parsed.items
    } else {
      items = trimmed.split(/\r?\n/)
    }
    const normalized = items.map((item) => item.trim()).filter((item) => item.length > 0)
    if (normalized.length === 0) {
      importNotice.value = { tone: 'fail', text: '文件中没有可用目标。' }
      return
    }
    targetsText.value = normalized.join('\n')
    importNotice.value = {
      tone: 'ok',
      text: `已导入 ${normalized.length} 个目标（${file.name}）。导入内容已写入目标文本框，校验结果实时显示在下文。`,
    }
  } catch {
    importNotice.value = { tone: 'fail', text: '文件读取失败。' }
  }
}

async function submit(): Promise<void> {
  if (!canSubmit.value) return
  submitting.value = true
  submitError.value = null
  try {
    const request: CreateTaskRequest = {
      task_type: taskType.value,
      mode: mode.value,
      targets: targetValidation.value.valid,
      repeat_count: repeatCount.value,
      max_attempts: maxAttempts.value,
      ...(catalog.value ? { metric_ids: selectedMetricIds.value } : {}),
    }
    const detail = await v2Api.createTask(request)
    await router.push({ name: 'TaskDetail', params: { id: detail.task.task_id } })
  } catch (cause) {
    submitError.value = cause
  } finally {
    submitting.value = false
  }
}

onMounted(() => {
  void loadCatalog()
})
</script>

<template>
  <header class="page-head">
    <div>
      <h1>新建任务</h1>
      <p class="page-subtitle">选好类型与模式，填入公开可访问的目标，创建后立即开始测试并进入任务详情。</p>
    </div>
    <div class="page-head-actions">
      <button class="btn btn--ghost" type="button" @click="openGuide('create')">填写说明</button>
      <router-link class="btn btn--ghost" to="/tasks">返回任务列表</router-link>
    </div>
  </header>

  <section class="inline-guide" aria-label="如何开始">
    <p><strong>第一次测试？</strong>不确定时保持默认即可：先选「网页打开」和「快速模式」，填入一个公开网址创建任务。</p>
    <div class="inline-guide-actions">
      <button class="btn btn--secondary btn--sm" type="button" @click="openGuide('create')">查看使用说明</button>
    </div>
  </section>

  <form class="panel panel-pad" aria-label="新建测试任务" @submit.prevent="submit">
    <ol class="task-create-steps" aria-label="创建任务的四个步骤">
      <li><b>1</b><span>选类型与模式</span></li>
      <li><b>2</b><span>填目标或导入文件</span></li>
      <li><b>3</b><span>确认采集指标</span></li>
      <li><b>4</b><span>创建并开始测试</span></li>
    </ol>

    <div class="form-grid mt-16">
      <label class="field" for="task-type">
        <span class="field-label">测试类型</span>
        <span class="select-wrap">
          <select id="task-type" v-model="taskType" :disabled="submitting">
            <option v-for="type in TASK_TYPES" :key="type" :value="type">{{ TASK_TYPE_LABELS[type] }}</option>
          </select>
        </span>
        <span class="field-help">{{ taskType === 'ping' ? '检查主机或地址是否可达，记录丢包率与平均往返耗时。' : taskType === 'video' ? '检查视频能否起播、起播耗时与受限提示。' : taskType === 'download' ? '检查文件能否下载、下载耗时与大小。' : '检查页面能否打开、首屏打开耗时与各段耗时。' }}</span>
      </label>

      <fieldset class="field mode-field">
        <legend class="field-label">测试模式</legend>
        <div class="mode-choices">
          <label v-for="candidate in (['quick', 'full'] as const)" :key="candidate" class="mode-choice" :class="{ 'is-selected': mode === candidate }">
            <input v-model="mode" type="radio" name="task-mode" :value="candidate" :disabled="submitting" />
            <span class="mode-choice-body">
              <strong>{{ candidate === 'quick' ? '快速模式' : '完整模式' }}</strong>
              <small>{{ MODE_DESCRIPTIONS[candidate] }}</small>
              <small class="mode-usecase">{{ candidate === 'quick' ? '适合：日常巡检、先发现问题。' : '适合：复核问题、对外汇报。' }}</small>
            </span>
          </label>
        </div>
      </fieldset>

      <label class="field" for="repeat-count">
        <span class="field-label">重复次数</span>
        <input id="repeat-count" v-model.number="repeatCount" type="number" min="1" max="100" step="1" :disabled="submitting" />
        <span class="field-help">同一个目标重复测试几次（1–100），用于多次采样；同一目标只写一行。</span>
      </label>
      <label class="field" for="max-attempts">
        <span class="field-label">最多执行次数</span>
        <input id="max-attempts" v-model.number="maxAttempts" type="number" min="1" max="100" step="1" :disabled="submitting" />
        <span class="field-help">单个目标最多执行几次（1–100），包含失败后的重试；只测一次保持 1。达到上限后该目标无法在当前任务中重试，可新建复测任务，原结果会保留。</span>
      </label>

      <div class="field field--wide">
        <label class="field-label" for="targets">目标（每行一个）</label>
        <textarea id="targets" v-model="targetsText" :disabled="submitting" spellcheck="false" :placeholder="taskType === 'ping' ? 'example.com\n192.0.2.10' : 'https://example.com/page\nhttps://example.org/video'"></textarea>
        <p class="field-help">
          {{ taskType === 'ping' ? 'Ping 目标必须是主机名或 IP 地址，不能包含 / 或 @。' : '网页、视频与下载目标必须是带主机名的 http(s) 绝对 URL。目标必须唯一；重复使用重复次数。' }}
        </p>
      </div>

      <div class="field field--wide import-field">
        <span class="field-label">导入目标文件</span>
        <div class="row">
          <label class="btn btn--secondary btn--sm" for="target-file">选择 .txt 或 .json 文件</label>
          <input id="target-file" class="file-input" type="file" accept=".txt,.json,text/plain,application/json" :disabled="submitting" @change="onFileSelected" />
          <span class="muted">文本按行读取；JSON 接受字符串数组或含 targets 字符串数组的对象。文件上限 512 KiB。</span>
        </div>
        <p v-if="importNotice" class="inline-note" :data-tone="importNotice.tone" role="status">{{ importNotice.text }}</p>
      </div>

      <div class="field field--wide">
        <span class="field-label">目标校验结果</span>
        <div v-if="targetEntries.length === 0" class="inline-note" role="status">在下方填入目标后，这里会逐个校验格式与重复情况。</div>
        <div v-else-if="targetValidation.issues.length === 0" class="inline-note" data-tone="ok" role="status">
          共 {{ targetValidation.valid.length }} 个目标，校验通过。
        </div>
        <div v-else class="inline-note" data-tone="fail" role="alert">
          <p>共 {{ targetValidation.total }} 行，{{ targetValidation.issues.length }} 个问题；修正后才能创建任务。</p>
          <ul class="issue-list">
            <li v-for="issue in targetValidation.issues" :key="`${issue.line}-${issue.value}`">第 {{ issue.line }} 行：{{ issue.reason }}（{{ issue.value }}）</li>
          </ul>
        </div>
      </div>
    </div>

    <div class="divider"></div>

    <section aria-labelledby="metrics-title">
      <div class="row-between">
        <div>
          <h2 id="metrics-title" class="subhead">采集指标</h2>
          <p class="field-help">默认勾选当前模式的全部指标。取消勾选只会缩小采集范围，不改变成功率的统计口径。</p>
        </div>
        <button class="btn btn--quiet btn--sm" type="button" :disabled="availableMetrics.length === 0 || submitting" @click="setDefaultMetrics">恢复全部</button>
      </div>

      <StateNotice v-if="catalogLoading" kind="loading" title="正在读取指标" compact />
      <StateNotice v-else-if="catalogError" kind="error" title="指标读取失败" :message="apiErrorMessage(catalogError)" :detail="apiErrorDetail(catalogError)" compact>
        <button class="btn btn--secondary btn--sm" type="button" @click="loadCatalog">重试</button>
        <p class="field-help">仍可创建任务，由后端按模式默认值选择指标。</p>
      </StateNotice>
      <div v-else-if="availableMetrics.length === 0" class="inline-note" data-tone="warn">当前模式没有可选指标。</div>
      <div v-else class="metric-grid" role="group" aria-labelledby="metrics-title">
        <label v-for="definition in availableMetrics" :key="definition.metric_id" class="metric-choice">
          <input v-model="selectedMetricIds" type="checkbox" :value="definition.metric_id" :disabled="submitting" />
          <span :title="definition.metric_id">
            <strong>{{ definition.label }}</strong>
            <small>单位：{{ definition.unit }} · 来源：{{ SOURCE_KIND_LABELS[definition.source_kind] }}<template v-if="definition.nullable"> · 可能没有数值</template></small>
          </span>
        </label>
      </div>
    </section>

    <StateNotice v-if="submitError" kind="error" class="mt-16" title="任务创建失败" :message="apiErrorMessage(submitError)" :detail="apiErrorDetail(submitError)" />

    <div class="form-actions">
      <button class="btn btn--primary" type="submit" :disabled="!canSubmit">{{ submitting ? '正在创建任务' : '创建并开始测试' }}</button>
      <span v-if="targetValidation.issues.length > 0" class="field-error" role="alert">请先修正目标校验问题。</span>
      <span v-else-if="catalog && selectedMetricIds.length === 0" class="field-error" role="alert">至少选择一个采集指标。</span>
      <span v-else-if="targetValidation.valid.length > 0" class="muted">将创建 {{ targetValidation.valid.length * repeatCount }} 个测试项，创建后立即开始执行，可在任务详情查看进度。</span>
    </div>
  </form>
</template>

<style scoped>
.mode-field {
  min-width: 0;
  padding: 0;
  border: 0;
}

.mode-field legend {
  padding: 0;
}

.mode-choices {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 8px;
}

.mode-choice {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  padding: 9px 11px;
  border: 1px solid var(--np-line);
  border-radius: var(--np-r-md);
  background: var(--np-surface);
  cursor: pointer;
}

.mode-choice.is-selected {
  border-color: var(--np-accent);
  background: var(--np-accent-tint);
}

.mode-choice input {
  flex: none;
  width: 16px;
  height: 16px;
  min-height: 0;
  margin-top: 3px;
  accent-color: var(--np-action);
}

.mode-choice-body {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
}

.mode-choice-body strong {
  font-size: 14px;
}

.mode-choice-body small {
  font-size: 12px;
  line-height: 1.45;
  color: var(--np-ink-3);
}

.file-input {
  position: absolute;
  width: 1px;
  height: 1px;
  overflow: hidden;
  clip: rect(0, 0, 0, 0);
  white-space: nowrap;
}

.import-field label[for="target-file"] {
  cursor: pointer;
}

.issue-list {
  margin-top: 6px;
  padding-left: 18px;
  list-style: disc;
  font-size: 13px;
  line-height: 1.65;
}

.subhead {
  font-size: 18px;
  font-weight: 600;
  line-height: 1.4;
}

.metric-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 8px 14px;
  margin-top: 12px;
}

.metric-choice {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  padding: 8px 10px;
  border: 1px solid var(--np-line);
  border-radius: var(--np-r-md);
  background: var(--np-surface);
  cursor: pointer;
}

.metric-choice input {
  flex: none;
  width: 16px;
  height: 16px;
  min-height: 0;
  margin-top: 3px;
  accent-color: var(--np-action);
}

.metric-choice span {
  display: flex;
  flex-direction: column;
  gap: 1px;
  min-width: 0;
}

.metric-choice strong {
  font-size: 13.5px;
  font-weight: 600;
  line-height: 1.45;
}

.metric-choice small {
  font-size: 12px;
  line-height: 1.45;
  color: var(--np-ink-3);
  word-break: break-all;
}

@media (max-width: 760px) {
  .mode-choices,
  .metric-grid {
    grid-template-columns: 1fr;
  }
}
</style>
