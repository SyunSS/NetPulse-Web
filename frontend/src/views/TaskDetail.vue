<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, reactive, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { v2Api, type EventQuery, type TaskExportFormat } from '@/api/v2'
import { ApiError, apiErrorDetail, apiErrorMessage } from '@/api/http'
import DetailFold from '@/components/DetailFold.vue'
import DrilldownDrawer from '@/components/DrilldownDrawer.vue'
import LoginBrowserDialog from '@/components/LoginBrowserDialog.vue'
import StateNotice from '@/components/StateNotice.vue'
import StatusPill from '@/components/StatusPill.vue'
import TaskTargetGroupRow from '@/components/TaskTargetGroupRow.vue'
import TaskTargetDetail from '@/components/TaskTargetDetail.vue'
import TaskTargetRow from '@/components/TaskTargetRow.vue'
import {
  buildConclusion,
  classifyTarget,
  isBusinessFailure,
  summarizeTargetGroup,
  targetGroupKey,
  uniqueTargets,
  type ConclusionModel,
  type TargetGroup,
  type TargetGroupSummary,
  type TargetOutcome,
} from '@/components/taskOutcome'
import type {
  Event as StreamEvent,
  Item,
  MetricDefinition,
  ResultSet,
  TaskDetail as TaskDetailData,
} from '@/types/contracts'
import {
  EVENT_TYPE_LABELS,
  TASK_STATUS_LABELS,
  TASK_TYPE_LABELS,
  modeLabel,
  taskStatusTone,
} from '@/utils/labels'
import { formatCoverage, formatDateTime, formatInteger, formatPercent } from '@/utils/format'
import { maskTarget } from '@/utils/privacy'

const route = useRoute()
const router = useRouter()
const POLL_INTERVAL_MS = 5000
const MAX_POLLS = 60
const PAGE_SIZE = 20

const detail = ref<TaskDetailData | null>(null)
const results = ref<ResultSet | null>(null)
const events = ref<StreamEvent[]>([])
const eventCursor = ref('')
const hasMoreEvents = ref(false)
const eventError = ref<unknown>(null)
const error = ref<unknown>(null)
const resultError = ref<unknown>(null)
const refreshError = ref<unknown>(null)
const actionError = ref<unknown>(null)
const actionNotice = ref('')
const loading = ref(true)
const refreshing = ref(false)
const eventBusy = ref(false)
const busy = ref('')
const pollCount = ref(0)
const showTargets = ref(false)
const exportFormat = ref<TaskExportFormat>('xlsx')
const selectedItemIds = ref<string[]>([])
const searchText = ref('')
const expandedGroupKeys = ref<string[]>([])
const page = ref(1)
const selectedItemId = ref('')
const didLocate = ref(false)
const eventsOpen = ref(false)
const loginSavedFor = ref('')
const loginDialog = reactive<{
  open: boolean
  targetUrl: string
  platform: string | undefined
  itemId: string
}>({
  open: false,
  targetUrl: '',
  platform: undefined,
  itemId: '',
})
let pollTimer: number | null = null
let loadSeq = 0

const taskId = computed(() => String(route.params.id ?? ''))
const task = computed(() => detail.value?.task ?? results.value?.tasks[0]?.task ?? null)
const items = computed<Item[]>(() => results.value?.tasks[0]?.items ?? [])
const highlightItemId = computed(() => (typeof route.query.item === 'string' ? route.query.item : ''))
const highlightAttemptId = computed(() => (typeof route.query.attempt === 'string' ? route.query.attempt : ''))
const highlightSampleId = computed(() => (typeof route.query.sample === 'string' ? route.query.sample : ''))

const definitionMap = computed<Record<string, MetricDefinition>>(() => {
  const map: Record<string, MetricDefinition> = {}
  for (const definition of detail.value?.metric_definitions ?? []) map[definition.metric_id] = definition
  return map
})

const metricLabels = computed(() =>
  (task.value?.metric_ids ?? []).map((metricId) => definitionMap.value[metricId]?.label ?? metricId),
)

function targetText(target: string): string {
  return showTargets.value ? target : maskTarget(target)
}

function shorten(text: string, limit = 36): string {
  return text.length > limit ? `${text.slice(0, limit - 2)}…` : text
}

const itemOutcomes = computed<TargetOutcome[]>(() => {
  const current = task.value
  if (!current) return []
  return items.value.map((item) =>
    classifyTarget(item, {
      taskType: current.task_type,
      taskStatus: current.status,
      maxAttempts: current.max_attempts,
    }),
  )
})

const targetGroups = computed<TargetGroup[]>(() => {
  const groups = new Map<string, TargetGroup>()
  for (const outcome of itemOutcomes.value) {
    const key = targetGroupKey(outcome.item)
    let group = groups.get(key)
    if (!group) {
      group = {
        key,
        target: outcome.item.target,
        platform: outcome.item.platform,
        outcomes: [],
      }
      groups.set(key, group)
    }
    group.outcomes.push(outcome)
  }
  return [...groups.values()]
})

const groupSummaries = computed(() => {
  const current = task.value
  const summaries = new Map<string, TargetGroupSummary>()
  if (!current) return summaries
  for (const group of targetGroups.value) {
    summaries.set(group.key, summarizeTargetGroup(group.outcomes, current.task_type, current.status))
  }
  return summaries
})

function groupSummaryOf(group: TargetGroup): TargetGroupSummary {
  const current = task.value
  return (
    groupSummaries.value.get(group.key) ??
    summarizeTargetGroup(group.outcomes, current?.task_type ?? 'website', current?.status ?? 'queued')
  )
}

const conclusion = computed<ConclusionModel | null>(() => {
  if (!task.value || !results.value) return null
  return buildConclusion(itemOutcomes.value, task.value, targetText)
})

const normalizedSearch = computed(() => searchText.value.trim().toLowerCase())

function outcomeSearchText(outcome: TargetOutcome): string {
  return [
    outcome.item.target,
    outcome.item.platform ?? '',
    outcome.label,
    outcome.title,
    outcome.rowReason,
    outcome.keyValue ? `${outcome.keyValue.label} ${outcome.keyValue.value}` : '',
  ]
    .join('\n')
    .toLowerCase()
}

const filteredGroups = computed<TargetGroup[]>(() => {
  const query = normalizedSearch.value
  if (!query) return targetGroups.value
  return targetGroups.value.filter((group) => {
    const haystack = [group.target, group.platform ?? '', ...group.outcomes.map(outcomeSearchText)]
      .join('\n')
      .toLowerCase()
    return haystack.includes(query)
  })
})

const pageCount = computed(() => Math.max(1, Math.ceil(filteredGroups.value.length / PAGE_SIZE)))
const pagedGroups = computed(() =>
  filteredGroups.value.slice((page.value - 1) * PAGE_SIZE, page.value * PAGE_SIZE),
)
const pagedOutcomes = computed(() => pagedGroups.value.flatMap((group) => group.outcomes))

const pageSelectableIds = computed(() =>
  pagedOutcomes.value.filter((outcome) => outcome.selectable).map((outcome) => outcome.item.item_id),
)
const pageAllSelected = computed(
  () =>
    pageSelectableIds.value.length > 0 &&
    pageSelectableIds.value.every((itemId) => selectedItemIds.value.includes(itemId)),
)
const pageSomeSelected = computed(
  () =>
    !pageAllSelected.value &&
    pageSelectableIds.value.some((itemId) => selectedItemIds.value.includes(itemId)),
)

const selectedOutcome = computed(
  () => itemOutcomes.value.find((outcome) => outcome.item.item_id === selectedItemId.value) ?? null,
)
const selectedDisplayTarget = computed(() =>
  selectedOutcome.value ? targetText(selectedOutcome.value.item.target) : '',
)
const selectedTitle = computed(() =>
  selectedOutcome.value ? shorten(targetText(selectedOutcome.value.item.target)) : '',
)
const selectedKicker = computed(() => {
  const outcome = selectedOutcome.value
  if (!outcome) return ''
  const platform = outcome.item.platform ? `${outcome.item.platform} · ` : ''
  return `目标详情 · ${platform}${modeLabel(task.value?.mode ?? 'quick')}模式`
})

const loginSavedOutcome = computed(() =>
  loginSavedFor.value
    ? itemOutcomes.value.find((outcome) => outcome.item.item_id === loginSavedFor.value) ?? null
    : null,
)

const selectedOutcomes = computed(() =>
  itemOutcomes.value.filter((outcome) => selectedItemIds.value.includes(outcome.item.item_id)),
)
const selectedRetryIds = computed(() =>
  selectedOutcomes.value
    .filter((outcome) => outcome.selectable && !outcome.retryExhausted)
    .map((outcome) => outcome.item.item_id),
)
const selectedRetestOutcomes = computed(() =>
  selectedOutcomes.value.filter((outcome) => outcome.retryExhausted),
)
const selectedRetestTargets = computed(() => uniqueTargets(selectedRetestOutcomes.value))
const selectedRetestLabel = computed(() =>
  selectedRetestTargets.value.length === 1
    ? '新建复测任务'
    : `新建复测任务（${selectedRetestTargets.value.length} 个目标）`,
)

const failureOutcomes = computed(() => itemOutcomes.value.filter(isBusinessFailure))
const autoRetryIds = computed(() =>
  failureOutcomes.value
    .filter(
      (outcome) =>
        outcome.selectable &&
        !outcome.retryExhausted &&
        !selectedItemIds.value.includes(outcome.item.item_id),
    )
    .map((outcome) => outcome.item.item_id),
)
const autoRetestTargets = computed(() => {
  const targets = uniqueTargets(
    failureOutcomes.value.filter(
      (outcome) => outcome.retryExhausted && !selectedItemIds.value.includes(outcome.item.item_id),
    ),
  )
  return targets.filter((target) => !selectedRetestTargets.value.includes(target))
})
const autoRetestLabel = computed(() =>
  autoRetestTargets.value.length === 1
    ? '新建复测任务'
    : `新建复测任务（${autoRetestTargets.value.length} 个目标）`,
)

const displayEvents = computed(() => [...events.value].sort((left, right) => right.sequence - left.sequence))
const canCancel = computed(() => task.value !== null && (task.value.status === 'queued' || task.value.status === 'running'))
const canDelete = computed(
  () =>
    task.value !== null &&
    (task.value.status === 'completed' || task.value.status === 'failed' || task.value.status === 'cancelled'),
)

const pollStatus = computed(() => {
  if (!task.value) return ''
  const label = TASK_STATUS_LABELS[task.value.status]
  if (task.value.status === 'completed' || task.value.status === 'failed' || task.value.status === 'cancelled') {
    return `任务流程状态为${label}，自动刷新已停止。`
  }
  if (pollCount.value >= MAX_POLLS) {
    return `自动刷新已达到上限（${MAX_POLLS} 次，每次间隔 ${POLL_INTERVAL_MS / 1000} 秒），当前显示最近一次成功结果。可手动刷新。`
  }
  return `任务流程状态为${label}，每 ${POLL_INTERVAL_MS / 1000} 秒自动刷新一次；已刷新 ${pollCount.value} / ${MAX_POLLS} 次。`
})

watch(searchText, () => {
  page.value = 1
})

watch(pageCount, (count) => {
  if (page.value > count) page.value = count
  if (page.value < 1) page.value = 1
})

watch(eventError, (value) => {
  if (value) eventsOpen.value = true
})

function shortId(value: string | null): string {
  if (!value) return '—'
  return value.length > 13 ? `…${value.slice(-10)}` : value
}

function eventTypeLabel(type: string): string {
  return EVENT_TYPE_LABELS[type] ?? type
}

function permissionTitle(cause: unknown, fallback: string): string {
  if (cause instanceof ApiError && (cause.status === 403 || cause.status === 401 || cause.code === 'forbidden')) {
    return '无权访问此任务'
  }
  return fallback
}

function pruneSelection(): void {
  const selectable = new Set(itemOutcomes.value.filter((outcome) => outcome.selectable).map((outcome) => outcome.item.item_id))
  selectedItemIds.value = selectedItemIds.value.filter((itemId) => selectable.has(itemId))
}

function clearPollTimer(): void {
  if (pollTimer !== null) {
    window.clearTimeout(pollTimer)
    pollTimer = null
  }
}

function schedulePoll(): void {
  clearPollTimer()
  const current = task.value
  if (!current || current.status === 'completed' || current.status === 'failed' || current.status === 'cancelled') return
  if (pollCount.value >= MAX_POLLS) return
  pollTimer = window.setTimeout(() => {
    pollCount.value += 1
    void fetchAll()
  }, POLL_INTERVAL_MS)
}

function mergeEvents(incoming: StreamEvent[]): void {
  const map = new Map<number, StreamEvent>()
  for (const event of events.value) map.set(event.sequence, event)
  for (const event of incoming) map.set(event.sequence, event)
  events.value = [...map.values()].sort((left, right) => left.sequence - right.sequence)
}

function applyEventPage(pageData: { events: StreamEvent[]; next_cursor: string; has_more: boolean }): void {
  mergeEvents(pageData.events)
  eventCursor.value = pageData.next_cursor
  hasMoreEvents.value = pageData.has_more
}

async function refreshEvents(reset: boolean, maxPages = 5): Promise<void> {
  if (reset) {
    events.value = []
    eventCursor.value = ''
    hasMoreEvents.value = false
  }
  for (let pageIndex = 0; pageIndex < maxPages; pageIndex += 1) {
    const query: EventQuery = { task_id: taskId.value, limit: 100 }
    if (eventCursor.value) query.after = eventCursor.value
    let eventPage
    try {
      eventPage = await v2Api.events(query)
    } catch (cause) {
      if (cause instanceof ApiError && cause.code === 'cursor_invalid') {
        eventCursor.value = ''
        events.value = []
        hasMoreEvents.value = false
        const fresh = await v2Api.events({ task_id: taskId.value, limit: 100 })
        applyEventPage(fresh)
        break
      }
      throw cause
    }
    applyEventPage(eventPage)
    if (!eventPage.has_more) break
  }
}

function groupForItem(itemId: string): TargetGroup | null {
  return targetGroups.value.find((group) => group.outcomes.some((outcome) => outcome.item.item_id === itemId)) ?? null
}

function toggleGroupExpanded(key: string): void {
  if (expandedGroupKeys.value.includes(key)) {
    expandedGroupKeys.value = expandedGroupKeys.value.filter((item) => item !== key)
  } else {
    expandedGroupKeys.value = [...expandedGroupKeys.value, key]
  }
}

function ensureTargetVisible(itemId: string): void {
  const group = groupForItem(itemId)
  if (!group) return
  if (!expandedGroupKeys.value.includes(group.key)) {
    expandedGroupKeys.value = [...expandedGroupKeys.value, group.key]
  }
  const filteredIndex = filteredGroups.value.findIndex((item) => item.key === group.key)
  if (filteredIndex >= 0) {
    page.value = Math.floor(filteredIndex / PAGE_SIZE) + 1
  } else {
    searchText.value = ''
    const index = targetGroups.value.findIndex((item) => item.key === group.key)
    if (index >= 0) page.value = Math.floor(index / PAGE_SIZE) + 1
  }
  void nextTick(() => {
    const element = document.getElementById(`target-${itemId}`)
    if (element) element.scrollIntoView({ block: 'nearest' })
  })
}

function locateHighlight(): void {
  if (didLocate.value) return
  const itemId = highlightItemId.value
  if (!itemId) return
  if (!itemOutcomes.value.some((outcome) => outcome.item.item_id === itemId)) return
  didLocate.value = true
  selectedItemId.value = itemId
  ensureTargetVisible(itemId)
}

async function fetchAll(): Promise<void> {
  if (refreshing.value) return
  refreshing.value = true
  const seq = loadSeq
  try {
    let detailOk = false
    try {
      const next = await v2Api.task(taskId.value)
      if (seq !== loadSeq) return
      detail.value = next
      error.value = null
      refreshError.value = null
      detailOk = true
    } catch (cause) {
      if (seq !== loadSeq) return
      if (detail.value) refreshError.value = cause
      else error.value = cause
    }
    if (detailOk && seq === loadSeq) {
      try {
        const nextResults = await v2Api.taskResults(taskId.value)
        if (seq !== loadSeq) return
        results.value = nextResults
        resultError.value = null
        pruneSelection()
        locateHighlight()
      } catch (cause) {
        if (seq !== loadSeq) return
        resultError.value = cause
      }
      if (seq === loadSeq) {
        try {
          await refreshEvents(false)
          eventError.value = null
        } catch (cause) {
          if (seq !== loadSeq) return
          eventError.value = cause
        }
      }
    }
  } finally {
    if (seq === loadSeq) {
      refreshing.value = false
      loading.value = false
      schedulePoll()
    }
  }
}

function resetAndLoad(): void {
  loadSeq += 1
  clearPollTimer()
  pollCount.value = 0
  detail.value = null
  results.value = null
  events.value = []
  eventCursor.value = ''
  hasMoreEvents.value = false
  selectedItemIds.value = []
  error.value = null
  resultError.value = null
  eventError.value = null
  refreshError.value = null
  actionError.value = null
  actionNotice.value = ''
  loading.value = true
  refreshing.value = false
  eventBusy.value = false
  busy.value = ''
  searchText.value = ''
  page.value = 1
  selectedItemId.value = ''
  didLocate.value = false
  eventsOpen.value = false
  loginSavedFor.value = ''
  loginDialog.open = false
  loginDialog.itemId = ''
  void fetchAll()
}

function manualRefresh(): void {
  clearPollTimer()
  pollCount.value = 0
  void fetchAll()
}

async function loadMoreEvents(): Promise<void> {
  if (eventBusy.value) return
  eventBusy.value = true
  eventError.value = null
  try {
    await refreshEvents(false)
  } catch (cause) {
    eventError.value = cause
  } finally {
    eventBusy.value = false
  }
}

function updateQuery(itemId: string): void {
  const nextQuery = { ...route.query }
  if (itemId) {
    nextQuery.item = itemId
    delete nextQuery.attempt
    delete nextQuery.sample
  } else {
    delete nextQuery.item
    delete nextQuery.attempt
    delete nextQuery.sample
  }
  void router.replace({ query: nextQuery })
}

function openTarget(itemId: string): void {
  if (!itemOutcomes.value.some((outcome) => outcome.item.item_id === itemId)) return
  const group = groupForItem(itemId)
  if (group && !expandedGroupKeys.value.includes(group.key)) {
    expandedGroupKeys.value = [...expandedGroupKeys.value, group.key]
  }
  if (selectedItemId.value === itemId) return
  selectedItemId.value = itemId
  updateQuery(itemId)
}

function closeTarget(): void {
  if (!selectedItemId.value) return
  selectedItemId.value = ''
  updateQuery('')
}

function toggleSelection(itemId: string): void {
  if (selectedItemIds.value.includes(itemId)) {
    selectedItemIds.value = selectedItemIds.value.filter((id) => id !== itemId)
  } else {
    selectedItemIds.value = [...selectedItemIds.value, itemId]
  }
}

function toggleGroupSelection(itemIds: string[]): void {
  if (itemIds.length === 0) return
  const allSelected = itemIds.every((itemId) => selectedItemIds.value.includes(itemId))
  if (allSelected) {
    selectedItemIds.value = selectedItemIds.value.filter((itemId) => !itemIds.includes(itemId))
  } else {
    selectedItemIds.value = [...new Set([...selectedItemIds.value, ...itemIds])]
  }
}

function togglePageSelection(): void {
  const ids = pageSelectableIds.value
  if (ids.length === 0) return
  if (pageAllSelected.value) {
    selectedItemIds.value = selectedItemIds.value.filter((id) => !ids.includes(id))
  } else {
    selectedItemIds.value = [...new Set([...selectedItemIds.value, ...ids])]
  }
}

function findOutcome(itemId: string | null): TargetOutcome | null {
  if (!itemId) return null
  return itemOutcomes.value.find((outcome) => outcome.item.item_id === itemId) ?? null
}

function openLogin(itemId: string | null): void {
  const outcome = findOutcome(itemId)
  if (!outcome) return
  if (selectedItemId.value) closeTarget()
  loginDialog.open = true
  loginDialog.targetUrl = outcome.item.target
  loginDialog.platform = outcome.item.platform ?? undefined
  loginDialog.itemId = outcome.item.item_id
}

function closeLogin(): void {
  loginDialog.open = false
}

function onLoginSaved(): void {
  const itemId = loginDialog.itemId
  loginDialog.open = false
  if (!itemId) return
  if (itemOutcomes.value.some((outcome) => outcome.item.item_id === itemId)) loginSavedFor.value = itemId
  actionNotice.value = ''
}

function dismissLoginSaved(): void {
  loginSavedFor.value = ''
}

async function submitRetry(
  itemIds: string[],
  note: string,
  busyCode = 'retry',
  allowEmpty = false,
): Promise<boolean> {
  if (busy.value !== '' || (!allowEmpty && itemIds.length === 0)) return false
  busy.value = busyCode
  actionError.value = null
  actionNotice.value = ''
  try {
    await v2Api.retryTask(taskId.value, itemIds)
    actionNotice.value = note
    manualRefresh()
    return true
  } catch (cause) {
    actionError.value = cause
    return false
  } finally {
    busy.value = ''
  }
}

async function retryTarget(itemId: string): Promise<void> {
  const outcome = findOutcome(itemId)
  if (!outcome || !outcome.selectable || outcome.retryExhausted) return
  const ok = await submitRetry([itemId], '已提交该目标的重试。')
  if (ok) {
    selectedItemIds.value = selectedItemIds.value.filter((id) => id !== itemId)
    if (loginSavedFor.value === itemId) loginSavedFor.value = ''
  }
}

async function retestTarget(itemId: string): Promise<void> {
  const outcome = findOutcome(itemId)
  if (!outcome) return
  await createRetest([outcome.item.target])
}

async function createRetest(targets: string[]): Promise<void> {
  const current = task.value
  const unique = [...new Set(targets)]
  if (!current || unique.length === 0 || busy.value !== '') return
  busy.value = 'retest'
  actionError.value = null
  actionNotice.value = ''
  try {
    const created = await v2Api.createTask({
      task_type: current.task_type,
      mode: current.mode,
      targets: unique,
      repeat_count: current.repeat_count,
      max_attempts: current.max_attempts,
      metric_ids: [...current.metric_ids],
    })
    loginSavedFor.value = ''
    await router.push({ name: 'TaskDetail', params: { id: created.task.task_id } })
  } catch (cause) {
    actionError.value = cause
  } finally {
    busy.value = ''
  }
}

async function retryConclusion(): Promise<void> {
  const model = conclusion.value
  if (!model || model.primaryAction !== 'retry' || model.retryItemIds.length === 0) return
  const ids = [...model.retryItemIds]
  const ok = await submitRetry(ids, `已提交 ${ids.length} 个目标的重试。`)
  if (ok) {
    selectedItemIds.value = selectedItemIds.value.filter((id) => !ids.includes(id))
    loginSavedFor.value = ''
  }
}

async function retrySelected(): Promise<void> {
  const ids = [...selectedRetryIds.value]
  if (ids.length === 0) return
  const ok = await submitRetry(ids, `已提交 ${ids.length} 个目标的重试。`, 'retry-selected')
  if (ok) {
    selectedItemIds.value = selectedItemIds.value.filter((id) => !ids.includes(id))
    if (loginSavedFor.value && ids.includes(loginSavedFor.value)) loginSavedFor.value = ''
  }
}

async function retryFailedOrCancelled(): Promise<void> {
  const ids = [...autoRetryIds.value]
  if (ids.length === 0) return
  const ok = await submitRetry(ids, `已提交 ${ids.length} 个目标的重试。`, 'retry-auto')
  if (ok) loginSavedFor.value = ''
}

async function cancelCurrentTask(): Promise<void> {
  if (!canCancel.value) return
  if (!window.confirm('取消该任务？已产生的执行记录、样本与产物会保留。')) return
  busy.value = 'cancel'
  actionError.value = null
  try {
    await v2Api.cancelTask(taskId.value)
    manualRefresh()
  } catch (cause) {
    actionError.value = cause
  } finally {
    busy.value = ''
  }
}

async function deleteCurrentTask(): Promise<void> {
  const current = task.value
  if (!current || !canDelete.value) return
  const runNote = current.plan_run_id
    ? '这是测试计划运行产生的任务，删除后该次运行的结果中将不再包含它。'
    : ''
  if (!window.confirm(`删除这个任务？任务记录、指标样本与证据将一并删除，操作后无法恢复。${runNote}`)) return
  busy.value = 'delete'
  actionError.value = null
  try {
    await v2Api.deleteTask(taskId.value)
    await router.replace({ name: 'Tasks' })
  } catch (cause) {
    actionError.value = cause
  } finally {
    busy.value = ''
  }
}

async function exportTask(): Promise<void> {
  busy.value = 'export'
  actionError.value = null
  try {
    const format = exportFormat.value
    const blob = await v2Api.taskExport(taskId.value, format)
    const mime: Record<TaskExportFormat, string> = {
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
        ? `${task.value?.task_type ?? 'task'}_${taskId.value}.xlsx`
        : `${taskId.value}.${format}`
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

watch(highlightItemId, (itemId) => {
  if (!itemId) {
    if (selectedItemId.value) selectedItemId.value = ''
    return
  }
  if (!results.value) return
  if (!itemOutcomes.value.some((outcome) => outcome.item.item_id === itemId)) return
  selectedItemId.value = itemId
  ensureTargetVisible(itemId)
})

watch(taskId, resetAndLoad, { immediate: true })

onBeforeUnmount(() => {
  loadSeq += 1
  clearPollTimer()
})
</script>

<template>
  <header class="page-head">
    <div>
      <h1>任务详情</h1>
      <p class="page-subtitle">
        <span class="mono">{{ taskId }}</span>
        <template v-if="task"> · {{ TASK_TYPE_LABELS[task.task_type] }} · {{ modeLabel(task.mode) }}模式</template>
      </p>
    </div>
    <div v-if="task" class="page-head-actions">
      <label class="field-check target-toggle">
        <input v-model="showTargets" type="checkbox" />
        <span>显示完整目标</span>
      </label>
      <button class="btn btn--secondary btn--sm" type="button" :disabled="refreshing" @click="manualRefresh">{{ refreshing ? '刷新中' : '刷新' }}</button>
      <button v-if="canCancel" class="btn btn--danger btn--sm" type="button" :disabled="busy !== ''" @click="cancelCurrentTask">{{ busy === 'cancel' ? '正在取消' : '取消任务' }}</button>
      <button v-if="canDelete" class="btn btn--danger btn--sm" type="button" :disabled="busy !== ''" @click="deleteCurrentTask">{{ busy === 'delete' ? '正在删除' : '删除任务' }}</button>
      <label class="export-format">
        <span class="sr-only">导出格式</span>
        <span class="select-wrap">
          <select v-model="exportFormat" aria-label="导出格式" :disabled="busy !== ''">
            <option value="xlsx">XLSX（中文摘要）</option>
            <option value="xlsx-legacy">XLSX（原版单表）</option>
            <option value="csv">CSV</option>
            <option value="json">JSON</option>
          </select>
        </span>
      </label>
      <button class="btn btn--secondary btn--sm" type="button" :disabled="busy !== ''" @click="exportTask">{{ busy === 'export' ? '正在导出' : '导出结果' }}</button>
    </div>
  </header>

  <StateNotice v-if="error && !detail" kind="error" :title="permissionTitle(error, '任务读取失败')" :message="apiErrorMessage(error)" :detail="apiErrorDetail(error)">
    <button class="btn btn--primary btn--sm" type="button" @click="manualRefresh">重试</button>
  </StateNotice>
  <StateNotice v-else-if="loading && !detail" kind="loading" title="正在读取任务详情" />

  <template v-else-if="task">
    <StateNotice v-if="refreshError" kind="error" title="刷新失败，当前显示上一次成功结果" :message="apiErrorMessage(refreshError)" :detail="apiErrorDetail(refreshError)" compact>
      <button class="btn btn--secondary btn--sm" type="button" @click="manualRefresh">重试</button>
    </StateNotice>
    <StateNotice v-if="actionError" kind="error" class="action-error" title="操作失败" :message="apiErrorMessage(actionError)" :detail="apiErrorDetail(actionError)" />

    <section v-if="conclusion" class="panel conclusion" :data-tone="conclusion.tone" aria-label="当前结论">
      <p class="conclusion-kicker">当前状态</p>
      <div class="conclusion-head">
        <StatusPill :tone="conclusion.tone" :label="conclusion.label" />
        <h2>{{ conclusion.title }}</h2>
      </div>
      <p class="conclusion-summary">{{ conclusion.summary }}</p>
      <p v-if="conclusion.nextStep" class="conclusion-next">
        <span class="next-label">下一步</span>{{ conclusion.nextStep }}
      </p>
      <p class="conclusion-context">
        <span v-if="conclusion.relatedTarget" class="related-target">相关目标：{{ conclusion.relatedTarget }}</span>
        <span>{{ conclusion.statsText }}</span>
      </p>
      <p v-if="conclusion.quotaNote" class="quota-note" role="note">{{ conclusion.quotaNote }}</p>
      <div v-if="conclusion.primaryAction || conclusion.focusItemId" class="conclusion-actions">
        <button v-if="conclusion.primaryAction === 'login'" class="btn btn--primary btn--sm" type="button" :disabled="busy !== ''" @click="openLogin(conclusion.loginItemId)">
          打开登录浏览器
        </button>
        <button v-else-if="conclusion.primaryAction === 'retry'" class="btn btn--primary btn--sm" type="button" :disabled="busy !== ''" @click="retryConclusion">
          {{ busy === 'retry' ? '正在重试' : conclusion.primaryLabel }}
        </button>
        <button v-else-if="conclusion.primaryAction === 'retest'" class="btn btn--primary btn--sm" type="button" :disabled="busy !== ''" @click="createRetest(conclusion.retestTargets)">
          {{ busy === 'retest' ? '正在创建复测任务' : conclusion.primaryLabel }}
        </button>
        <button v-if="conclusion.primaryAction !== 'retest' && conclusion.retestTargets.length > 0" class="btn btn--secondary btn--sm" type="button" :disabled="busy !== ''" @click="createRetest(conclusion.retestTargets)">
          {{ busy === 'retest' ? '正在创建复测任务' : conclusion.retestLabel }}
        </button>
        <button v-if="conclusion.focusItemId" class="btn btn--secondary btn--sm" type="button" @click="openTarget(conclusion.focusItemId)">
          {{ conclusion.focusLabel || '查看原因' }}
        </button>
      </div>
      <div v-if="loginSavedOutcome && loginSavedOutcome.retryExhausted" class="saved-notice" role="status">
        <p><strong>登录状态已保存</strong>，可新建复测任务继续验证。</p>
        <div class="row">
          <button class="btn btn--primary btn--sm" type="button" :disabled="busy !== ''" @click="retestTarget(loginSavedFor)">
            {{ busy === 'retest' ? '正在创建复测任务' : '新建复测任务' }}
          </button>
          <button class="btn btn--ghost btn--sm" type="button" @click="dismissLoginSaved">关闭提示</button>
        </div>
      </div>
      <div v-else-if="loginSavedOutcome" class="saved-notice" role="status">
        <p><strong>登录状态已保存</strong>，可重试这个目标。</p>
        <div class="row">
          <button class="btn btn--primary btn--sm" type="button" :disabled="busy !== ''" @click="retryTarget(loginSavedFor)">
            {{ busy === 'retry' ? '正在重试' : '重试这个目标' }}
          </button>
          <button class="btn btn--ghost btn--sm" type="button" @click="dismissLoginSaved">关闭提示</button>
        </div>
      </div>
      <p v-if="actionNotice" class="action-notice" role="status">{{ actionNotice }}</p>
    </section>

    <section class="panel targets-panel section-gap" aria-labelledby="items-title">
      <header class="targets-head">
        <div>
          <h2 id="items-title" class="section-title">测试目标</h2>
          <p class="field-help">每个目标显示多次测试的平均结果；点击目标前的三角展开每次结果，选择目标查看指标与证据，勾选复选框后可重试或新建复测任务。</p>
        </div>
        <div class="targets-tools">
          <label v-if="targetGroups.length > 1" class="search-field">
            <span class="sr-only">搜索测试目标</span>
            <input v-model="searchText" type="search" placeholder="搜索目标、平台或结果" />
          </label>
          <div class="row">
            <button class="btn btn--secondary btn--sm" type="button" :disabled="selectedRetryIds.length === 0 || busy !== ''" @click="retrySelected">
              {{ busy === 'retry-selected' ? '正在重试' : `重试选中测试项（${selectedRetryIds.length}）` }}
            </button>
            <button v-if="selectedRetestTargets.length > 0" class="btn btn--secondary btn--sm" type="button" :disabled="busy !== ''" @click="createRetest(selectedRetestTargets)">
              {{ busy === 'retest' ? '正在创建复测任务' : selectedRetestLabel }}
            </button>
            <button v-if="autoRetryIds.length > 0" class="btn btn--secondary btn--sm" type="button" :disabled="busy !== ''" @click="retryFailedOrCancelled">
              {{ busy === 'retry-auto' ? '正在重试' : '重试失败或取消的目标' }}
            </button>
            <button v-if="autoRetestTargets.length > 0 && selectedRetestTargets.length === 0" class="btn btn--secondary btn--sm" type="button" :disabled="busy !== ''" @click="createRetest(autoRetestTargets)">
              {{ busy === 'retest' ? '正在创建复测任务' : autoRetestLabel }}
            </button>
          </div>
        </div>
      </header>

      <StateNotice v-if="resultError && !results" kind="error" :title="permissionTitle(resultError, '结果读取失败')" :message="apiErrorMessage(resultError)" :detail="apiErrorDetail(resultError)" compact>
        <button class="btn btn--primary btn--sm" type="button" @click="manualRefresh">重试</button>
      </StateNotice>
      <StateNotice v-else-if="resultError" kind="error" title="结果刷新失败，当前显示上一次成功结果" :message="apiErrorMessage(resultError)" :detail="apiErrorDetail(resultError)" compact>
        <button class="btn btn--secondary btn--sm" type="button" @click="manualRefresh">重试</button>
      </StateNotice>

      <StateNotice v-if="!results && !resultError" kind="loading" title="正在读取结果" />
      <template v-else-if="results">
        <StateNotice v-if="itemOutcomes.length === 0" kind="empty" title="结果中没有测试目标" message="任务创建后应至少包含一个测试目标；当前结果为空。" />
        <p v-else-if="filteredGroups.length === 0" class="empty-note search-empty">
          没有匹配“{{ searchText }}”的目标。
          <button class="btn btn--quiet btn--xs" type="button" @click="searchText = ''">清除搜索</button>
        </p>
        <template v-else>
          <div class="target-head" aria-hidden="true">
            <div class="cell cell--check">
              <input
                type="checkbox"
                :checked="pageAllSelected"
                :indeterminate.prop="pageSomeSelected"
                aria-label="选择本页可重试或复测测试项"
                @change="togglePageSelection"
              />
            </div>
            <div class="cell cell--target">目标</div>
            <div class="cell cell--platform">平台 / 模式</div>
            <div class="cell cell--result">最近结果</div>
            <div class="cell cell--key">关键值</div>
            <div class="cell cell--reason">异常原因</div>
            <div class="cell cell--actions">操作</div>
          </div>
          <ul class="target-list" aria-label="测试目标列表">
            <template v-for="group in pagedGroups" :key="group.key">
              <TaskTargetRow
                v-if="group.outcomes.length === 1"
                :id="`target-${group.outcomes[0].item.item_id}`"
                :outcome="group.outcomes[0]"
                :mode="task.mode"
                :show-target="showTargets"
                :checked="selectedItemIds.includes(group.outcomes[0].item.item_id)"
                :active="selectedItemId === group.outcomes[0].item.item_id"
                :busy="busy !== ''"
                @toggle-select="toggleSelection"
                @open="openTarget"
                @login="openLogin"
                @retest="retestTarget"
              />
              <li v-else class="target-group">
                <TaskTargetGroupRow
                  :group="group"
                  :summary="groupSummaryOf(group)"
                  :mode="task.mode"
                  :show-target="showTargets"
                  :selected-item-ids="selectedItemIds"
                  :busy="busy !== ''"
                  :expanded="expandedGroupKeys.includes(group.key)"
                  @toggle-expand="toggleGroupExpanded(group.key)"
                  @toggle-group-select="toggleGroupSelection"
                />
                <ul v-if="expandedGroupKeys.includes(group.key)" class="target-sublist">
                  <TaskTargetRow
                    v-for="outcome in group.outcomes"
                    :id="`target-${outcome.item.item_id}`"
                    :key="outcome.item.item_id"
                    :outcome="outcome"
                    :mode="task.mode"
                    :show-target="showTargets"
                    :checked="selectedItemIds.includes(outcome.item.item_id)"
                    :active="selectedItemId === outcome.item.item_id"
                    :busy="busy !== ''"
                    :repeat-label="`第 ${outcome.item.repeat_index} 次测试`"
                    @toggle-select="toggleSelection"
                    @open="openTarget"
                    @login="openLogin"
                    @retest="retestTarget"
                  />
                </ul>
              </li>
            </template>
          </ul>
          <footer class="targets-footer">
            <p class="field-help">
              共 {{ targetGroups.length }} 个目标<template v-if="itemOutcomes.length > targetGroups.length">，{{ itemOutcomes.length }} 次测试</template><template v-if="normalizedSearch">，匹配 {{ filteredGroups.length }} 个</template>。
              <template v-if="selectedItemIds.length > 0">
                已选择 {{ selectedItemIds.length }} 个测试项（可重试 {{ selectedRetryIds.length }} 个，需新建复测任务 {{ selectedRetestOutcomes.length }} 个）。
              </template>
            </p>
            <nav v-if="pageCount > 1" class="pager" aria-label="目标分页">
              <button class="btn btn--secondary btn--xs" type="button" :disabled="page <= 1" @click="page -= 1">上一页</button>
              <span class="field-help">第 {{ page }} / {{ pageCount }} 页</span>
              <button class="btn btn--secondary btn--xs" type="button" :disabled="page >= pageCount" @click="page += 1">下一页</button>
            </nav>
          </footer>
        </template>
      </template>
    </section>

    <section class="panel info-panel section-gap" aria-label="任务信息与记录">
      <DetailFold>
        <template #summary>
          <span class="fold-title">任务信息与执行统计</span>
        </template>
        <dl class="info-grid">
          <div class="info-item">
            <dt class="info-name">任务流程状态</dt>
            <dd class="info-value">
              <StatusPill :tone="taskStatusTone(task.status)" :label="TASK_STATUS_LABELS[task.status]" />
            </dd>
          </div>
          <div class="info-item">
            <dt class="info-name">任务 ID</dt>
            <dd class="info-value mono">{{ task.task_id }}</dd>
          </div>
          <div class="info-item">
            <dt class="info-name">目标 / 重复 / 最大执行次数</dt>
            <dd class="info-value">{{ task.target_count }} / {{ task.repeat_count }} / {{ task.max_attempts }}</dd>
          </div>
          <div class="info-item">
            <dt class="info-name">创建时间</dt>
            <dd class="info-value">{{ formatDateTime(task.created_at) }}</dd>
          </div>
          <div class="info-item">
            <dt class="info-name">开始 / 结束</dt>
            <dd class="info-value">{{ formatDateTime(task.started_at) }} / {{ formatDateTime(task.finished_at) }}</dd>
          </div>
          <div class="info-item">
            <dt class="info-name">执行分布（技术统计）</dt>
            <dd class="info-value">结束 {{ task.execution.completed }} · 失败 {{ task.execution.failed }} · 取消 {{ task.execution.cancelled }} · 运行中 {{ task.execution.running }} · 未开始 {{ task.execution.not_started }}</dd>
          </div>
          <div class="info-item">
            <dt class="info-name">完整率（技术统计）</dt>
            <dd class="info-value">{{ formatCoverage(task.completeness.numerator, task.completeness.denominator, task.completeness.rate) }}</dd>
          </div>
          <div class="info-item">
            <dt class="info-name">视频起播成功率</dt>
            <dd class="info-value">
              <template v-if="task.playback">{{ formatPercent(task.playback.rate) }}（{{ task.playback.played }}/{{ task.playback.denominator }}）</template>
              <template v-else>—</template>
            </dd>
          </div>
          <div class="info-item">
            <dt class="info-name">视频播放分布</dt>
            <dd class="info-value">{{ task.playback ? `播放 ${task.playback.played} · 失败 ${task.playback.failed} · 受限 ${task.playback.blocked} · 未开始 ${task.playback.not_started}` : '—' }}</dd>
          </div>
          <div class="info-item">
            <dt class="info-name">计划 / 运行</dt>
            <dd class="info-value mono">{{ task.plan_id ?? '—' }} / {{ task.plan_run_id ?? '—' }}</dd>
          </div>
          <div class="info-item info-item--wide">
            <dt class="info-name">采集指标（{{ task.metric_ids.length }}）</dt>
            <dd class="info-value">{{ metricLabels.join('、') || '—' }}</dd>
          </div>
          <div class="info-item info-item--wide">
            <dt class="info-name">自动刷新</dt>
            <dd class="info-value">{{ pollStatus }}</dd>
          </div>
        </dl>
        <p class="field-help info-note">任务流程状态、完整率与执行分布用于技术统计；业务结论以顶部结论与目标结果为准。</p>
      </DetailFold>

      <DetailFold v-model:open="eventsOpen">
        <template #summary>
          <span class="fold-title">任务事件 <span class="fold-count">{{ events.length }}</span></span>
          <span v-if="eventError" class="fold-warn">读取失败</span>
        </template>
        <div class="event-panel">
          <div class="row-between">
            <p class="field-help">事件按增量读取；任务状态以任务与结果为准。</p>
            <div class="row">
              <span class="field-help">已读取 {{ events.length }} 条{{ hasMoreEvents ? '，仍有后续事件' : '' }}</span>
              <button v-if="hasMoreEvents" class="btn btn--secondary btn--xs" type="button" :disabled="eventBusy" @click="loadMoreEvents">{{ eventBusy ? '读取中' : '加载后续事件' }}</button>
            </div>
          </div>
          <StateNotice v-if="eventError" kind="error" title="事件读取失败" :message="apiErrorMessage(eventError)" :detail="apiErrorDetail(eventError)" compact>
            <button class="btn btn--secondary btn--sm" type="button" @click="loadMoreEvents">重试</button>
          </StateNotice>
          <ol v-if="displayEvents.length > 0" class="event-stream">
            <li v-for="event in displayEvents" :key="event.sequence">
              <span class="time-text event-seq">#{{ event.sequence }}</span>
              <div>
                <div class="row">
                  <strong>{{ eventTypeLabel(event.type) }}</strong>
                  <span class="muted">{{ formatDateTime(event.occurred_at) }}</span>
                  <span v-if="event.payload.status" class="mini-tag">状态 {{ event.payload.status }}</span>
                  <span v-if="event.payload.error_code" class="mini-tag">错误 {{ event.payload.error_code }}</span>
                </div>
                <p class="field-help">
                  item {{ shortId(event.item_id) }} · attempt {{ shortId(event.attempt_id) }} · sample {{ shortId(event.sample_id) }}
                  <template v-if="event.plan_id"> · plan {{ shortId(event.plan_id) }}</template>
                  <template v-if="event.plan_run_id"> · run {{ shortId(event.plan_run_id) }}</template>
                </p>
              </div>
            </li>
          </ol>
          <p v-else-if="!eventError" class="muted mt-8">尚未读取到事件。</p>
        </div>
      </DetailFold>

      <DetailFold v-if="results && results.definitions.length > 0">
        <template #summary>
          <span class="fold-title">指标版本（{{ results.definitions.length }}）</span>
        </template>
        <div class="version-grid">
          <span v-for="definition in results.definitions" :key="definition.metric_id" class="mini-tag">{{ definition.metric_id }} @ {{ definition.version }}</span>
        </div>
      </DetailFold>
    </section>

    <DrilldownDrawer :open="selectedOutcome !== null" :kicker="selectedKicker" :title="selectedTitle" @close="closeTarget">
      <TaskTargetDetail
        v-if="selectedOutcome"
        :outcome="selectedOutcome"
        :definitions="definitionMap"
        :display-target="selectedDisplayTarget"
        :mode="task.mode"
        :max-attempts="task.max_attempts"
        :busy="busy === 'retry' || busy === 'retest'"
        :login-saved="loginSavedFor === selectedOutcome.item.item_id"
        :highlight-attempt-id="highlightAttemptId"
        :highlight-sample-id="highlightSampleId || null"
        @retry="retryTarget"
        @login="openLogin"
        @retest="retestTarget"
      />
    </DrilldownDrawer>

    <LoginBrowserDialog
      :open="loginDialog.open"
      :target-url="loginDialog.targetUrl"
      :platform="loginDialog.platform"
      @close="closeLogin"
      @saved="onLoginSaved"
    />
  </template>
</template>

<style scoped>
.page-head-actions {
  align-items: center;
}

.target-toggle {
  align-items: center;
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

.target-toggle input {
  margin-top: 0;
}

.action-error {
  margin-bottom: 16px;
}

.section-title {
  font-size: 20px;
  font-weight: 600;
  line-height: 1.4;
}

.conclusion {
  padding: 22px 24px;
  border-left: 4px solid var(--np-line-strong);
}

.conclusion[data-tone='ok'] {
  border-left-color: var(--np-ok);
}

.conclusion[data-tone='fail'] {
  border-left-color: var(--np-fail);
}

.conclusion[data-tone='blocked'] {
  border-left-color: var(--np-blocked);
}

.conclusion[data-tone='warn'] {
  border-left-color: var(--np-warn);
}

.conclusion[data-tone='collect'] {
  border-left-color: var(--np-collect);
}

.conclusion[data-tone='accent'] {
  border-left-color: var(--np-accent);
}

.conclusion-kicker {
  margin-bottom: 6px;
  color: var(--np-ink-3);
  font-size: 12px;
  line-height: 1.4;
}

.conclusion-head {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px 12px;
}

.conclusion-head h2 {
  min-width: 0;
  font-size: 24px;
  font-weight: 600;
  line-height: 1.35;
  overflow-wrap: anywhere;
}

.conclusion-summary {
  max-width: 88ch;
  margin-top: 10px;
  color: var(--np-ink);
  font-size: 15px;
  line-height: 1.65;
  overflow-wrap: anywhere;
}

.conclusion-next {
  max-width: 88ch;
  margin-top: 8px;
  color: var(--np-ink-2);
  font-size: 14px;
  line-height: 1.65;
}

.next-label {
  display: inline-block;
  margin-right: 6px;
  padding: 1px 6px;
  border-radius: var(--np-r-sm);
  background: var(--np-surface-2);
  color: var(--np-ink-3);
  font-size: 11.5px;
  font-weight: 600;
}

.conclusion-context {
  display: flex;
  flex-wrap: wrap;
  gap: 4px 16px;
  margin-top: 10px;
  color: var(--np-ink-3);
  font-size: 12.5px;
  line-height: 1.55;
}

.related-target {
  overflow-wrap: anywhere;
}

.quota-note {
  margin-top: 10px;
  padding: 8px 10px;
  border: 1px solid var(--np-warn);
  border-radius: var(--np-r-md);
  background: var(--np-warn-tint);
  color: var(--np-ink);
  font-size: 13px;
  line-height: 1.55;
}

.conclusion-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  margin-top: 14px;
}

.saved-notice {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 8px 12px;
  margin-top: 14px;
  padding: 10px 12px;
  border: 1px solid var(--np-ok);
  border-radius: var(--np-r-md);
  background: var(--np-ok-tint);
}

.saved-notice p {
  margin: 0;
  color: var(--np-ink);
  font-size: 13.5px;
  line-height: 1.5;
}

.saved-notice strong {
  color: var(--np-ok);
}

.action-notice {
  margin-top: 12px;
  color: var(--np-ink-2);
  font-size: 13px;
  line-height: 1.55;
}

.targets-panel {
  --target-cols: 28px minmax(0, 2.2fr) minmax(100px, 0.9fr) minmax(96px, 0.85fr) minmax(100px, 0.9fr) minmax(140px, 1.25fr) auto;
  --target-areas: "check target platform result key reason actions";
}

.targets-head {
  display: flex;
  flex-wrap: wrap;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px 18px;
  padding: 18px 20px 12px;
}

.targets-tools {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px 12px;
}

.search-field {
  display: inline-flex;
  align-items: center;
}

.search-field input {
  width: min(240px, 60vw);
  height: 34px;
  padding: 0 10px;
  border: 1px solid var(--np-line-strong);
  border-radius: var(--np-r-md);
  background: var(--np-surface);
  color: var(--np-ink);
  font-size: 13px;
}

.search-field input::placeholder {
  color: var(--np-ink-3);
}

.target-head {
  display: grid;
  grid-template-columns: var(--target-cols);
  grid-template-areas: var(--target-areas);
  gap: 6px 12px;
  align-items: center;
  padding: 8px 14px;
  border-top: 1px solid var(--np-line);
  background: var(--np-surface-2);
  color: var(--np-ink-3);
  font-size: 12px;
  font-weight: 600;
  line-height: 1.5;
}

.target-head .cell {
  display: flex;
  align-items: center;
  gap: 4px;
  min-width: 0;
}

.target-head .cell--check {
  grid-area: check;
  justify-content: center;
}

.target-head .cell--target {
  grid-area: target;
}

.target-head .cell--platform {
  grid-area: platform;
}

.target-head .cell--result {
  grid-area: result;
}

.target-head .cell--key {
  grid-area: key;
}

.target-head .cell--reason {
  grid-area: reason;
}

.target-head .cell--actions {
  grid-area: actions;
  justify-content: flex-end;
}

.target-head input {
  margin-top: 0;
}

.target-list {
  display: flex;
  flex-direction: column;
  margin: 0;
  padding: 0;
  list-style: none;
}

.target-group {
  display: flex;
  flex-direction: column;
}

.target-sublist {
  margin: 0;
  padding: 0;
  border-left: 2px solid var(--np-line);
  list-style: none;
}

.target-sublist .target-row {
  padding-left: 28px;
  background: var(--np-surface);
}

.target-sublist .target-row:hover {
  background: var(--np-surface-2);
}

.target-sublist .target-row.is-active {
  background: var(--np-accent-tint);
}

.search-empty {
  margin: 0 20px 16px;
}

.empty-note {
  padding: 12px 14px;
  border: 1px dashed var(--np-line);
  border-radius: var(--np-r-md);
  color: var(--np-ink-3);
  font-size: 13px;
  line-height: 1.6;
}

.targets-footer {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 8px 16px;
  padding: 10px 20px 14px;
  border-top: 1px solid var(--np-line);
}

.targets-footer .field-help {
  margin: 0;
}

.pager {
  display: flex;
  align-items: center;
  gap: 8px;
}

.pager .field-help {
  margin: 0;
}

.info-panel {
  padding: 0 22px;
}

.info-panel > .details:first-child {
  border-top: 0;
}

.fold-title {
  display: inline-flex;
  align-items: center;
  gap: 8px;
}

.fold-count {
  padding: 0 5px;
  border-radius: var(--np-r-sm);
  background: var(--np-surface-2);
  color: var(--np-ink-3);
  font-size: 11.5px;
  font-weight: 500;
  line-height: 1.6;
}

.fold-warn {
  flex: none;
  color: var(--np-fail);
  font-size: 12.5px;
  font-weight: 500;
}

.info-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(210px, 1fr));
  gap: 10px 18px;
  margin: 0;
}

.info-item {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
}

.info-item--wide {
  grid-column: 1 / -1;
}

.info-name {
  color: var(--np-ink-3);
  font-size: 12px;
  line-height: 1.4;
}

.info-value {
  margin: 0;
  color: var(--np-ink);
  font-size: 13.5px;
  line-height: 1.55;
  overflow-wrap: anywhere;
}

.info-note {
  margin-bottom: 12px;
}

.event-panel {
  padding-bottom: 8px;
}

.event-stream {
  display: flex;
  flex-direction: column;
  gap: 6px;
  margin-top: 12px;
  max-height: 420px;
  overflow-y: auto;
}

.event-stream li {
  display: grid;
  grid-template-columns: 64px minmax(0, 1fr);
  gap: 10px;
  padding: 8px 10px;
  border-radius: var(--np-r-md);
  background: var(--np-surface-2);
  font-size: 13px;
  line-height: 1.55;
}

.event-seq {
  color: var(--np-ink-3);
}

.version-grid {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  padding-bottom: 12px;
}

@media (max-width: 1180px) {
  .targets-panel {
    --target-cols: 28px minmax(0, 1fr) minmax(0, 1fr);
    --target-areas: "check target target" ". platform result" ". key reason" ". actions actions";
  }

  .target-head {
    display: none;
  }

  .targets-head {
    padding: 16px 14px 10px;
  }

  .search-field {
    flex: 1 1 100%;
  }

  .search-field input {
    width: 100%;
  }

  .targets-footer {
    padding: 10px 14px 14px;
  }

  .search-empty {
    margin: 0 14px 14px;
  }
}

@media (max-width: 760px) {
  .page-head-actions {
    align-items: stretch;
  }

  .page-head-actions .btn {
    flex: 1 1 auto;
  }

  .target-toggle {
    flex: 1 1 100%;
  }

  .section-title {
    font-size: 18px;
  }

  .conclusion {
    padding: 18px 16px;
  }

  .conclusion-head h2 {
    font-size: 21px;
  }

  .info-panel {
    padding: 0 16px;
  }

  .event-stream li {
    grid-template-columns: 52px minmax(0, 1fr);
  }
}
</style>
