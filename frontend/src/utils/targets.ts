import type { TaskType } from '@/types/contracts'

export function validateTarget(type: TaskType, target: string): string {
  if (target.length > 2048) return '目标超过 2048 个字符。'
  if (/\s/.test(target)) return '目标包含空白字符。'
  if (type === 'ping') {
    const host = target.replace(/^\[|\]$/g, '')
    if (!host) return 'Ping 目标不能为空。'
    if (target.includes('/') || target.includes('@')) return 'Ping 目标必须是主机名或 IP 地址。'
    return ''
  }
  let parsed: URL
  try {
    parsed = new URL(target)
  } catch {
    return '目标必须是带主机名的 http(s) 绝对 URL。'
  }
  if ((parsed.protocol !== 'http:' && parsed.protocol !== 'https:') || !parsed.hostname) {
    return '目标必须是带主机名的 http(s) 绝对 URL。'
  }
  return ''
}
