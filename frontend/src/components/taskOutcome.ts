import type {
  Attempt,
  Item,
  Reason,
  Sample,
  SampleStatus,
  Task,
  TaskStatus,
  TaskType,
} from '@/types/contracts'
import { formatUnitValue } from '@/utils/format'
import { reasonLabel } from '@/utils/labels'

export type OutcomeTone = 'neutral' | 'accent' | 'ok' | 'warn' | 'fail' | 'blocked' | 'collect'

export interface MissingGroup {
  key: string
  status: SampleStatus
  reasonCode: string | null
  reasonText: string
  summary: string
  detail: string
  message: string
  samples: Sample[]
  expected: boolean
}

export interface KeyValue {
  label: string
  value: string
  note?: string
}

export interface TargetOutcome {
  item: Item
  latest: Attempt | null
  oldAttempts: Attempt[]
  selectable: boolean
  tone: OutcomeTone
  label: string
  title: string
  summary: string
  nextStep: string
  rowReason: string
  keyValue: KeyValue | null
  observedCount: number
  missingCount: number
  totalCount: number
  groups: MissingGroup[]
  needsLogin: boolean
  needsAttention: boolean
  artifactCount: number
  primaryGroup: MissingGroup | null
  latestSequence: number | null
  retryExhausted: boolean
}

export interface TargetGroup {
  key: string
  target: string
  platform: string | null
  outcomes: TargetOutcome[]
}

export interface TargetGroupSummary {
  tone: OutcomeTone
  label: string
  keyValue: KeyValue | null
  rowReason: string
  needsAttention: boolean
  latestCount: number
  totalCount: number
}

export interface ConclusionModel {
  tone: OutcomeTone
  label: string
  title: string
  summary: string
  nextStep: string
  statsText: string
  relatedTarget: string | null
  focusItemId: string | null
  focusLabel: string
  primaryAction: 'login' | 'retry' | 'retest' | null
  primaryLabel: string
  loginItemId: string | null
  retryItemIds: string[]
  retestTargets: string[]
  retestLabel: string
  quotaNote: string
}

export interface ClassifyContext {
  taskType: TaskType
  taskStatus: TaskStatus
  maxAttempts: number
}

type TargetOutcomeCore = Omit<TargetOutcome, 'retryExhausted'>

const AUTH_CODES = new Set(['auth_required', 'login_required'])
const VERIFY_CODES = new Set(['captcha', 'verification_required'])
const EXPECTED_CODES = new Set(['collector_not_scheduled', 'not_applicable', 'not_exposed'])
const PROBLEM_STATUSES = new Set<SampleStatus>(['blocked', 'collection_failed'])

const FAILED_LABELS: Record<TaskType, string> = {
  website: '无法打开',
  video: '无法加载',
  download: '无法下载',
  ping: '无法连通',
}

const CANNOT_OPEN_TITLES: Record<TaskType, string> = {
  website: '页面无法打开',
  video: '视频页面无法加载',
  download: '下载无法开始',
  ping: '网络无法连通',
}

const SUCCESS_TITLES: Record<TaskType, string> = {
  website: '页面已正常打开',
  video: '视频已正常播放',
  download: '文件已下载完成',
  ping: '网络已连通',
}

const KEY_METRICS: Record<TaskType, Array<{ metricId: string; label: string }>> = {
  website: [
    { metricId: 'website.lcp_ms', label: 'LCP' },
    { metricId: 'website.fcp_ms', label: 'FCP' },
    { metricId: 'website.ttfb_ms', label: '首字节' },
    { metricId: 'website.dns_ms', label: 'DNS' },
  ],
  video: [
    { metricId: 'video.startup_ms', label: '起播耗时' },
    { metricId: 'video.active_play_ms', label: '有效播放' },
    { metricId: 'video.download_rate_bytes_per_second', label: '媒体速率' },
    { metricId: 'video.dns_ms', label: 'DNS' },
  ],
  download: [
    { metricId: 'download.rate_bytes_per_second', label: '下载速率' },
    { metricId: 'download.duration_ms', label: '下载耗时' },
    { metricId: 'download.ttfb_ms', label: '首字节' },
  ],
  ping: [
    { metricId: 'ping.rtt_mean_ms', label: '平均往返' },
    { metricId: 'ping.rtt_jitter_ms', label: '抖动' },
    { metricId: 'ping.packet_loss_ratio', label: '丢包率' },
  ],
}

const NET_ERROR_LABELS: Record<string, string> = {
  'net::ERR_CONNECTION_RESET': '网络连接被重置（ERR_CONNECTION_RESET）',
  'net::ERR_CONNECTION_REFUSED': '连接被拒绝（ERR_CONNECTION_REFUSED）',
  'net::ERR_CONNECTION_TIMED_OUT': '连接超时（ERR_CONNECTION_TIMED_OUT）',
  'net::ERR_TIMED_OUT': '连接超时（ERR_TIMED_OUT）',
  'net::ERR_NAME_NOT_RESOLVED': '域名无法解析（ERR_NAME_NOT_RESOLVED）',
  'net::ERR_INTERNET_DISCONNECTED': '网络已断开（ERR_INTERNET_DISCONNECTED）',
  'net::ERR_ABORTED': '加载被中止（ERR_ABORTED）',
  'net::ERR_FAILED': '页面加载失败（ERR_FAILED）',
  'net::ERR_BLOCKED_BY_CLIENT': '请求被拦截（ERR_BLOCKED_BY_CLIENT）',
  'net::ERR_HTTP2_PROTOCOL_ERROR': 'HTTP/2 协议错误（ERR_HTTP2_PROTOCOL_ERROR）',
  'net::ERR_CERT_AUTHORITY_INVALID': '证书校验失败（ERR_CERT_AUTHORITY_INVALID）',
  'net::ERR_CERT_COMMON_NAME_INVALID': '证书域名不匹配（ERR_CERT_COMMON_NAME_INVALID）',
}

export function humanizeMessage(message: string | null | undefined): string {
  if (!message) return ''
  let text = message.replace(/(?:页面导航失败[:：]\s*)+/g, '').trim()
  text = text.replace(/net::[A-Z0-9_]+/g, (code) => NET_ERROR_LABELS[code] ?? code)
  return text
}

function reasonOf(sample: Sample): Reason | null {
  return sample.status === 'observed' ? null : sample.reason
}

function isExpectedGroup(status: SampleStatus, code: string | null): boolean {
  return status === 'nullable'
    || status === 'unsupported'
    || status === 'not_collected'
    || (code !== null && EXPECTED_CODES.has(code))
}

function groupSummary(status: SampleStatus, code: string | null, count: number): string {
  if (status === 'blocked') {
    if (code === 'auth_required' || code === 'login_required') return `登录阻止了 ${count} 项指标`
    if (code === 'captcha' || code === 'verification_required') return `验证拦截了 ${count} 项指标`
    if (code === 'anti_bot_blocked') return `站点访问限制阻止了 ${count} 项指标`
    if (code === 'region_blocked') return `地区限制阻止了 ${count} 项指标`
    if (code === 'drm_protected') return `DRM 保护阻止了 ${count} 项指标`
    if (code === 'autoplay_blocked') return `自动播放限制阻止了 ${count} 项指标`
    if (code === 'policy_blocked') return `访问策略阻止了 ${count} 项指标`
    return `访问受限导致 ${count} 项指标未采集`
  }
  if (status === 'collection_failed') {
    if (code === 'network_failure') return `网络故障导致 ${count} 项指标采集失败`
    if (code === 'timeout') return `采集超时导致 ${count} 项指标失败`
    if (code === 'storage_error') return `存储异常导致 ${count} 项指标失败`
    return `采集失败 ${count} 项指标`
  }
  if (status === 'not_collected') {
    if (code === 'collector_not_scheduled') return `当前模式未采集 ${count} 项指标`
    return `未采集 ${count} 项指标`
  }
  if (status === 'unsupported') {
    return `不支持 ${count} 项指标${code ? `（${reasonLabel(code)}）` : ''}`
  }
  if (status === 'nullable') return `${count} 项指标为可空值`
  return `${count} 项指标未测得`
}

function groupDetail(status: SampleStatus, code: string | null): string {
  if (status === 'blocked') {
    if (code === 'auth_required' || code === 'login_required') {
      return '在登录浏览器中完成登录并保存，然后重试这个目标。'
    }
    if (code === 'captcha' || code === 'verification_required') {
      return '在登录浏览器中完成验证并保存，然后重试这个目标。'
    }
    if (code === 'anti_bot_blocked') return '稍后重试；如果持续出现，说明站点限制了自动访问。'
    if (code === 'region_blocked') return '该目标在当前网络下不可用，可更换目标或网络环境后重试。'
    if (code === 'drm_protected') return '内容受 DRM 保护，无法采集播放指标，无需重试。'
    if (code === 'autoplay_blocked') return '重试这个目标；如果持续出现，检查浏览器自动播放设置。'
    if (code === 'policy_blocked') return '当前访问策略禁止采集，请检查目标或策略配置。'
    return '重试这个目标；如果持续出现，查看证据中的时间线事件。'
  }
  if (status === 'collection_failed') {
    if (code === 'network_failure') return '检查目标网络连通性或代理设置后重试。'
    if (code === 'timeout') return '稍后重试；持续超时说明目标响应过慢。'
    if (code === 'storage_error') return '检查存储空间或服务状态后重试。'
    return '重试这个目标；如果持续出现，查看证据中的时间线事件。'
  }
  if (status === 'not_collected') {
    if (code === 'collector_not_scheduled') return '该项不在当前模式采集范围内，可切换到完整模式。'
    return '该项在本次执行窗口内未采集。'
  }
  if (status === 'unsupported') return '该项无法由当前采集方式获得。'
  if (status === 'nullable') return '该项允许空值，不计为异常。'
  return '可在目标详情中查看该指标的定义与来源。'
}

function groupRank(group: MissingGroup): number {
  if (group.status === 'blocked') {
    const auth = group.reasonCode !== null && (AUTH_CODES.has(group.reasonCode) || VERIFY_CODES.has(group.reasonCode))
    return auth ? 0 : 1
  }
  if (group.status === 'collection_failed') return 2
  if (group.status === 'not_collected') return 3
  if (group.status === 'unsupported') return 4
  if (group.status === 'nullable') return 5
  return 6
}

export function sampleGroupTone(status: string): OutcomeTone {
  switch (status) {
    case 'blocked':
      return 'blocked'
    case 'collection_failed':
      return 'collect'
    case 'not_collected':
      return 'warn'
    case 'unsupported':
    case 'nullable':
    default:
      return 'neutral'
  }
}

export function buildMissingGroups(samples: Sample[]): MissingGroup[] {
  const map = new Map<string, MissingGroup>()
  for (const sample of samples) {
    if (sample.status === 'observed') continue
    const reason = reasonOf(sample)
    const code = reason?.code ?? null
    const key = `${sample.status}:${code ?? ''}`
    const existing = map.get(key)
    if (existing) {
      existing.samples.push(sample)
      continue
    }
    map.set(key, {
      key,
      status: sample.status,
      reasonCode: code,
      reasonText: reasonLabel(code),
      summary: '',
      detail: '',
      message: humanizeMessage(reason?.message),
      samples: [sample],
      expected: isExpectedGroup(sample.status, code),
    })
  }
  const groups = [...map.values()]
  for (const group of groups) {
    group.summary = groupSummary(group.status, group.reasonCode, group.samples.length)
    group.detail = groupDetail(group.status, group.reasonCode)
    if (!group.message) {
      for (const sample of group.samples) {
        const reason = reasonOf(sample)
        if (reason?.message) {
          group.message = humanizeMessage(reason.message)
          break
        }
      }
    }
  }
  groups.sort((left, right) => groupRank(left) - groupRank(right) || right.samples.length - left.samples.length)
  return groups
}

function keyValueOf(taskType: TaskType, samples: Sample[]): KeyValue | null {
  for (const candidate of KEY_METRICS[taskType]) {
    const sample = samples.find((entry) => entry.metric_id === candidate.metricId && entry.status === 'observed')
    if (sample && sample.status === 'observed') {
      return { label: candidate.label, value: formatUnitValue(sample.value, sample.unit, sample.precision_digits) }
    }
  }
  return null
}

function latestAttemptOf(item: Item): Attempt | null {
  if (item.latest_attempt_id) {
    const byId = item.attempts.find((attempt) => attempt.attempt_id === item.latest_attempt_id)
    if (byId) return byId
  }
  return [...item.attempts].sort((left, right) => right.sequence - left.sequence)[0] ?? null
}

function isTerminalStatus(status: string): boolean {
  return status === 'completed' || status === 'failed' || status === 'cancelled'
}

type AuthKind = 'login' | 'verification' | null

function authKindOf(attempt: Attempt): AuthKind {
  let login = false
  let verification = false
  for (const sample of attempt.samples) {
    if (sample.status !== 'blocked') continue
    const code: string = sample.reason.code
    if (AUTH_CODES.has(code)) login = true
    if (VERIFY_CODES.has(code)) verification = true
  }
  if (attempt.error) {
    const code: string = attempt.error.code
    if (AUTH_CODES.has(code)) login = true
    if (VERIFY_CODES.has(code)) verification = true
  }
  if (login) return 'login'
  if (verification) return 'verification'
  return null
}

function authMessageOf(attempt: Attempt): string {
  for (const sample of attempt.samples) {
    if (sample.status === 'observed') continue
    const code: string = sample.reason.code
    if ((AUTH_CODES.has(code) || VERIFY_CODES.has(code)) && sample.reason.message) return sample.reason.message
  }
  return attempt.error?.message ?? ''
}

interface ProblemDescription {
  label: string
  title: string
  tone: OutcomeTone
  nextStep: string
}

function describeProblem(taskType: TaskType, group: MissingGroup): ProblemDescription {
  if (group.status === 'blocked') {
    const code = group.reasonCode
    if (code === 'anti_bot_blocked') {
      return { label: '访问受限', title: '目标访问被站点限制', tone: 'blocked', nextStep: group.detail }
    }
    if (code === 'region_blocked') {
      return { label: '地区限制', title: '内容受地区限制', tone: 'blocked', nextStep: group.detail }
    }
    if (code === 'drm_protected') {
      return { label: 'DRM 保护', title: '内容受 DRM 保护', tone: 'blocked', nextStep: group.detail }
    }
    if (code === 'autoplay_blocked') {
      return { label: '播放受限', title: '浏览器阻止了自动播放', tone: 'warn', nextStep: group.detail }
    }
    if (code === 'policy_blocked') {
      return { label: '访问受限', title: '访问策略禁止采集', tone: 'blocked', nextStep: group.detail }
    }
    return {
      label: '访问受限',
      title: taskType === 'video' ? '视频无法播放' : '目标拒绝了访问',
      tone: 'blocked',
      nextStep: group.detail,
    }
  }
  if (group.status === 'collection_failed') {
    if (group.reasonCode === 'network_failure') {
      return { label: FAILED_LABELS[taskType], title: CANNOT_OPEN_TITLES[taskType], tone: 'fail', nextStep: group.detail }
    }
    if (group.reasonCode === 'timeout') {
      return { label: '超时', title: '采集超时', tone: 'fail', nextStep: group.detail }
    }
    if (group.reasonCode === 'storage_error') {
      return { label: '采集失败', title: '采集结果写入失败', tone: 'collect', nextStep: group.detail }
    }
    return { label: '采集失败', title: '采集器异常', tone: 'collect', nextStep: group.detail }
  }
  return { label: '未采集', title: '部分指标未采集', tone: 'warn', nextStep: group.detail }
}

function technicalFailure(taskType: TaskType): { label: string; title: string; nextStep: string } {
  return {
    label: FAILED_LABELS[taskType],
    title: CANNOT_OPEN_TITLES[taskType],
    nextStep: '重试这个目标；如果持续出现，展开证据查看时间线事件。',
  }
}

function successTitleOf(taskType: TaskType, attempt: Attempt): string {
  if (taskType === 'video') {
    if (attempt.playback && (attempt.playback.state === 'played' || attempt.playback.play_success)) return SUCCESS_TITLES.video
    return '视频采集完成'
  }
  return SUCCESS_TITLES[taskType]
}

function waitingOutcome(item: Item, context: ClassifyContext, oldAttempts: Attempt[]): TargetOutcomeCore {
  const waiting = context.taskStatus === 'queued' || context.taskStatus === 'running'
  return {
    item,
    latest: null,
    oldAttempts,
    selectable: false,
    tone: 'neutral',
    label: waiting ? '等待执行' : '尚未执行',
    title: waiting ? '等待执行' : '尚未执行',
    summary: waiting ? '该目标正在排队，尚未开始采集。' : '该目标没有执行记录。',
    nextStep: waiting ? '任务开始后页面会自动刷新。' : '可重试这个目标以开始采集。',
    rowReason: '—',
    keyValue: null,
    observedCount: 0,
    missingCount: 0,
    totalCount: 0,
    groups: [],
    needsLogin: false,
    needsAttention: !waiting,
    artifactCount: 0,
    primaryGroup: null,
    latestSequence: null,
  }
}

function classifyTargetCore(item: Item, context: ClassifyContext): TargetOutcomeCore {
  const latest = latestAttemptOf(item)
  const oldAttempts = item.attempts
    .filter((attempt) => attempt.attempt_id !== latest?.attempt_id)
    .sort((left, right) => right.sequence - left.sequence)
  const selectable = latest !== null && isTerminalStatus(latest.status)

  if (!latest) return waitingOutcome(item, context, oldAttempts)

  if (latest.status === 'running') {
    return {
      item,
      latest,
      oldAttempts,
      selectable: false,
      tone: 'accent',
      label: '执行中',
      title: '正在采集',
      summary: '该目标正在执行，结果尚未写入。',
      nextStep: '任务继续执行后页面会自动刷新。',
      rowReason: '—',
      keyValue: keyValueOf(context.taskType, latest.samples),
      observedCount: latest.samples.filter((sample) => sample.status === 'observed').length,
      missingCount: 0,
      totalCount: latest.samples.length,
      groups: [],
      needsLogin: false,
      needsAttention: false,
      artifactCount: latest.artifacts.length,
      primaryGroup: null,
      latestSequence: latest.sequence,
    }
  }

  const observed = latest.samples.filter((sample) => sample.status === 'observed')
  const observedCount = observed.length
  const groups = buildMissingGroups(latest.samples)
  const problemGroups = groups.filter((group) => !group.expected)
  const missingCount = problemGroups.reduce((total, group) => total + group.samples.length, 0)
  const informationalCount = groups
    .filter((group) => group.expected)
    .reduce((total, group) => total + group.samples.length, 0)
  const primaryGroup = problemGroups[0] ?? null
  const artifactCount = latest.artifacts.length
  const keyValue = keyValueOf(context.taskType, latest.samples)
  const auth = authKindOf(latest)
  const needsLogin = context.taskType === 'video' && auth !== null
  const base = {
    item,
    latest,
    oldAttempts,
    selectable,
    keyValue,
    observedCount,
    missingCount,
    totalCount: latest.samples.length,
    groups,
    needsLogin,
    artifactCount,
    latestSequence: latest.sequence,
  }

  if (latest.status === 'cancelled') {
    return {
      ...base,
      tone: 'warn',
      label: '已取消',
      title: '执行已取消',
      summary: observedCount > 0 ? `本次执行被取消，已保留 ${observedCount} 项已测得指标。` : '本次执行被取消，没有产生已测得指标。',
      nextStep: '可重试这个目标，已产生的指标会保留。',
      rowReason: '本次执行被取消',
      needsAttention: true,
      primaryGroup,
    }
  }

  if (auth !== null) {
    const video = context.taskType === 'video'
    const verification = auth === 'verification'
    const title = verification
      ? (video ? '需要完成验证后才能播放' : '需要完成验证后才能访问')
      : (video ? '需要登录后才能播放' : context.taskType === 'website' ? '需要登录后才能访问' : '需要登录后才能执行')
    const label = verification ? '需要验证' : '需要登录'
    const nextStep = video
      ? (verification
          ? '在登录浏览器中完成验证并保存，然后重试这个目标。'
          : '在登录浏览器中完成登录并保存，然后重试这个目标。')
      : '目标要求登录后才能访问，请在浏览器中登录后重试这个目标。'
    const platform = item.platform ?? (context.taskType === 'website' ? '目标页面' : '目标')
    const message = humanizeMessage(authMessageOf(latest))
    const summary = message
      ? `${platform}：${message}${missingCount > 0 ? `；${missingCount} 项指标未采集` : ''}。`
      : `${platform}${verification ? '要求完成验证' : '要求登录'}${missingCount > 0 ? `，${missingCount} 项指标未采集` : ''}。`
    return {
      ...base,
      tone: 'blocked',
      label,
      title,
      summary,
      nextStep,
      rowReason: primaryGroup?.summary ?? (verification ? '需要完成验证' : '需要登录'),
      needsAttention: true,
      primaryGroup,
    }
  }

  if (primaryGroup !== null) {
    const mapped = describeProblem(context.taskType, primaryGroup)
    if (observedCount > 0) {
      const suffix = primaryGroup.message ? `（${primaryGroup.message}）` : ''
      return {
        ...base,
        tone: mapped.tone === 'fail' ? 'warn' : mapped.tone,
        label: '部分采集',
        title: '部分指标未采集',
        summary: `${observedCount} 项指标已测得，${primaryGroup.summary}${suffix}。`,
        nextStep: mapped.nextStep,
        rowReason: primaryGroup.summary,
        needsAttention: true,
        primaryGroup,
      }
    }
    const summary = primaryGroup.message
      ? `${primaryGroup.summary}；${primaryGroup.message}。`
      : `${primaryGroup.summary}。`
    return {
      ...base,
      tone: mapped.tone,
      label: mapped.label,
      title: mapped.title,
      summary,
      nextStep: mapped.nextStep,
      rowReason: primaryGroup.summary,
      needsAttention: true,
      primaryGroup,
    }
  }

  if (latest.error) {
    const message = humanizeMessage(latest.error.message)
    const failure = technicalFailure(context.taskType)
    const parts: string[] = []
    if (message) parts.push(message)
    if (observedCount > 0) parts.push(`${observedCount} 项指标已测得`)
    if (missingCount > 0) parts.push(`${missingCount} 项指标未采集`)
    const summary = parts.length > 0 ? `${parts.join('；')}。` : '采集未能完成。'
    return {
      ...base,
      tone: 'fail',
      label: failure.label,
      title: failure.title,
      summary,
      nextStep: failure.nextStep,
      rowReason: message || failure.label,
      needsAttention: true,
      primaryGroup: null,
    }
  }

  if (latest.playback) {
    const state = latest.playback.state
    if (state === 'failed') {
      return {
        ...base,
        tone: 'fail',
        label: '播放失败',
        title: '视频播放失败',
        summary: observedCount > 0 ? `${observedCount} 项指标已测得，但视频未能起播。` : '视频未能起播。',
        nextStep: '重试这个目标；如果持续出现，展开证据查看时间线事件。',
        rowReason: '视频播放失败',
        needsAttention: true,
        primaryGroup: null,
      }
    }
    if (state === 'blocked') {
      return {
        ...base,
        tone: 'blocked',
        label: '播放受限',
        title: '视频播放受限',
        summary: observedCount > 0 ? `${observedCount} 项指标已测得，但视频播放受限。` : '视频播放受限。',
        nextStep: '重试这个目标；如果持续出现，查看证据中的时间线事件。',
        rowReason: '视频播放受限',
        needsAttention: true,
        primaryGroup: null,
      }
    }
    if (state === 'not_started') {
      return {
        ...base,
        tone: 'warn',
        label: '未播放',
        title: '视频未开始播放',
        summary: observedCount > 0 ? `${observedCount} 项指标已测得，视频未开始播放。` : '页面中没有可播放的视频，或播放器未启动。',
        nextStep: '检查目标是否为可播放的视频页面，然后重试这个目标。',
        rowReason: '视频未开始播放',
        needsAttention: true,
        primaryGroup: null,
      }
    }
  }

  if (latest.status === 'failed') {
    const failure = technicalFailure(context.taskType)
    return {
      ...base,
      tone: 'fail',
      label: failure.label,
      title: failure.title,
      summary: observedCount > 0 ? `执行失败，已测得 ${observedCount} 项指标。` : '执行失败，未采集到指标。',
      nextStep: failure.nextStep,
      rowReason: failure.label,
      needsAttention: true,
      primaryGroup: null,
    }
  }

  const statusSample = latest.samples.find(
    (sample) =>
      sample.status === 'observed' &&
      (sample.metric_id === 'website.response_status' ||
        sample.metric_id === 'video.http_status' ||
        sample.metric_id === 'download.response_status'),
  )
  if (statusSample && statusSample.status === 'observed' && statusSample.value >= 400) {
    const code = Math.round(statusSample.value)
    return {
      ...base,
      tone: 'warn',
      label: `HTTP ${code}`,
      title: `主文档返回 HTTP ${code}`,
      summary: `${observedCount} 项指标已测得，但主文档返回状态码 ${code}。`,
      nextStep: '检查目标地址或访问权限后重试。',
      rowReason: `主文档返回 HTTP ${code}`,
      needsAttention: true,
      primaryGroup: null,
    }
  }

  if (observedCount > 0) {
    const title = successTitleOf(context.taskType, latest)
    const keyPart = keyValue ? `，${keyValue.label} ${keyValue.value}` : ''
    const infoPart = informationalCount > 0 ? `；${informationalCount} 项为可空或未在本模式采集` : ''
    return {
      ...base,
      tone: 'ok',
      label: '已采集',
      title,
      summary: `${observedCount} 项指标已测得${keyPart}${infoPart}。`,
      nextStep: '',
      rowReason: '—',
      needsAttention: false,
      primaryGroup: null,
    }
  }

  return {
    ...base,
    tone: 'collect',
    label: '未采集',
    title: '没有采集到指标',
    summary: '本次执行没有产生任何指标样本。',
    nextStep: '重试这个目标；如果持续出现，展开证据查看时间线事件。',
    rowReason: '本次执行没有产生指标',
    needsAttention: true,
    primaryGroup: null,
  }
}

export function retryBudgetNote(maxAttempts: number, succeeded = false): string {
  if (succeeded) {
    return `这个目标已执行 ${maxAttempts} 次，本次任务已经完成。需要再次测量时，可创建同配置的新任务，本次结果会保留。`
  }
  return `这个目标已执行 ${maxAttempts} 次，达到本任务的次数上限。旧任务不能再重试，可新建复测任务继续验证，原结果会保留。`
}

function retryExhaustedNextStep(nextStep: string): string {
  if (!nextStep) return nextStep
  return nextStep.replace(/重试这个目标/g, '新建复测任务').replace(/重试/g, '新建复测任务')
}

export function classifyTarget(item: Item, context: ClassifyContext): TargetOutcome {
  const core = classifyTargetCore(item, context)
  const latest = core.latest
  const retryExhausted =
    latest !== null && isTerminalStatus(latest.status) && latest.sequence >= context.maxAttempts
  if (!retryExhausted) return { ...core, retryExhausted: false }
  return {
    ...core,
    retryExhausted: true,
    nextStep: retryExhaustedNextStep(core.nextStep),
  }
}

export function isBusinessFailure(outcome: TargetOutcome): boolean {
  const attempt = outcome.latest
  if (!attempt) return false
  if (attempt.status === 'failed' || attempt.status === 'cancelled') return true
  if (attempt.status !== 'completed') return false
  if (attempt.validity === 'invalid') return true
  if (attempt.samples.some((sample) => sample.status === 'collection_failed')) return true
  return attempt.playback?.state === 'failed'
}

export function uniqueTargets(outcomes: TargetOutcome[]): string[] {
  const seen = new Set<string>()
  const targets: string[] = []
  for (const outcome of outcomes) {
    if (seen.has(outcome.item.target)) continue
    seen.add(outcome.item.target)
    targets.push(outcome.item.target)
  }
  return targets
}

function countLabels(outcomes: TargetOutcome[]): Array<[string, number]> {
  const counts = new Map<string, number>()
  for (const outcome of outcomes) {
    counts.set(outcome.label, (counts.get(outcome.label) ?? 0) + 1)
  }
  return [...counts.entries()].sort((left, right) => right[1] - left[1])
}

function worstTone(outcomes: TargetOutcome[]): OutcomeTone {
  const order: OutcomeTone[] = ['fail', 'blocked', 'collect', 'warn', 'accent', 'neutral', 'ok']
  for (const tone of order) {
    if (outcomes.some((outcome) => outcome.tone === tone)) return tone
  }
  return 'neutral'
}

type ObservedSample = Extract<Sample, { status: 'observed' }>

export function targetGroupKey(item: Item): string {
  return `${item.target}\u0000${item.platform ?? ''}`
}

function observedSampleOf(outcome: TargetOutcome, metricId: string): ObservedSample | null {
  const attempt = outcome.latest
  if (!attempt) return null
  return attempt.samples.find((sample): sample is ObservedSample => sample.metric_id === metricId && sample.status === 'observed') ?? null
}

function averageKeyValueOf(taskType: TaskType, outcomes: TargetOutcome[]): KeyValue | null {
  for (const candidate of KEY_METRICS[taskType]) {
    const samples = outcomes
      .map((outcome) => observedSampleOf(outcome, candidate.metricId))
      .filter((sample): sample is ObservedSample => sample !== null)
    if (samples.length === 0) continue
    const value = samples.reduce((total, sample) => total + sample.value, 0) / samples.length
    const first = samples[0]
    return {
      label: candidate.label.startsWith('平均') ? `多次${candidate.label}` : `平均 ${candidate.label}`,
      value: formatUnitValue(value, first.unit, first.precision_digits),
      note: samples.length < outcomes.length ? `${samples.length}/${outcomes.length} 次` : undefined,
    }
  }
  return null
}

export function summarizeTargetGroup(
  outcomes: TargetOutcome[],
  taskType: TaskType,
  taskStatus: TaskStatus,
): TargetGroupSummary {
  const totalCount = outcomes.length
  const latestCount = outcomes.filter((outcome) => outcome.latest !== null).length
  const attention = outcomes.filter((outcome) => outcome.needsAttention)
  const healthy = outcomes.filter(
    (outcome) =>
      outcome.latest !== null &&
      !outcome.needsAttention &&
      outcome.latest.status !== 'running' &&
      outcome.latest.status !== 'cancelled',
  )
  const keyValue = averageKeyValueOf(taskType, outcomes)
  let tone: OutcomeTone = 'neutral'
  let label = '等待执行'
  if (attention.length > 0) {
    tone = worstTone(attention)
    label = attention.length === totalCount ? '需处理' : '部分需处理'
  } else if (taskStatus === 'running') {
    tone = 'accent'
    label = '执行中'
  } else if (taskStatus === 'queued') {
    tone = 'neutral'
    label = '等待执行'
  } else if (latestCount === 0) {
    tone = 'neutral'
    label = '未执行'
  } else if (healthy.length === totalCount) {
    tone = 'ok'
    label = '已采集'
  } else if (healthy.length > 0) {
    tone = 'warn'
    label = '部分完成'
  } else {
    tone = 'neutral'
    label = '无结果'
  }
  return {
    tone,
    label,
    keyValue,
    rowReason: attention[0]?.rowReason ?? '—',
    needsAttention: attention.length > 0,
    latestCount,
    totalCount,
  }
}

function retestLabelFor(count: number): string {
  if (count <= 0) return ''
  return count === 1 ? '新建复测任务' : `新建复测任务（${count} 个目标）`
}

export function buildConclusion(
  outcomes: TargetOutcome[],
  task: Task,
  displayTarget: (target: string) => string,
): ConclusionModel {
  const total = outcomes.length
  const targetCount = new Set(outcomes.map((outcome) => outcome.item.target)).size
  const repeated = total > targetCount
  const targetSummary = repeated ? `${targetCount} 个目标、${total} 次测试` : `${total} 个目标`
  const itemUnit = repeated ? '次测试' : '个目标'
  const retryOneLabel = repeated ? '重试这次测试' : '重试这个目标'
  const retryManyLabel = (count: number) =>
    repeated ? `重试这 ${count} 次测试` : `重试这 ${count} 个目标`
  const empty: ConclusionModel = {
    tone: 'neutral',
    label: '无目标',
    title: '任务没有测试目标',
    summary: '任务结果中没有测试目标。',
    nextStep: '',
    statsText: '0 个目标',
    relatedTarget: null,
    focusItemId: null,
    focusLabel: '',
    primaryAction: null,
    primaryLabel: '',
    loginItemId: null,
    retryItemIds: [],
    retestTargets: [],
    retestLabel: '',
    quotaNote: '',
  }
  if (total === 0) return empty

  const attention = outcomes.filter((outcome) => outcome.needsAttention)
  const healthy = outcomes.filter(
    (outcome) =>
      outcome.latest !== null &&
      !outcome.needsAttention &&
      outcome.latest.status !== 'running' &&
      outcome.latest.status !== 'cancelled',
  )
  const statsText = repeated
    ? `共 ${targetCount} 个目标、${total} 次测试：${healthy.length} 次正常${attention.length > 0 ? `，${attention.length} 次需要处理` : ''}`
    : `共 ${total} 个目标：${healthy.length} 个正常${attention.length > 0 ? `，${attention.length} 个需要处理` : ''}`
  const retryableOutcomes = attention.filter((outcome) => outcome.selectable && !outcome.retryExhausted)
  const exhaustedOutcomes = attention.filter((outcome) => outcome.retryExhausted)
  const retryIdsAll = retryableOutcomes.map((outcome) => outcome.item.item_id)
  const retestTargetsAll = uniqueTargets(exhaustedOutcomes)
  const retestLabelAll = retestLabelFor(retestTargetsAll.length)
  const quotaNote = exhaustedOutcomes.length > 0 ? retryBudgetNote(task.max_attempts) : ''

  if (task.status === 'queued') {
    return {
      ...empty,
      label: '排队中',
      title: '任务排队中',
      summary: `共 ${targetSummary}，尚未开始执行。`,
      nextStep: '任务开始后页面会自动刷新。',
      statsText,
    }
  }

  if (task.status === 'running') {
    const done = outcomes.filter((outcome) => outcome.latest !== null).length
    return {
      ...empty,
      tone: 'accent',
      label: '执行中',
      title: '任务正在执行',
      summary: `已完成 ${done} / ${total} ${itemUnit}${attention.length > 0 ? `，已有 ${attention.length} ${itemUnit}需要处理` : ''}。`,
      nextStep: '页面每 5 秒自动刷新；可在右上角取消任务。',
      statsText: `已完成 ${done} / ${total} ${itemUnit}`,
    }
  }

  if (task.status === 'cancelled') {
    const retryIds = retryIdsAll
    const retestTargets = retestTargetsAll
    const retestLabel = retestLabelAll
    const single = attention.length === 1 ? attention[0] : null
    const executed = outcomes.filter((outcome) => outcome.latest !== null).length
    let primaryAction: ConclusionModel['primaryAction'] = null
    let primaryLabel = ''
    if (retryIds.length > 0) {
      primaryAction = 'retry'
      primaryLabel = retryIds.length === 1 ? retryOneLabel : retryManyLabel(retryIds.length)
    } else if (retestTargets.length > 0) {
      primaryAction = 'retest'
      primaryLabel = retestLabel
    }
    let nextStep = ''
    if (retryIds.length > 0 && retestTargets.length > 0) {
      nextStep = '可在剩余额度内重试失败或取消的目标；超出上限的目标请新建复测任务，已产生的指标会保留。'
    } else if (retryIds.length > 0) {
      nextStep = '可重试失败或取消的目标，已产生的指标会保留。'
    } else if (retestTargets.length > 0) {
      nextStep = '已超出重试上限，请新建复测任务继续验证，已产生的指标会保留。'
    }
    return {
      ...empty,
      tone: 'warn',
      label: '已取消',
      title: '任务已取消',
      summary: executed > 0 ? `任务被取消，已保留 ${executed} ${itemUnit}的执行记录。` : '任务被取消，尚未产生执行记录。',
      nextStep,
      statsText,
      relatedTarget: single ? displayTarget(single.item.target) : null,
      focusItemId: single ? single.item.item_id : null,
      focusLabel: single ? '查看原因' : '',
      primaryAction,
      primaryLabel,
      retryItemIds: primaryAction === 'retry' ? retryIds : [],
      retestTargets,
      retestLabel,
      quotaNote,
    }
  }

  if (attention.length === 0) {
    if (task.status === 'failed') {
      return {
        ...empty,
        tone: 'fail',
        label: '流程异常',
        title: '任务流程异常结束',
        summary: '任务流程异常结束，已采集的目标结果仍可查看。',
        nextStep: '查看目标结果，或重试失败目标。',
        statsText,
      }
    }
    if (total === 1) {
      const only = outcomes[0]
      return {
        ...empty,
        tone: only.tone,
        label: only.label,
        title: only.title,
        summary: only.summary,
        nextStep: only.nextStep,
        statsText: '共 1 个目标',
        relatedTarget: displayTarget(only.item.target),
      }
    }
    const observed = outcomes.reduce((sum, outcome) => sum + outcome.observedCount, 0)
    return {
      ...empty,
      tone: 'ok',
      label: '正常',
      title: repeated ? `${targetCount} 个目标共 ${total} 次测试均已完成` : `${total} 个目标均已正常完成`,
      summary: `共 ${targetSummary}，已测得 ${observed} 项指标。`,
      nextStep: '',
      statsText: '全部目标正常',
    }
  }

  if (attention.length === 1) {
    const only = attention[0]
    const canRetry = only.selectable && !only.retryExhausted
    const retestTargets = only.retryExhausted ? [only.item.target] : []
    const retestLabel = retestLabelFor(retestTargets.length)
    const login = only.needsLogin
    let primaryAction: ConclusionModel['primaryAction'] = null
    let primaryLabel = ''
    if (login) {
      primaryAction = 'login'
      primaryLabel = '打开登录浏览器'
    } else if (canRetry) {
      primaryAction = 'retry'
      primaryLabel = retryOneLabel
    } else if (retestTargets.length > 0) {
      primaryAction = 'retest'
      primaryLabel = retestLabel
    }
    return {
      tone: only.tone,
      label: only.label,
      title: only.title,
      summary: only.summary,
      nextStep: only.nextStep,
      statsText,
      relatedTarget: displayTarget(only.item.target),
      focusItemId: only.item.item_id,
      focusLabel: '查看原因',
      primaryAction,
      primaryLabel,
      loginItemId: login ? only.item.item_id : null,
      retryItemIds: primaryAction === 'retry' ? [only.item.item_id] : [],
      retestTargets,
      retestLabel,
      quotaNote,
    }
  }

  const loginOutcome = attention.find((outcome) => outcome.needsLogin) ?? null
  const allLogin = attention.every((outcome) => outcome.needsLogin)
  const labels = countLabels(attention)
  const parts = labels.slice(0, 3).map(([label, count]) => `${label} ${count} ${repeated ? '次' : '个'}`)
  const summary = `需要处理：${parts.join('，')}${labels.length > 3 ? '等' : ''}。`
  const retryIds = loginOutcome ? [] : retryIdsAll
  const retestTargets = retestTargetsAll
  const retestLabel = retestLabelAll
  let primaryAction: ConclusionModel['primaryAction'] = null
  let primaryLabel = ''
  if (loginOutcome) {
    primaryAction = 'login'
    primaryLabel = '打开登录浏览器'
  } else if (retryIds.length > 0) {
    primaryAction = 'retry'
    primaryLabel = retryIds.length === 1 ? retryOneLabel : retryManyLabel(retryIds.length)
  } else if (retestTargets.length > 0) {
    primaryAction = 'retest'
    primaryLabel = retestLabel
  }
  let nextStep = '在下方目标列表中查看原因并重试。'
  if (loginOutcome) {
    if (exhaustedOutcomes.length > 0 && retryIdsAll.length > 0) {
      nextStep = '打开登录浏览器完成登录并保存；超出重试上限的目标新建复测任务，其余目标按行内操作重试。'
    } else if (exhaustedOutcomes.length > 0) {
      nextStep = '打开登录浏览器完成登录并保存，然后新建复测任务继续验证。'
    } else {
      nextStep = '打开登录浏览器完成登录并保存，然后重试对应目标；其余目标按行内操作处理。'
    }
  } else if (retryIdsAll.length > 0 && retestTargets.length > 0) {
    nextStep = '在下方目标列表中查看原因；剩余额度内的目标可重试，超出上限的目标请新建复测任务。'
  } else if (retestTargets.length > 0) {
    nextStep = '在下方目标列表中查看原因，并新建复测任务继续验证。'
  }
  return {
    tone: worstTone(attention),
    label: allLogin ? '需要登录' : '需要处理',
    title: allLogin
      ? `${attention.length} ${itemUnit}需要登录后才能${task.task_type === 'video' ? '播放' : '访问'}`
      : `${attention.length} ${itemUnit}需要处理`,
    summary,
    nextStep,
    statsText,
    relatedTarget: null,
    focusItemId: loginOutcome ? loginOutcome.item.item_id : attention[0].item.item_id,
    focusLabel: loginOutcome ? '查看登录目标' : '查看原因',
    primaryAction,
    primaryLabel,
    loginItemId: loginOutcome ? loginOutcome.item.item_id : null,
    retryItemIds: primaryAction === 'retry' ? retryIds : [],
    retestTargets,
    retestLabel,
    quotaNote,
  }
}

export function isProblemStatus(status: SampleStatus): boolean {
  return PROBLEM_STATUSES.has(status)
}
