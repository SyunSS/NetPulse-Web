<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { v2Api, type PlanCreateInput, type PlanItemInput, type PlanUpdateInput } from '@/api/v2'
import { apiErrorDetail, apiErrorMessage, isMissingEndpoint } from '@/api/http'
import StateNotice from '@/components/StateNotice.vue'
import { usePrefsStore } from '@/stores/prefs'
import type { MetricsCatalog, Mode, PlanDetail, TaskType } from '@/types/contracts'
import { TASK_TYPE_LABELS } from '@/utils/labels'
import { parsePlanImport } from '@/utils/planImport'
import { validateTarget } from '@/utils/targets'

interface PlanItemForm {
  key: number
  taskType: TaskType
  mode: Mode
  target: string
  repeatCount: number
  maxAttempts: number
  metricIds: string[]
}

const TASK_TYPES: TaskType[] = ['website', 'video', 'download', 'ping']
const TIMEZONE_EXAMPLES = [
  'UTC',
  'Asia/Shanghai',
  'Asia/Tokyo',
  'Asia/Singapore',
  'Asia/Kolkata',
  'Europe/London',
  'Europe/Berlin',
  'America/New_York',
  'America/Los_Angeles',
  'Australia/Sydney',
]
const BATCH_PLACEHOLDER = `site:
https://example.com
https://example.org

video:
https://example.com/video/1

download:
https://example.com/file.zip

ping:
example.com
1.1.1.1:443`

const route = useRoute()
const router = useRouter()
const prefs = usePrefsStore()

const planId = computed(() => (typeof route.params.id === 'string' ? route.params.id : ''))
const editing = computed(() => planId.value.length > 0)

const name = ref('')
const enabled = ref(true)
const scheduleMode = ref<'manual' | 'scheduled'>('manual')
const cron = ref('')
const timezone = ref(prefs.timezone)
const items = ref<PlanItemForm[]>([])
const plan = ref<PlanDetail | null>(null)
const catalog = ref<MetricsCatalog | null>(null)
const catalogLoading = ref(false)
const catalogError = ref<unknown>(null)
const loadingPlan = ref(false)
const planError = ref<unknown>(null)
const submitting = ref(false)
const submitError = ref<unknown>(null)
const formIssues = ref<string[]>([])
const batchOpen = ref(false)
const batchText = ref('')
const batchMode = ref<Mode>('quick')
const batchRepeat = ref(1)
const batchMaxAttempts = ref(1)
const batchErrors = ref<string[]>([])
const batchNotice = ref('')
let nextKey = 1

const missingPlanEndpoint = computed(() => isMissingEndpoint(planError.value))
const timezoneOptions = computed(() => {
  const values = new Set(TIMEZONE_EXAMPLES)
  values.add(prefs.timezone)
  values.add(timezone.value)
  return [...values]
})

function newItem(): PlanItemForm {
  return { key: nextKey++, taskType: 'website', mode: 'quick', target: '', repeatCount: 1, maxAttempts: 1, metricIds: [] }
}

function policyFor(type: TaskType, mode: Mode) {
  if (!catalog.value) return null
  return catalog.value.modes.find((policy) => policy.mode === `${type}.${mode}`) ?? null
}

function defaultMetricIds(type: TaskType, mode: Mode): string[] {
  return policyFor(type, mode)?.metric_ids ?? []
}

function availableMetrics(item: PlanItemForm) {
  if (!catalog.value || !policyFor(item.taskType, item.mode)) return []
  const byId = new Map(catalog.value.metrics.map((definition) => [definition.metric_id, definition]))
  return defaultMetricIds(item.taskType, item.mode)
    .map((metricId) => byId.get(metricId))
    .filter((definition): definition is NonNullable<typeof definition> => definition !== undefined)
}

function normalizeItemMetrics(item: PlanItemForm): void {
  if (!catalog.value) return
  const available = defaultMetricIds(item.taskType, item.mode)
  if (item.metricIds.length === 0) {
    item.metricIds = [...available]
    return
  }
  const filtered = item.metricIds.filter((metricId) => available.includes(metricId))
  item.metricIds = filtered.length > 0 ? filtered : [...available]
}

function normalizeAllMetrics(): void {
  for (const item of items.value) normalizeItemMetrics(item)
}

function resetItemMetrics(item: PlanItemForm): void {
  item.metricIds = catalog.value ? [...defaultMetricIds(item.taskType, item.mode)] : []
}

function resetState(): void {
  name.value = ''
  enabled.value = true
  scheduleMode.value = 'manual'
  cron.value = ''
  timezone.value = prefs.timezone
  items.value = [newItem()]
  plan.value = null
  planError.value = null
  submitError.value = null
  formIssues.value = []
  batchOpen.value = false
  batchText.value = ''
  batchMode.value = 'quick'
  batchRepeat.value = 1
  batchMaxAttempts.value = 1
  batchErrors.value = []
  batchNotice.value = ''
  loadingPlan.value = false
  normalizeAllMetrics()
}

function isValidTimezone(zone: string): boolean {
  if (!zone) return false
  try {
    new Intl.DateTimeFormat('en-US', { timeZone: zone })
    return true
  } catch {
    return false
  }
}

function inlineTargetError(item: PlanItemForm): string {
  if (!item.target.trim()) return ''
  return validateTarget(item.taskType, item.target.trim())
}

async function loadCatalog(): Promise<void> {
  catalogLoading.value = true
  catalogError.value = null
  try {
    catalog.value = await v2Api.metrics()
    normalizeAllMetrics()
  } catch (cause) {
    catalogError.value = cause
  } finally {
    catalogLoading.value = false
  }
}

async function loadPlan(): Promise<void> {
  loadingPlan.value = true
  planError.value = null
  try {
    const detail = await v2Api.plan(planId.value)
    plan.value = detail
    name.value = detail.plan.name
    enabled.value = detail.plan.enabled
    if (detail.plan.schedule) {
      scheduleMode.value = 'scheduled'
      cron.value = detail.plan.schedule.cron
      timezone.value = detail.plan.schedule.timezone
    } else {
      scheduleMode.value = 'manual'
      cron.value = ''
      timezone.value = prefs.timezone
    }
    items.value = detail.items.map((item) => ({
      key: nextKey++,
      taskType: item.task_type,
      mode: item.mode,
      target: item.target,
      repeatCount: item.repeat_count,
      maxAttempts: item.max_attempts,
      metricIds: [...item.metric_ids],
    }))
    normalizeAllMetrics()
  } catch (cause) {
    planError.value = cause
  } finally {
    loadingPlan.value = false
  }
}

function addItem(): void {
  if (items.value.length >= 1000) return
  const item = newItem()
  items.value.push(item)
  normalizeItemMetrics(item)
}

function toggleBatchPanel(): void {
  batchOpen.value = !batchOpen.value
  if (batchOpen.value) batchErrors.value = []
}

function fillBatchExample(): void {
  batchOpen.value = true
  batchText.value = BATCH_PLACEHOLDER
  batchErrors.value = []
  batchNotice.value = ''
}

function closeBatchPanel(): void {
  batchOpen.value = false
  batchErrors.value = []
}

function applyBatchImport(): void {
  batchErrors.value = []
  batchNotice.value = ''
  const parsed = parsePlanImport(batchText.value)
  if (parsed.errors.length > 0) {
    batchErrors.value = parsed.errors
    return
  }
  if (parsed.entries.length === 0) {
    batchErrors.value = ['没有找到目标。请按 site:、video:、download:、ping: 分区，每行填写一个目标。']
    return
  }
  const repeat = batchRepeat.value
  const attempts = batchMaxAttempts.value
  const settingIssues: string[] = []
  if (!Number.isInteger(repeat) || repeat < 1 || repeat > 100) settingIssues.push('批量导入的重复次数必须在 1–100。')
  if (!Number.isInteger(attempts) || attempts < 1 || attempts > 100) settingIssues.push('批量导入的最多执行次数必须在 1–100。')
  if (settingIssues.length > 0) {
    batchErrors.value = settingIssues
    return
  }
  const keyOf = (taskType: TaskType, target: string) => `${taskType}\u0000${target.trim()}`
  const existing = new Set(
    items.value.filter((item) => item.target.trim()).map((item) => keyOf(item.taskType, item.target)),
  )
  let skipped = 0
  const additions: PlanItemForm[] = []
  for (const entry of parsed.entries) {
    const key = keyOf(entry.taskType, entry.target)
    if (existing.has(key)) {
      skipped += 1
      continue
    }
    existing.add(key)
    additions.push({
      key: nextKey++,
      taskType: entry.taskType,
      mode: batchMode.value,
      target: entry.target,
      repeatCount: repeat,
      maxAttempts: attempts,
      metricIds: [...defaultMetricIds(entry.taskType, batchMode.value)],
    })
  }
  if (additions.length === 0) {
    batchNotice.value = `没有新增测试项，已跳过 ${skipped} 个重复目标。`
    return
  }
  const kept = items.value.filter((item) => item.target.trim().length > 0)
  if (kept.length + additions.length > 1000) {
    batchErrors.value = [`导入后共有 ${kept.length + additions.length} 个测试项，超过 1000 个上限；本次未导入。`]
    return
  }
  items.value = [...kept, ...additions]
  normalizeAllMetrics()
  batchText.value = ''
  batchOpen.value = false
  batchNotice.value = `已批量添加 ${additions.length} 个测试项${skipped > 0 ? `，跳过 ${skipped} 个重复目标` : ''}。`
}

function removeItem(index: number): void {
  if (items.value.length <= 1) return
  items.value.splice(index, 1)
}

function validateForm(): string[] {
  const issues: string[] = []
  if (!name.value.trim()) issues.push('请输入计划名称。')
  if (items.value.length === 0) issues.push('至少需要一个测试项。')
  if (items.value.length > 1000) issues.push('测试项不能超过 1000 个。')
  items.value.forEach((item, index) => {
    const label = `测试项 ${index + 1}`
    const target = item.target.trim()
    if (!target) {
      issues.push(`${label}缺少目标。`)
    } else {
      const problem = validateTarget(item.taskType, target)
      if (problem) issues.push(`${label}：${problem}`)
    }
    if (!Number.isInteger(item.repeatCount) || item.repeatCount < 1 || item.repeatCount > 100) {
      issues.push(`${label}的重复次数必须在 1–100。`)
    }
    if (!Number.isInteger(item.maxAttempts) || item.maxAttempts < 1 || item.maxAttempts > 100) {
      issues.push(`${label}的最多执行次数必须在 1–100。`)
    }
    if (catalog.value && item.metricIds.length === 0) {
      issues.push(`${label}至少选择一个指标。`)
    }
  })
  if (scheduleMode.value === 'scheduled') {
    const parts = cron.value.trim().split(/\s+/).filter((part) => part.length > 0)
    if (parts.length < 5 || parts.length > 7) {
      issues.push('运行时间规则需要 5、6 或 7 段，例如 0 9 * * 1-5。')
    }
    if (!isValidTimezone(timezone.value.trim())) {
      issues.push('时区必须是有效的 IANA 名称，例如 Asia/Shanghai。')
    }
  }
  return issues
}

function buildItemsPayload(): PlanItemInput[] {
  return items.value.map((item) => {
    const payload: PlanItemInput = {
      task_type: item.taskType,
      mode: item.mode,
      target: item.target.trim(),
      repeat_count: item.repeatCount,
      max_attempts: item.maxAttempts,
    }
    if (item.metricIds.length > 0) payload.metric_ids = [...item.metricIds]
    return payload
  })
}

async function submit(): Promise<void> {
  formIssues.value = validateForm()
  if (formIssues.value.length > 0) return
  submitting.value = true
  submitError.value = null
  const schedule = scheduleMode.value === 'scheduled'
    ? { cron: cron.value.trim(), timezone: timezone.value.trim() }
    : null
  try {
    if (editing.value) {
      const request: PlanUpdateInput = { name: name.value.trim(), enabled: enabled.value, schedule, items: buildItemsPayload() }
      await v2Api.updatePlan(planId.value, request)
    } else {
      const request: PlanCreateInput = { name: name.value.trim(), enabled: enabled.value, schedule, items: buildItemsPayload() }
      await v2Api.createPlan(request)
    }
    await router.push({ name: 'Plans' })
  } catch (cause) {
    submitError.value = cause
  } finally {
    submitting.value = false
  }
}

watch(planId, () => {
  resetState()
  if (editing.value) void loadPlan()
}, { immediate: true })

onMounted(() => {
  void loadCatalog()
})
</script>

<template>
  <header class="page-head">
    <div>
      <h1>{{ editing ? '编辑计划' : '新建计划' }}</h1>
      <p class="page-subtitle">计划是一组可重复执行的测试项：保存后可以立即手动运行；启用后会按设定时间自动执行，每次运行都有独立记录。</p>
    </div>
    <div class="page-head-actions">
      <router-link class="btn btn--ghost" to="/plans">返回计划列表</router-link>
    </div>
  </header>

  <StateNotice v-if="planError && !plan" :kind="missingPlanEndpoint ? 'missing' : 'error'" :title="missingPlanEndpoint ? '计划功能当前不可用' : '计划读取失败'" :message="apiErrorMessage(planError)" :detail="apiErrorDetail(planError)">
    <button class="btn btn--primary btn--sm" type="button" @click="loadPlan">重试</button>
  </StateNotice>
  <StateNotice v-else-if="loadingPlan && !plan" kind="loading" title="正在读取计划" />

  <template v-else-if="!editing || plan">
    <form class="panel panel-pad" aria-label="计划表单" @submit.prevent="submit">
      <section aria-labelledby="plan-basic-title">
        <h2 id="plan-basic-title" class="section-title">基本信息</h2>
        <div class="form-grid mt-16">
          <label class="field" for="plan-name">
            <span class="field-label">计划名称</span>
            <input id="plan-name" v-model="name" type="text" :disabled="submitting" placeholder="例如：工作日首页质量巡检" />
          </label>
          <div class="field">
            <span class="field-label">状态</span>
            <label class="field-check">
              <input v-model="enabled" type="checkbox" :disabled="submitting" />
              <span>启用计划（停用后不再按设定时间运行，仍可手动运行）</span>
            </label>
          </div>
        </div>
      </section>

      <hr class="divider" />

      <section aria-labelledby="plan-schedule-title">
        <h2 id="plan-schedule-title" class="section-title">运行时间</h2>
        <fieldset class="field schedule-field">
          <legend class="field-label">运行方式</legend>
          <div class="choice-grid">
            <label class="choice-card" :class="{ 'is-selected': scheduleMode === 'manual' }">
              <input v-model="scheduleMode" type="radio" name="plan-schedule" value="manual" :disabled="submitting" />
              <span class="choice-body"><strong>仅手动运行</strong><small>保存后不自动执行，只在点击“立即运行”时运行。</small></span>
            </label>
            <label class="choice-card" :class="{ 'is-selected': scheduleMode === 'scheduled' }">
              <input v-model="scheduleMode" type="radio" name="plan-schedule" value="scheduled" :disabled="submitting" />
              <span class="choice-body"><strong>定时运行</strong><small>按设定时间自动运行，时间按所选时区计算。</small></span>
            </label>
          </div>
        </fieldset>

        <div v-if="scheduleMode === 'scheduled'" class="form-grid mt-16">
          <label class="field" for="plan-cron">
            <span class="field-label">运行时间规则</span>
            <input id="plan-cron" v-model="cron" type="text" :disabled="submitting" placeholder="0 9 * * 1-5" spellcheck="false" />
            <span class="field-help">按 5、6 或 7 段填写。示例：0 9 * * 1-5 表示工作日 09:00。</span>
          </label>
          <label class="field" for="plan-timezone">
            <span class="field-label">时区</span>
            <input id="plan-timezone" v-model="timezone" type="text" list="plan-timezone-list" :disabled="submitting" placeholder="Asia/Shanghai" />
            <datalist id="plan-timezone-list">
              <option v-for="zone in timezoneOptions" :key="zone" :value="zone"></option>
            </datalist>
            <span class="field-help">例如 Asia/Shanghai、UTC；运行时间按该时区计算。</span>
          </label>
        </div>
      </section>

      <hr class="divider" />

      <section aria-labelledby="plan-items-title">
        <div class="row-between">
          <div>
            <h2 id="plan-items-title" class="section-title">测试项（{{ items.length }}）</h2>
            <p class="field-help">至少 1 项，最多 1000 项。保存时提交完整测试项列表并替换现有列表。</p>
          </div>
          <div class="row batch-toolbar">
            <button class="btn btn--secondary btn--sm" type="button" :disabled="submitting || items.length >= 1000" :aria-expanded="batchOpen" aria-controls="batch-import-panel" @click="toggleBatchPanel">批量添加</button>
            <button class="btn btn--secondary btn--sm" type="button" :disabled="submitting || items.length >= 1000" @click="addItem">添加测试项</button>
          </div>
        </div>

        <p v-if="batchNotice" class="inline-note batch-notice" data-tone="ok" role="status">{{ batchNotice }}</p>
        <section v-if="batchOpen" id="batch-import-panel" class="batch-panel" aria-labelledby="batch-import-title">
          <div class="row-between">
            <h3 id="batch-import-title" class="batch-title">文本批量添加</h3>
            <span class="field-help">导入后可继续逐项调整</span>
          </div>
          <p class="field-help">按类型分区，每行填写一个目标。类型支持 site:、video:、download:、ping:，也支持 [site] 写法；以 # 或 // 开头的行会忽略。未写分区时按 site 处理。</p>
          <div class="form-grid batch-settings">
            <label class="field" for="batch-mode">
              <span class="field-label">导入项测试模式</span>
              <span class="select-wrap">
                <select id="batch-mode" v-model="batchMode" :disabled="submitting">
                  <option value="quick">快速模式</option>
                  <option value="full">完整模式</option>
                </select>
              </span>
            </label>
            <label class="field" for="batch-repeat">
              <span class="field-label">重复次数</span>
              <input id="batch-repeat" v-model.number="batchRepeat" type="number" min="1" max="100" step="1" :disabled="submitting" />
            </label>
            <label class="field" for="batch-max-attempts">
              <span class="field-label">最多执行次数</span>
              <input id="batch-max-attempts" v-model.number="batchMaxAttempts" type="number" min="1" max="100" step="1" :disabled="submitting" />
            </label>
          </div>
          <label class="field batch-text-field" for="batch-targets">
            <span class="field-label">目标文本</span>
            <textarea id="batch-targets" v-model="batchText" rows="10" spellcheck="false" :disabled="submitting" :placeholder="BATCH_PLACEHOLDER"></textarea>
          </label>
          <div v-if="batchErrors.length > 0" class="inline-note batch-errors" data-tone="fail" role="alert">
            <p>请先修正以下问题，本次未导入任何目标：</p>
            <ul class="issue-list">
              <li v-for="(message, index) in batchErrors" :key="`${index}-${message}`">{{ message }}</li>
            </ul>
          </div>
          <div class="row batch-actions">
            <button class="btn btn--primary btn--sm" type="button" :disabled="submitting" @click="applyBatchImport">解析并添加</button>
            <button class="btn btn--secondary btn--sm" type="button" :disabled="submitting" @click="fillBatchExample">填入示例</button>
            <button class="btn btn--ghost btn--sm" type="button" :disabled="submitting" @click="closeBatchPanel">收起</button>
          </div>
        </section>

        <div class="plan-items">
          <fieldset v-for="(item, index) in items" :key="item.key" class="plan-item">
            <legend class="sr-only">测试项 {{ index + 1 }}</legend>
            <div class="row-between">
              <h3 class="plan-item-title">测试项 {{ index + 1 }}</h3>
              <button class="btn btn--quiet btn--sm" type="button" :disabled="submitting || items.length <= 1" @click="removeItem(index)">移除</button>
            </div>

            <div class="form-grid">
              <label class="field" :for="`plan-item-type-${item.key}`">
                <span class="field-label">测试类型</span>
                <span class="select-wrap">
                  <select :id="`plan-item-type-${item.key}`" v-model="item.taskType" :disabled="submitting" @change="resetItemMetrics(item)">
                    <option v-for="type in TASK_TYPES" :key="type" :value="type">{{ TASK_TYPE_LABELS[type] }}</option>
                  </select>
                </span>
              </label>
              <label class="field" :for="`plan-item-mode-${item.key}`">
                <span class="field-label">测试模式</span>
                <span class="select-wrap">
                  <select :id="`plan-item-mode-${item.key}`" v-model="item.mode" :disabled="submitting" @change="resetItemMetrics(item)">
                    <option value="quick">快速模式</option>
                    <option value="full">完整模式</option>
                  </select>
                </span>
              </label>
              <label class="field field--wide" :for="`plan-item-target-${item.key}`">
                <span class="field-label">目标</span>
                <input
                  :id="`plan-item-target-${item.key}`"
                  v-model="item.target"
                  type="text"
                  :disabled="submitting"
                  :placeholder="item.taskType === 'ping' ? 'example.com' : 'https://example.com/page'"
                  :aria-invalid="inlineTargetError(item) ? 'true' : undefined"
                  spellcheck="false"
                />
                <span v-if="inlineTargetError(item)" class="field-error" role="alert">{{ inlineTargetError(item) }}</span>
                <span v-else class="field-help">{{ item.taskType === 'ping' ? '主机名或 IP 地址，不含 / 或 @。' : '带主机名的 http(s) 绝对 URL。' }}</span>
              </label>
              <label class="field" :for="`plan-item-repeat-${item.key}`">
                <span class="field-label">重复次数</span>
                <input :id="`plan-item-repeat-${item.key}`" v-model.number="item.repeatCount" type="number" min="1" max="100" step="1" :disabled="submitting" />
              </label>
              <label class="field" :for="`plan-item-attempts-${item.key}`">
                <span class="field-label">最多执行次数</span>
                <input :id="`plan-item-attempts-${item.key}`" v-model.number="item.maxAttempts" type="number" min="1" max="100" step="1" :disabled="submitting" />
              </label>
            </div>

            <details class="details item-metrics">
              <summary>指标（已选 {{ item.metricIds.length }} / {{ availableMetrics(item).length }}）</summary>
              <div class="details-body">
                <StateNotice v-if="catalogLoading" kind="loading" title="正在读取指标" compact />
                <StateNotice v-else-if="catalogError" kind="error" title="指标读取失败" :message="apiErrorMessage(catalogError)" :detail="apiErrorDetail(catalogError)" compact>
                  <button class="btn btn--secondary btn--sm" type="button" @click="loadCatalog">重试</button>
                </StateNotice>
                <div v-else-if="availableMetrics(item).length === 0" class="inline-note" data-tone="warn">当前模式没有可选指标。</div>
                <div v-else class="metric-grid">
                  <label v-for="definition in availableMetrics(item)" :key="definition.metric_id" class="metric-choice">
                    <input v-model="item.metricIds" type="checkbox" :value="definition.metric_id" :disabled="submitting" />
                    <span><strong>{{ definition.label }}</strong><small>{{ definition.metric_id }}</small></span>
                  </label>
                </div>
              </div>
            </details>
          </fieldset>
        </div>
      </section>

      <StateNotice v-if="submitError" kind="error" class="mt-16" title="计划保存失败" :message="apiErrorMessage(submitError)" :detail="apiErrorDetail(submitError)" />

      <div v-if="formIssues.length > 0" class="inline-note mt-16" data-tone="fail" role="alert">
        <p>请先修正以下问题：</p>
        <ul class="issue-list">
          <li v-for="issue in formIssues" :key="issue">{{ issue }}</li>
        </ul>
      </div>

      <div class="form-actions">
        <button class="btn btn--primary" type="submit" :disabled="submitting">{{ submitting ? '正在保存' : editing ? '保存计划' : '创建计划' }}</button>
        <router-link class="btn btn--ghost" to="/plans">取消</router-link>
        <span class="muted">保存后返回计划列表。</span>
      </div>
    </form>
  </template>
</template>

<style scoped>
.section-title {
  font-size: 20px;
  font-weight: 600;
  line-height: 1.4;
}

.schedule-field {
  min-width: 0;
  margin-top: 12px;
  padding: 0;
  border: 0;
}

.schedule-field legend {
  padding: 0;
}

.choice-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 8px;
}

.choice-card {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  padding: 9px 11px;
  border: 1px solid var(--np-line);
  border-radius: var(--np-r-md);
  background: var(--np-surface);
  cursor: pointer;
}

.choice-card.is-selected {
  border-color: var(--np-accent);
  background: var(--np-accent-tint);
}

.choice-card input {
  flex: none;
  width: 16px;
  height: 16px;
  min-height: 0;
  margin-top: 3px;
  accent-color: var(--np-action);
}

.choice-body {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
}

.choice-body strong {
  font-size: 14px;
}

.choice-body small {
  font-size: 12px;
  line-height: 1.45;
  color: var(--np-ink-3);
}

.plan-items {
  display: flex;
  flex-direction: column;
  gap: 12px;
  margin-top: 14px;
}

.batch-toolbar {
  flex-wrap: wrap;
  justify-content: flex-end;
}

.batch-notice {
  margin-top: 12px;
}

.batch-panel {
  margin-top: 14px;
  padding: 14px 16px;
  border: 1px solid var(--np-line-strong);
  border-radius: var(--np-r-lg);
  background: var(--np-surface-2);
}

.batch-title {
  font-size: 15px;
  font-weight: 600;
  line-height: 1.4;
}

.batch-panel > .field-help {
  margin-top: 6px;
}

.batch-settings {
  grid-template-columns: repeat(3, minmax(0, 1fr));
  margin-top: 12px;
}

.batch-text-field {
  margin-top: 12px;
}

.batch-text-field textarea {
  width: 100%;
  min-height: 220px;
  font-family: var(--np-font-mono);
  font-size: 13px;
  line-height: 1.6;
  resize: vertical;
}

.batch-errors {
  margin-top: 10px;
}

.batch-actions {
  flex-wrap: wrap;
  margin-top: 12px;
}

.plan-item {
  min-width: 0;
  margin: 0;
  padding: 14px 16px;
  border: 1px solid var(--np-line-strong);
  border-radius: var(--np-r-lg);
  background: var(--np-surface);
}

.plan-item-title {
  font-size: 15px;
  font-weight: 600;
  line-height: 1.4;
}

.item-metrics {
  margin-top: 10px;
}

.metric-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 8px 14px;
}

.metric-choice {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  padding: 7px 9px;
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
  min-width: 0;
}

.metric-choice strong {
  font-size: 13.5px;
  line-height: 1.45;
}

.metric-choice small {
  font-size: 12px;
  line-height: 1.45;
  color: var(--np-ink-3);
  word-break: break-all;
}

.issue-list {
  margin-top: 6px;
  padding-left: 18px;
  list-style: disc;
  font-size: 13px;
  line-height: 1.65;
}

@media (max-width: 760px) {
  .choice-grid,
  .metric-grid,
  .batch-settings {
    grid-template-columns: 1fr;
  }

  .plan-item {
    padding: 12px;
  }
}
</style>
