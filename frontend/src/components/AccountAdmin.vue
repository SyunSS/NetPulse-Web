<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { adminApi, type AdminRole, type AdminUser } from '@/api/admin'
import { apiErrorDetail, apiErrorMessage, isMissingEndpoint } from '@/api/http'
import StateNotice from '@/components/StateNotice.vue'
import { useAuthStore } from '@/stores/auth'
import { formatDateTime } from '@/utils/format'

const auth = useAuthStore()

const ROLE_LABELS: Record<string, string> = {
  admin: '管理员',
  user: '普通用户',
}

const users = ref<AdminUser[] | null>(null)
const usersLoading = ref(false)
const usersError = ref<unknown>(null)
const busyUserId = ref('')
const pendingDeleteId = ref('')
const actionError = ref<unknown>(null)
const actionMessage = ref('')

const usersMissing = computed(() => isMissingEndpoint(usersError.value))

function roleLabel(role: string): string {
  return ROLE_LABELS[role] ?? role
}

async function loadUsers(): Promise<void> {
  usersLoading.value = true
  usersError.value = null
  try {
    users.value = await adminApi.listUsers()
  } catch (cause) {
    usersError.value = cause
  } finally {
    usersLoading.value = false
  }
}

async function changeRole(user: AdminUser, event: Event): Promise<void> {
  const select = event.target as HTMLSelectElement
  const nextRole = select.value as AdminRole
  const previousRole = user.role
  if (nextRole === previousRole) return
  busyUserId.value = user.id
  pendingDeleteId.value = ''
  actionError.value = null
  actionMessage.value = ''
  try {
    await adminApi.updateUserRole(user.id, nextRole)
    user.role = nextRole
    const currentUser = auth.user
    if (currentUser && user.id === currentUser.id) {
      auth.setAuth(auth.tokenSnapshot(), { ...currentUser, role: nextRole })
    }
    actionMessage.value = `用户“${user.username}”的角色已更新为${roleLabel(nextRole)}。`
  } catch (cause) {
    select.value = previousRole
    actionError.value = cause
  } finally {
    busyUserId.value = ''
  }
}

function askDelete(user: AdminUser): void {
  actionError.value = null
  actionMessage.value = ''
  pendingDeleteId.value = user.id
}

function cancelDelete(): void {
  pendingDeleteId.value = ''
}

async function confirmDelete(user: AdminUser): Promise<void> {
  if (pendingDeleteId.value !== user.id) return
  busyUserId.value = user.id
  actionError.value = null
  actionMessage.value = ''
  try {
    await adminApi.deleteUser(user.id)
    pendingDeleteId.value = ''
    actionMessage.value = `用户“${user.username}”已删除。`
    await loadUsers()
  } catch (cause) {
    pendingDeleteId.value = ''
    actionError.value = cause
  } finally {
    busyUserId.value = ''
  }
}

onMounted(loadUsers)
</script>

<template>
  <section class="panel panel-pad" aria-labelledby="admin-users-title">
    <div class="row-between">
      <div>
        <h2 id="admin-users-title" class="section-title">用户管理</h2>
        <p class="field-help">管理员可调整账号角色并删除账号；当前登录账号与最后一个管理员不能删除。</p>
      </div>
      <button class="btn btn--secondary btn--sm" type="button" :disabled="usersLoading" @click="loadUsers">
        {{ usersLoading ? '刷新中' : '刷新' }}
      </button>
    </div>

    <p v-if="actionMessage" class="inline-note mt-16" data-tone="ok" role="status">{{ actionMessage }}</p>
    <StateNotice v-if="actionError" class="mt-16" kind="error" title="操作失败" :message="apiErrorMessage(actionError)" :detail="apiErrorDetail(actionError)" compact />

    <StateNotice v-if="usersError && !users" class="mt-16" :kind="usersMissing ? 'missing' : 'error'" :title="usersMissing ? '用户管理接口尚未提供' : '用户列表读取失败'" :message="usersMissing ? '后端当前未提供用户管理接口，页面不显示模拟数据。' : apiErrorMessage(usersError)" :detail="apiErrorDetail(usersError)">
      <button class="btn btn--secondary btn--sm" type="button" @click="loadUsers">重试</button>
    </StateNotice>
    <StateNotice v-else-if="usersLoading && !users" class="mt-16" kind="loading" title="正在读取用户列表" compact />
    <template v-else-if="users">
      <StateNotice v-if="usersError" class="mt-16" kind="error" title="刷新失败，当前显示上一次成功结果" :message="apiErrorMessage(usersError)" :detail="apiErrorDetail(usersError)" compact>
        <button class="btn btn--secondary btn--sm" type="button" @click="loadUsers">重试</button>
      </StateNotice>
      <StateNotice v-if="users.length === 0" class="mt-16" kind="empty" title="还没有账号" message="注册后的账号会出现在这里，首个注册账号为管理员。" />
      <div v-else class="table-scroll mt-16">
        <table class="data-table admin-table">
          <caption class="sr-only">账号列表</caption>
          <thead>
            <tr>
              <th scope="col">账号</th>
              <th scope="col">角色</th>
              <th scope="col">创建时间</th>
              <th scope="col">操作</th>
            </tr>
          </thead>
          <tbody>
            <template v-for="user in users" :key="user.id">
              <tr>
                <th scope="row">
                  <div class="user-cell">
                    <span class="user-name">{{ user.username }}<span v-if="user.id === auth.user?.id" class="mini-tag">当前账号</span></span>
                    <span class="mono user-id">{{ user.id }}</span>
                  </div>
                </th>
                <td>
                  <span class="select-wrap role-select">
                    <select :aria-label="`用户 ${user.username} 的角色`" :value="user.role" :disabled="busyUserId === user.id" @change="changeRole(user, $event)">
                      <option value="user">普通用户</option>
                      <option value="admin">管理员</option>
                    </select>
                  </span>
                </td>
                <td>{{ formatDateTime(user.created_at) }}</td>
                <td>
                  <div class="action-cell">
                    <button v-if="user.id !== auth.user?.id && pendingDeleteId !== user.id" class="btn btn--danger btn--sm" type="button" :disabled="busyUserId === user.id" @click="askDelete(user)">删除</button>
                    <span v-else-if="user.id === auth.user?.id" class="field-help">当前账号不可删除</span>
                    <span v-else class="field-help">待确认</span>
                  </div>
                </td>
              </tr>
              <tr v-if="pendingDeleteId === user.id" class="confirm-row">
                <td colspan="4">
                  <div class="confirm-bar">
                    <p class="confirm-text">删除用户“{{ user.username }}”后该账号无法登录，操作不可撤销。</p>
                    <div class="confirm-actions">
                      <button class="btn btn--danger btn--sm" type="button" :disabled="busyUserId === user.id" @click="confirmDelete(user)">{{ busyUserId === user.id ? '删除中' : '确认删除' }}</button>
                      <button class="btn btn--secondary btn--sm" type="button" :disabled="busyUserId === user.id" @click="cancelDelete">取消</button>
                    </div>
                  </div>
                </td>
              </tr>
            </template>
          </tbody>
        </table>
      </div>
    </template>
  </section>
</template>

<style scoped>
.section-title {
  font-size: 20px;
  font-weight: 600;
  line-height: 1.4;
}

.admin-table {
  min-width: 660px;
}

.user-cell {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
}

.user-name {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  font-size: 14px;
  font-weight: 600;
  line-height: 1.45;
}

.user-id {
  color: var(--np-ink-3);
}

.role-select {
  display: block;
  width: 132px;
}

.confirm-row td {
  padding-top: 0;
}

.confirm-bar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 10px 16px;
  padding: 10px 12px;
  border-left: 3px solid var(--np-fail);
  border-radius: var(--np-r-sm);
  background: var(--np-fail-tint);
}

.confirm-text {
  max-width: 62ch;
  font-size: 13px;
  line-height: 1.55;
  color: var(--np-ink);
}

.confirm-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}
</style>
