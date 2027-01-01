import type {
  CreateTaskRequest,
  Mode,
  EventPage,
  LegacyTask,
  MetricsCatalog,
  Overview,
  OverviewQuery,
  Plan,
  PlanDetail,
  PlanRun,
  ResultSet,
  Task,
  TaskDetail,
  TaskType,
} from '@/types/contracts'
import { legacyRequest, v2Blob, v2Request } from './http'

export interface TaskPage {
  items: Task[]
  page: number
  page_size: number
  total: number
}

export interface TaskBulkDeleteFailure {
  task_id: string
  code: string
  message: string
}

export interface TaskBulkDeleteResult {
  deleted_task_ids: string[]
  failed: TaskBulkDeleteFailure[]
}

export interface PlanPage {
  items: PlanDetail[]
  page: number
  page_size: number
  total: number
}

export interface PlanRunPage {
  items: PlanRun[]
  page: number
  page_size: number
  total: number
}

export interface EventQuery {
  after?: string
  limit?: number
  task_id?: string
  plan_run_id?: string
}

export interface LegacyListItem {
  id: string
  user_id: string
  task_type: string
  status: string
  config: string
  progress: number | null
  result: string | null
  error_msg: string | null
  created_at: string
  started_at: string | null
  finished_at: string | null
}

export interface LegacyListPage {
  tasks: LegacyListItem[]
  total: number
  page: number
  size: number
}

export type ExportFormat = 'xlsx' | 'csv' | 'json'
export type TaskExportFormat = ExportFormat | 'xlsx-legacy'
export type RunExportFormat = ExportFormat | 'xlsx-legacy'

export interface PlanItemInput {
  task_type: TaskType
  mode: Mode
  target: string
  repeat_count?: number
  max_attempts?: number
  metric_ids?: string[]
}

export interface PlanScheduleInput {
  cron: string
  timezone: string
}

export interface PlanCreateInput {
  name: string
  enabled?: boolean
  schedule?: PlanScheduleInput | null
  items: PlanItemInput[]
}

export interface PlanUpdateInput {
  name?: string
  enabled?: boolean
  schedule?: PlanScheduleInput | null
  items?: PlanItemInput[]
}

export interface PlanRunDetail {
  run: PlanRun
}

export const v2Api = {
  metrics() {
    return v2Request<MetricsCatalog>({ method: 'GET', url: '/metrics' })
  },
  overview(query: OverviewQuery) {
    return v2Request<Overview>({ method: 'POST', url: '/overview', data: query })
  },
  tasks(page: number, pageSize: number) {
    return v2Request<TaskPage>({ method: 'GET', url: '/tasks', params: { page, page_size: pageSize } })
  },
  task(taskId: string) {
    return v2Request<TaskDetail>({ method: 'GET', url: `/tasks/${taskId}` })
  },
  taskResults(taskId: string) {
    return v2Request<ResultSet>({ method: 'GET', url: `/tasks/${taskId}/results` })
  },
  createTask(request: CreateTaskRequest) {
    return v2Request<TaskDetail>({ method: 'POST', url: '/tasks', data: request })
  },
  retryTask(taskId: string, itemIds: string[]) {
    return v2Request<TaskDetail>({ method: 'POST', url: `/tasks/${taskId}/retry`, data: { item_ids: itemIds } })
  },
  cancelTask(taskId: string) {
    return v2Request<TaskDetail>({ method: 'POST', url: `/tasks/${taskId}/cancel` })
  },
  deleteTask(taskId: string) {
    return v2Request<{ task_id: string; deleted: boolean }>({ method: 'DELETE', url: `/tasks/${taskId}` })
  },
  deleteTasks(taskIds: string[]) {
    return v2Request<TaskBulkDeleteResult>({ method: 'POST', url: '/tasks/bulk-delete', data: { task_ids: taskIds } })
  },
  events(query: EventQuery) {
    return v2Request<EventPage>({ method: 'GET', url: '/events', params: query })
  },
  legacyTask(legacyTaskId: string) {
    return v2Request<LegacyTask>({ method: 'GET', url: `/legacy/tasks/${legacyTaskId}` })
  },
  taskExport(taskId: string, format: TaskExportFormat) {
    return v2Blob({ method: 'GET', url: `/tasks/${taskId}/export`, params: { format } })
  },
  plans(page: number, pageSize: number) {
    return v2Request<PlanPage>({ method: 'GET', url: '/plans', params: { page, page_size: pageSize } })
  },
  plan(planId: string) {
    return v2Request<PlanDetail>({ method: 'GET', url: `/plans/${planId}` })
  },
  createPlan(request: PlanCreateInput) {
    return v2Request<PlanDetail>({ method: 'POST', url: '/plans', data: request })
  },
  updatePlan(planId: string, request: PlanUpdateInput) {
    return v2Request<PlanDetail>({ method: 'PUT', url: `/plans/${planId}`, data: request })
  },
  deletePlan(planId: string) {
    return v2Request<PlanDetail>({ method: 'DELETE', url: `/plans/${planId}` })
  },
  enablePlan(planId: string) {
    return v2Request<PlanDetail>({ method: 'POST', url: `/plans/${planId}/enable` })
  },
  disablePlan(planId: string) {
    return v2Request<PlanDetail>({ method: 'POST', url: `/plans/${planId}/disable` })
  },
  planRuns(planId: string, page: number, pageSize: number) {
    return v2Request<PlanRunPage>({ method: 'GET', url: `/plans/${planId}/runs`, params: { page, page_size: pageSize } })
  },
  runPlan(planId: string) {
    return v2Request<PlanRunDetail>({ method: 'POST', url: `/plans/${planId}/runs`, data: { trigger: 'manual' } })
  },
  cancelRun(runId: string) {
    return v2Request<PlanRunDetail>({ method: 'POST', url: `/runs/${runId}/cancel` })
  },
  runExport(runId: string, format: RunExportFormat) {
    return v2Blob({ method: 'GET', url: `/runs/${runId}/export`, params: { format } })
  },
  runResults(runId: string) {
    return v2Request<ResultSet>({ method: 'GET', url: `/runs/${runId}/results` })
  },
  legacyTasks(page: number, pageSize: number) {
    return legacyRequest<LegacyListPage>({ method: 'GET', url: '/task/list', params: { page, size: pageSize } })
  },
}

export type { Plan }
