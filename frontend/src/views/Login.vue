<script setup lang="ts">
import { computed, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { authApi } from '@/api/auth'
import { apiErrorMessage } from '@/api/http'
import { useAuthStore } from '@/stores/auth'
import { usePrefsStore } from '@/stores/prefs'

const route = useRoute()
const router = useRouter()
const auth = useAuthStore()
const prefs = usePrefsStore()

const isLogin = ref(true)
const username = ref('')
const credential = ref('')
const loading = ref(false)
const formError = ref('')
const notice = ref('')

const submitLabel = computed(() => {
  if (loading.value) return isLogin.value ? '正在登录' : '正在创建账号'
  return isLogin.value ? '登录' : '创建账号'
})

function validate(): string {
  if (!username.value.trim()) return '请输入用户名。'
  if (!credential.value) return '请输入密码。'
  if (!isLogin.value) {
    if (credential.value.length < 8) return '密码至少需要 8 个字符。'
    if (!/[A-Z]/.test(credential.value)) return '密码需要包含至少一个大写字母。'
    if (!/[a-z]/.test(credential.value)) return '密码需要包含至少一个小写字母。'
    if (!/[0-9]/.test(credential.value)) return '密码需要包含至少一个数字。'
  }
  return ''
}

function safeRedirect(): string {
  const target = route.query.redirect
  if (typeof target === 'string' && target.startsWith('/') && !target.startsWith('//')) return target
  return '/'
}

async function submit(): Promise<void> {
  notice.value = ''
  const problem = validate()
  if (problem) {
    formError.value = problem
    return
  }
  formError.value = ''
  loading.value = true
  try {
    if (isLogin.value) {
      const result = await authApi.login(username.value.trim(), credential.value)
      auth.setAuth(result.token, result.user)
      await router.replace(safeRedirect())
      return
    }
    await authApi.register(username.value.trim(), credential.value)
    isLogin.value = true
    credential.value = ''
    notice.value = '账号创建成功，请使用新账号登录。'
  } catch (error) {
    formError.value = apiErrorMessage(error, isLogin.value ? '登录失败' : '注册失败')
  } finally {
    loading.value = false
  }
}

function switchMode(): void {
  isLogin.value = !isLogin.value
  credential.value = ''
  formError.value = ''
  notice.value = ''
}
</script>

<template>
  <main class="login-page">
    <section class="login-signal">
      <div class="login-brand">
        <svg class="brand-glyph" viewBox="0 0 24 24" aria-hidden="true">
          <rect x="3" y="4.5" width="18" height="3.4" rx="1.7" />
          <rect x="3" y="10.3" width="12.6" height="3.4" rx="1.7" />
          <rect x="3" y="16.1" width="15.6" height="3.4" rx="1.7" />
        </svg>
        <strong>NetPulse</strong>
      </div>
      <p class="login-kicker">网络质量观测</p>
      <h1>让每一次观测<br />都有据可查。</h1>
      <p class="login-lead">统一采集网页、视频、下载与连通性数据，结论与样本分母、状态和证据逐项对应。</p>
      <ul class="login-points">
        <li><span>观测</span>采样失败、访问受限与未采集分别记录，不并入质量分母。</li>
        <li><span>归因</span>从指标值回到样本、每次执行、时间线与产物。</li>
        <li><span>口径</span>汇总只取每个目标最近一次执行，历史执行记录完整保留。</li>
      </ul>
      <div class="signal-board" aria-hidden="true">
        <span v-for="index in 28" :key="index" :style="{ height: `${18 + ((index * 37) % 62)}%` }"></span>
      </div>
    </section>

    <section class="login-card" aria-labelledby="login-title">
      <header class="login-card-head">
        <div>
          <p class="login-card-kicker">{{ isLogin ? '账号登录' : '创建账号' }}</p>
          <h2 id="login-title">{{ isLogin ? '进入质量概览' : '创建 NetPulse 账号' }}</h2>
        </div>
        <button class="btn btn--ghost btn--sm" type="button" :aria-label="prefs.theme === 'dark' ? '切换为浅色模式' : '切换为深色模式'" @click="prefs.toggleTheme()">
          {{ prefs.theme === 'dark' ? '浅色' : '深色' }}
        </button>
      </header>
      <p class="login-card-sub">{{ isLogin ? '使用已有账号访问任务、概览与汇报。' : '创建后即可登录；账号数据存储在当前部署实例中。' }}</p>

      <form class="login-form" @submit.prevent="submit">
        <div class="field">
          <label class="field-label" for="login-username">用户名</label>
          <input id="login-username" v-model="username" type="text" autocomplete="username" :disabled="loading" placeholder="输入用户名" />
        </div>
        <div class="field">
          <label class="field-label" for="login-credential">{{ isLogin ? '密码' : '密码（至少 8 位，含大小写字母与数字）' }}</label>
          <input id="login-credential" v-model="credential" type="password" :autocomplete="isLogin ? 'current-password' : 'new-password'" :disabled="loading" placeholder="输入密码" />
        </div>
        <p v-if="formError" class="login-message" data-tone="fail" role="alert">{{ formError }}</p>
        <p v-if="notice" class="login-message" data-tone="ok" role="status">{{ notice }}</p>
        <button class="btn btn--primary login-submit" type="submit" :disabled="loading">{{ submitLabel }}</button>
      </form>

      <button class="login-switch" type="button" @click="switchMode">
        {{ isLogin ? '没有账号？创建一个' : '已有账号？返回登录' }}
      </button>
      <p class="login-hint">登录后可从顶部「使用说明」了解完整流程：选类型与模式、发起测试、看懂结果、处理受限与失败、导出与汇报。</p>
    </section>
  </main>
</template>

<style scoped>
.login-page {
  display: grid;
  grid-template-columns: minmax(0, 1.15fr) minmax(360px, 470px);
  align-items: center;
  gap: clamp(32px, 7vw, 120px);
  min-height: 100vh;
  padding: clamp(28px, 6vw, 72px) clamp(22px, 7vw, 120px);
  background-color: var(--np-bg);
  background-image:
    radial-gradient(90% 70% at 88% 4%, var(--np-warm-tint), transparent 46%),
    radial-gradient(80% 60% at 4% 96%, var(--np-accent-tint), transparent 52%),
    linear-gradient(color-mix(in srgb, var(--np-line) 52%, transparent) 1px, transparent 1px),
    linear-gradient(90deg, color-mix(in srgb, var(--np-line) 52%, transparent) 1px, transparent 1px);
  background-size: auto, auto, 56px 56px, 56px 56px;
  background-position: top left, top left, -1px -1px, -1px -1px;
}

.login-signal {
  max-width: 640px;
  justify-self: end;
}

.login-brand {
  display: flex;
  align-items: center;
  gap: 10px;
  font-size: 18px;
  letter-spacing: 0.01em;
}

.login-brand .brand-glyph {
  width: 24px;
  height: 24px;
}

.login-kicker {
  margin-top: clamp(48px, 10vh, 110px);
  color: var(--np-warm-ink);
  font-family: var(--np-font-serif);
  font-size: 13px;
  letter-spacing: 0.22em;
}

.login-signal h1 {
  margin-top: 14px;
  font-family: var(--np-font-serif);
  font-size: clamp(42px, 5.4vw, 74px);
  font-weight: 600;
  letter-spacing: -0.02em;
  line-height: 1.12;
}

.login-lead {
  max-width: 44ch;
  margin-top: 22px;
  color: var(--np-ink-2);
  font-size: 15px;
  line-height: 1.8;
}

.login-points {
  display: flex;
  flex-direction: column;
  gap: 10px;
  max-width: 50ch;
  margin-top: 26px;
  font-size: 14px;
  line-height: 1.65;
  color: var(--np-ink-2);
}

.login-points li {
  display: grid;
  grid-template-columns: 52px minmax(0, 1fr);
  gap: 10px;
  padding-top: 10px;
  border-top: 1px solid var(--np-line);
}

.login-points span {
  color: var(--np-warm-ink);
  font-family: var(--np-font-serif);
  font-weight: 600;
}

.signal-board {
  display: flex;
  align-items: flex-end;
  gap: 5px;
  width: min(100%, 420px);
  height: 64px;
  margin-top: 30px;
  padding: 8px 0 0;
  border-top: 1px solid var(--np-line-strong);
}

.signal-board span {
  flex: 1;
  min-width: 3px;
  border-radius: 3px 3px 0 0;
  background: var(--np-action);
  opacity: 0.34;
}

.signal-board span:nth-child(4n + 1) {
  background: var(--np-warm);
  opacity: 0.56;
}

.login-card {
  width: 100%;
  padding: clamp(24px, 4vw, 40px);
  border: 1px solid var(--np-line);
  border-radius: var(--np-r-xl);
  background: var(--np-surface);
  box-shadow: var(--np-shadow-card);
}

.login-card-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 14px;
}

.login-card-kicker {
  color: var(--np-warm-ink);
  font-family: var(--np-font-serif);
  font-size: 12.5px;
  letter-spacing: 0.12em;
}

.login-card h2 {
  margin-top: 8px;
  font-family: var(--np-font-serif);
  font-size: 27px;
  font-weight: 600;
  letter-spacing: -0.01em;
  line-height: 1.3;
}

.login-card-sub {
  margin-top: 8px;
  font-size: 13px;
  line-height: 1.65;
  color: var(--np-ink-2);
}

.login-form {
  display: flex;
  flex-direction: column;
  gap: 16px;
  margin-top: 28px;
}

.login-message {
  margin: 0;
  padding: 9px 12px;
  border-radius: var(--np-r-md);
  font-size: 13px;
  line-height: 1.55;
}

.login-message[data-tone="fail"] {
  background: var(--np-fail-tint);
  color: var(--np-fail);
}

.login-message[data-tone="ok"] {
  background: var(--np-ok-tint);
  color: var(--np-ok);
}

.login-submit {
  min-height: 46px;
  margin-top: 4px;
  font-size: 15px;
}

.login-hint {
  margin-top: 14px;
  padding-top: 14px;
  border-top: 1px solid var(--np-line);
  font-size: 12.5px;
  line-height: 1.65;
  color: var(--np-ink-3);
}

.login-switch {
  margin-top: 20px;
  padding: 0;
  border: 0;
  background: transparent;
  color: var(--np-accent);
  font-size: 13px;
  line-height: 1.5;
}

.login-switch:hover {
  text-decoration: underline;
}

@media (max-width: 900px) {
  .login-page {
    grid-template-columns: 1fr;
    gap: 26px;
    align-content: start;
    padding: 30px 22px 42px;
  }

  .login-signal {
    max-width: 600px;
    justify-self: start;
  }

  .login-kicker {
    margin-top: 34px;
  }

  .login-signal h1 {
    font-size: clamp(38px, 11vw, 58px);
  }

  .signal-board {
    display: none;
  }
}

@media (max-width: 520px) {
  .login-page {
    padding: 22px 14px 30px;
    background-size: auto, 36px 36px, 36px 36px, auto;
  }

  .login-points li {
    grid-template-columns: 44px minmax(0, 1fr);
  }

  .login-card {
    padding: 22px 17px;
  }

  .login-card-head {
    align-items: flex-start;
    gap: 10px;
  }

  .login-card-head .btn {
    flex: none;
    padding: 0 8px;
  }

  .login-card h2 {
    font-size: 23px;
  }
}
</style>
