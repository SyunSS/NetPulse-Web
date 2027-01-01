<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { legacyRequest, apiErrorDetail, apiErrorMessage } from '@/api/http'
import { v2Api } from '@/api/v2'
import AccountAdmin from '@/components/AccountAdmin.vue'
import StateNotice from '@/components/StateNotice.vue'
import { useAuthStore } from '@/stores/auth'
import { usePrefsStore } from '@/stores/prefs'
import { openGuide, resetGuideMemory } from '@/utils/guide'

interface HealthInfo {
  status: string
  service: string
  version: string
}

const auth = useAuthStore()
const prefs = usePrefsStore()

const TIMEZONES = [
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

const health = ref<HealthInfo | null>(null)
const healthLoading = ref(false)
const healthError = ref<unknown>(null)
const catalogVersion = ref('')
const metricCount = ref<number | null>(null)
const modeCount = ref<number | null>(null)
const catalogLoading = ref(false)
const catalogError = ref<unknown>(null)
const tipReset = ref(false)

function resetStartTip(): void {
  resetGuideMemory()
  tipReset.value = true
}

async function loadHealth(): Promise<void> {
  healthLoading.value = true
  healthError.value = null
  try {
    health.value = await legacyRequest<HealthInfo>({ method: 'GET', url: '/health' })
  } catch (cause) {
    healthError.value = cause
  } finally {
    healthLoading.value = false
  }
}

async function loadCatalog(): Promise<void> {
  catalogLoading.value = true
  catalogError.value = null
  try {
    const catalog = await v2Api.metrics()
    catalogVersion.value = catalog.catalog_version
    metricCount.value = catalog.metrics.length
    modeCount.value = catalog.modes.length
  } catch (cause) {
    catalogError.value = cause
  } finally {
    catalogLoading.value = false
  }
}

function timezoneOptions(): string[] {
  const values = new Set(TIMEZONES)
  values.add(prefs.timezone)
  return [...values]
}

onMounted(() => {
  void loadHealth()
  void loadCatalog()
})
</script>

<template>
  <header class="page-head">
    <div>
      <h1>设置</h1>
      <p class="page-subtitle">本页保存浏览器本地偏好，并读取服务状态与指标版本；不写入后端配置。</p>
    </div>
  </header>

  <div class="settings-grid">
    <section class="panel panel-pad" aria-labelledby="appearance-title">
      <h2 id="appearance-title" class="section-title">界面与时间</h2>
      <p class="field-help">偏好保存在当前浏览器里，只影响这台设备。概览默认使用这里的时区。</p>

      <div class="field mt-16">
        <span class="field-label">主题</span>
        <div class="theme-switch settings-theme" role="group" aria-label="界面主题">
          <button type="button" :aria-pressed="prefs.theme === 'light'" @click="prefs.setTheme('light')">浅色</button>
          <button type="button" :aria-pressed="prefs.theme === 'dark'" @click="prefs.setTheme('dark')">深色</button>
        </div>
      </div>

      <label class="field mt-16" for="settings-timezone">
        <span class="field-label">默认时区</span>
        <span class="select-wrap">
          <select id="settings-timezone" :value="prefs.timezone" @change="prefs.setTimezone(($event.target as HTMLSelectElement).value)">
            <option v-for="zone in timezoneOptions()" :key="zone" :value="zone">{{ zone }}</option>
          </select>
        </span>
        <span class="field-help">用于质量概览的默认查询时区；小时、日、周、月桶边界按该时区计算。</span>
      </label>
    </section>

    <section class="panel panel-pad" aria-labelledby="account-title">
      <h2 id="account-title" class="section-title">当前账号</h2>
      <p class="field-help">账号信息随本地会话保存；本页不提供密码修改。</p>
      <div class="task-meta-grid mt-16">
        <div class="fact"><span class="fact-name">用户名</span><span class="fact-value">{{ auth.user?.username || '—' }}</span></div>
        <div class="fact"><span class="fact-name">角色</span><span class="fact-value">{{ auth.isAdmin ? '管理员' : '用户' }}</span></div>
        <div class="fact"><span class="fact-name">用户 ID</span><span class="fact-value mono" style="font-size:12.5px">{{ auth.user?.id || '—' }}</span></div>
      </div>
      <p v-if="auth.isAdmin" class="inline-note mt-16">下方用户管理与平台授权状态调用现有管理接口；平台授权状态只读展示，不导入、导出或删除会话凭据。</p>
      <p v-else class="inline-note mt-16" data-tone="warn">后端配置不在此页面修改；界面不提供模拟保存。</p>
    </section>

    <section class="panel panel-pad settings-guide" aria-labelledby="guide-title">
      <h2 id="guide-title" class="section-title">使用指引</h2>
      <p class="field-help">想重新了解「选类型与模式 → 发起测试 → 看懂结果 → 处理受限与失败 → 导出与汇报」时，可随时打开使用说明。指南在右侧分栏显示，不会打断当前操作。</p>
      <div class="row mt-16">
        <button class="btn btn--primary btn--sm" type="button" @click="openGuide()">打开使用说明</button>
        <button class="btn btn--secondary btn--sm" type="button" @click="resetStartTip">重新显示起步提示</button>
        <span v-if="tipReset" class="muted" role="status">已重新开启，起步提示会再次出现；可以在任意页面关闭它。</span>
      </div>
    </section>

    <AccountAdmin v-if="auth.isAdmin" class="settings-admin" />

    <section class="panel panel-pad" aria-labelledby="server-title">
      <h2 id="server-title" class="section-title">服务状态</h2>
      <p class="field-help">读取服务状态与指标列表。</p>

      <StateNotice v-if="healthLoading && !health" kind="loading" title="正在读取健康检查" compact />
      <StateNotice v-else-if="healthError && !health" kind="error" title="健康检查读取失败" :message="apiErrorMessage(healthError)" :detail="apiErrorDetail(healthError)" compact>
        <button class="btn btn--secondary btn--sm" type="button" @click="loadHealth">重试</button>
      </StateNotice>
      <div v-else-if="health" class="task-meta-grid mt-16">
        <div class="fact"><span class="fact-name">状态</span><span class="fact-value">{{ health.status }}</span></div>
        <div class="fact"><span class="fact-name">服务</span><span class="fact-value">{{ health.service }}</span></div>
        <div class="fact"><span class="fact-name">版本</span><span class="fact-value">{{ health.version }}</span></div>
      </div>

      <hr class="divider" />

      <StateNotice v-if="catalogLoading && !catalogVersion" kind="loading" title="正在读取指标" compact />
      <StateNotice v-else-if="catalogError && !catalogVersion" kind="error" title="指标读取失败" :message="apiErrorMessage(catalogError)" :detail="apiErrorDetail(catalogError)" compact>
        <button class="btn btn--secondary btn--sm" type="button" @click="loadCatalog">重试</button>
      </StateNotice>
      <div v-else-if="catalogVersion" class="task-meta-grid mt-16">
        <div class="fact"><span class="fact-name">指标版本</span><span class="fact-value">{{ catalogVersion }}</span></div>
        <div class="fact"><span class="fact-name">指标数量</span><span class="fact-value">{{ metricCount ?? '—' }}</span></div>
        <div class="fact"><span class="fact-name">测试模式数量</span><span class="fact-value">{{ modeCount ?? '—' }}</span></div>
      </div>
      <p class="field-help mt-16">任务、概览、计划、旧任务与导出接口的可用状态见对应页面。</p>
    </section>
  </div>

  <p class="page-note">浏览器本地偏好不写入后端；清理站点数据会重置主题、时区、使用说明进度与起步提示。登录状态沿用现有本地存储结构。</p>
</template>

<style scoped>
.settings-grid {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
  gap: 16px;
  align-items: start;
}

.settings-grid > * {
  min-width: 0;
}

.settings-grid > :last-child {
  grid-column: 1 / -1;
}

.settings-admin,
.settings-guide {
  grid-column: 1 / -1;
}

.settings-theme {
  max-width: 240px;
}

.section-title {
  font-size: 20px;
  font-weight: 600;
  line-height: 1.4;
}

@media (max-width: 900px) {
  .settings-grid {
    grid-template-columns: minmax(0, 1fr);
  }

  .settings-grid > :last-child {
    grid-column: auto;
  }
}
</style>
