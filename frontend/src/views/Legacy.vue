<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { v2Api, type LegacyListItem, type LegacyListPage } from '@/api/v2'
import { apiErrorDetail, apiErrorMessage } from '@/api/http'
import StateNotice from '@/components/StateNotice.vue'
import StatusPill from '@/components/StatusPill.vue'
import { LEGACY_STATUS_LABELS, TASK_TYPE_LABELS, taskStatusTone, taskTypeLabel } from '@/utils/labels'
import { formatDateTime } from '@/utils/format'

const route = useRoute()
const router = useRouter()
const PAGE_SIZE = 20

const data = ref<LegacyListPage | null>(null)
const page = ref(1)
const loading = ref(false)
const error = ref<unknown>(null)
const totalPages = computed(() => (data.value ? Math.max(1, Math.ceil(data.value.total / data.value.size)) : 1))
const tasks = computed<LegacyListItem[]>(() => data.value?.tasks ?? [])

function readPage(): number {
  const raw = route.query.page
  const value = typeof raw === 'string' ? Number(raw) : 1
  return Number.isInteger(value) && value > 0 ? value : 1
}

async function load(targetPage: number): Promise<void> {
  loading.value = true
  error.value = null
  try {
    data.value = await v2Api.legacyTasks(targetPage, PAGE_SIZE)
    page.value = data.value.page
  } catch (cause) {
    error.value = cause
  } finally {
    loading.value = false
  }
}

function goToPage(target: number): void {
  const next = Math.min(Math.max(1, target), totalPages.value)
  if (next === page.value) return
  page.value = next
  void router.replace({ query: { ...route.query, page: String(next) } })
  void load(next)
}

function applyRoutePage(): void {
  const target = readPage()
  if (data.value === null || target !== page.value) {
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
      <h1>旧任务（只读）</h1>
      <p class="page-subtitle">旧任务列表来自现有任务记录，详情以只读方式返回；旧汇总口径不进入新统计。</p>
    </div>
    <div class="page-head-actions">
      <button class="btn btn--secondary" type="button" :disabled="loading" @click="load(page)">{{ loading ? '刷新中' : '刷新' }}</button>
    </div>
  </header>

  <p class="inline-note" data-tone="warn">旧任务保留原始字段，不转换为新的任务结构，不推断缺失指标，不补零，也不生成完整率。</p>

  <StateNotice v-if="error && !data" kind="error" title="旧任务列表读取失败" :message="apiErrorMessage(error)" :detail="apiErrorDetail(error)" class="mt-16">
    <button class="btn btn--primary btn--sm" type="button" @click="load(page)">重试</button>
  </StateNotice>
  <StateNotice v-else-if="loading && !data" kind="loading" title="正在读取旧任务" compact />

  <template v-else-if="data">
    <StateNotice v-if="error" kind="error" class="mt-16" title="刷新失败，当前显示上一次成功结果" :message="apiErrorMessage(error)" :detail="apiErrorDetail(error)" compact>
      <button class="btn btn--secondary btn--sm" type="button" @click="load(page)">重试</button>
    </StateNotice>

    <section v-if="tasks.length === 0" class="state-panel mt-16">
      <h2>没有旧任务</h2>
      <p>当前账号下没有旧任务记录，或旧任务已不在原表中。</p>
    </section>

    <section v-else class="panel panel-pad mt-16" aria-label="旧任务列表">
      <div class="table-scroll">
        <table class="data-table">
          <caption class="sr-only">旧任务列表</caption>
          <thead>
            <tr>
              <th scope="col">旧任务</th>
              <th scope="col">类型</th>
              <th scope="col">状态</th>
              <th scope="col">创建时间</th>
              <th scope="col">结束时间</th>
              <th scope="col">错误信息</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="task in tasks" :key="task.id">
              <td>
                <router-link class="mono legacy-link" :to="{ name: 'LegacyDetail', params: { id: task.id } }">{{ task.id }}</router-link>
              </td>
              <td>{{ TASK_TYPE_LABELS[task.task_type as keyof typeof TASK_TYPE_LABELS] ?? taskTypeLabel(task.task_type) }}</td>
              <td><StatusPill :tone="taskStatusTone(task.status)" :label="LEGACY_STATUS_LABELS[task.status] ?? task.status" /></td>
              <td class="time-text">{{ formatDateTime(task.created_at) }}</td>
              <td class="time-text">{{ task.finished_at ? formatDateTime(task.finished_at) : '—' }}</td>
              <td>{{ task.error_msg ?? '—' }}</td>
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
.legacy-link {
  color: var(--np-accent);
  text-decoration: underline;
  text-underline-offset: 2px;
}
</style>
