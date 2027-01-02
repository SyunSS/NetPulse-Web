<script setup lang="ts">
import { nextTick, onMounted, onUnmounted, ref } from 'vue'
import { apiErrorMessage } from '@/api/http'
import { mcpApi, type McpKey, type McpScope } from '@/api/mcp'
import { formatDateTime } from '@/utils/format'

const endpoint = new URL('/mcp', window.location.origin).href
const scopes: Record<McpScope, string> = {
  read: '只读与导出',
  execute: '只读、导出及创建和取消任务',
  plans: '任务执行权限及运行已有计划',
}
const keys = ref<McpKey[] | null>(null)
const name = ref('')
const scope = ref<McpScope>('read')
const issued = ref<{ key: McpKey; token: string } | null>(null)
const pending = ref<McpKey | null>(null)
const busy = ref<'load' | 'create' | 'revoke' | null>(null)
const error = ref('')
const status = ref('')
const addressField = ref<HTMLInputElement>()
const tokenField = ref<HTMLInputElement>()

async function perform(action: NonNullable<typeof busy.value>, request: () => Promise<void>) {
  if (busy.value) return
  busy.value = action
  error.value = ''
  status.value = ''
  try {
    await request()
  } catch (cause) {
    error.value = apiErrorMessage(cause)
  } finally {
    busy.value = null
  }
}

function refresh() {
  return perform('load', async () => {
    keys.value = await mcpApi.list()
    if (!keys.value.some(key => key.id === issued.value?.key.id)) issued.value = null
  })
}

function create() {
  const label = name.value.trim()
  if (!label || issued.value || !keys.value || keys.value.length >= 20) return
  return perform('create', async () => {
    const result = await mcpApi.create(label, scope.value)
    issued.value = result
    keys.value?.unshift(result.key)
    name.value = ''
    scope.value = 'read'
    await nextTick()
    tokenField.value?.focus()
  })
}

function dismiss() {
  issued.value = null
  status.value = ''
}

function revoke(key: McpKey) {
  return perform('revoke', async () => {
    await mcpApi.revoke(key.id)
    keys.value = keys.value?.filter(item => item.id !== key.id) ?? null
    if (issued.value?.key.id === key.id) dismiss()
    pending.value = null
    status.value = `已吊销「${key.name}」`
  })
}

async function copy(field: HTMLInputElement | undefined, label: string) {
  if (!field) return
  try {
    await navigator.clipboard.writeText(field.value)
    status.value = `${label}已复制`
  } catch {
    field.focus()
    field.select()
    status.value = `请手动复制选中的${label}`
  }
}

onMounted(() => {
  window.addEventListener('pagehide', dismiss)
  void refresh()
})
onUnmounted(() => window.removeEventListener('pagehide', dismiss))
</script>

<template>
  <section class="panel panel-pad stack" aria-labelledby="mcp-title">
    <div class="row-between">
      <div>
        <h2 id="mcp-title">MCP 接入</h2>
        <p class="field-help">在 Agent 中选择 Streamable HTTP，使用下方地址和 Bearer 令牌。远程连接请使用 HTTPS。</p>
      </div>
      <button type="button" class="btn btn--secondary btn--sm" :disabled="!!busy || !!pending" @click="refresh">
        {{ busy === 'load' ? '读取中…' : '刷新密钥' }}
      </button>
    </div>
    <div class="row">
      <input ref="addressField" class="mono" type="text" aria-label="MCP 服务地址" readonly :value="endpoint" />
      <button type="button" class="btn btn--secondary" @click="copy(addressField, '服务地址')">复制地址</button>
    </div>

    <div v-if="issued" class="inline-note stack-sm" data-tone="warn">
      <label for="mcp-token">「{{ issued.key.name }}」的完整密钥仅显示一次，请立即保存。关闭后只能查看前缀。</label>
      <div class="row">
        <input id="mcp-token" ref="tokenField" type="text" class="mono" readonly autocomplete="off" spellcheck="false" :value="issued.token" />
        <button type="button" class="btn btn--primary" @click="copy(tokenField, '密钥')">复制密钥</button>
        <button type="button" class="btn btn--secondary" @click="dismiss">已保存，关闭</button>
      </div>
    </div>
    <form v-else-if="keys && keys.length < 20" aria-label="创建 MCP 密钥" @submit.prevent="create">
      <label class="field">
        <span class="field-label">密钥名称</span>
        <input v-model="name" type="text" placeholder="例如：周报助手" required maxlength="64" :disabled="!!busy || !!pending" />
      </label>
      <label class="field">
        <span class="field-label">权限</span>
        <span class="select-wrap">
          <select v-model="scope" :disabled="!!busy || !!pending">
            <option v-for="(label, value) in scopes" :key="value" :value="value">{{ label }}</option>
          </select>
        </span>
      </label>
      <button type="submit" class="btn btn--primary" :disabled="!!busy || !!pending || !name.trim()">
        {{ busy === 'create' ? '创建中…' : '创建密钥' }}
      </button>
    </form>
    <p v-else-if="keys" class="field-help">已达到每个账号 20 个密钥的上限。请先吊销不再使用的密钥。</p>
    <p v-if="error" role="alert" class="inline-note" data-tone="fail">{{ error }}</p>
    <p v-if="status" role="status" class="field-help">{{ status }}</p>
    <p v-if="keys?.length === 0" class="field-help">当前账号还没有 MCP 密钥。建议为每个 Agent 单独创建密钥。</p>
    <div v-else-if="keys" class="table-scroll">
      <table class="data-table">
        <caption class="sr-only">当前账号的 MCP 密钥</caption>
        <thead><tr><th scope="col">名称与前缀</th><th scope="col">权限</th><th scope="col">创建时间</th><th scope="col">操作</th></tr></thead>
        <tbody>
          <template v-for="key in keys" :key="key.id">
            <tr>
              <th scope="row">{{ key.name }}<span class="mono muted">{{ key.prefix }}…</span></th>
              <td>{{ scopes[key.scope] }}</td>
              <td>{{ formatDateTime(key.created_at) }}</td>
              <td><button type="button" class="btn btn--danger btn--sm" :disabled="!!busy || !!pending" @click="pending = key">吊销</button></td>
            </tr>
            <tr v-if="pending?.id === key.id">
              <td colspan="4">
                <div class="row">
                  <span>吊销「{{ key.name }}」（{{ key.prefix }}…）后，使用该密钥的 Agent 将立即失去访问权限。</span>
                  <button type="button" class="btn btn--secondary btn--sm" :disabled="!!busy" @click="pending = null">取消</button>
                  <button type="button" class="btn btn--danger btn--sm" :disabled="!!busy" @click="revoke(key)">确认吊销</button>
                </div>
              </td>
            </tr>
          </template>
        </tbody>
      </table>
    </div>
  </section>
</template>

<style scoped>
h2 {
  font-size: 20px;
  font-weight: 600;
  line-height: 1.4;
}

.row > input {
  flex: 1 1 270px;
  min-width: 0;
}

form {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(260px, 1fr) auto;
  align-items: end;
  gap: 12px;
}

th[scope="row"] {
  max-width: 240px;
  white-space: normal;
  overflow-wrap: anywhere;
}

th .mono {
  display: block;
  font-weight: 400;
  white-space: nowrap;
}

@media (max-width: 900px) {
  form {
    grid-template-columns: minmax(0, 1fr);
  }
}
</style>
