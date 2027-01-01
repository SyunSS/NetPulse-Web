import type { Unit } from '@/types/contracts'

function fixed(value: number, digits: number): string {
  return value.toLocaleString('zh-CN', {
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
  })
}

export function formatPercent(rate: number | null | undefined, digits = 1): string {
  if (rate === null || rate === undefined || !Number.isFinite(rate)) return '—'
  return `${fixed(rate * 100, digits)}%`
}

export function formatRatioValue(value: number | null | undefined, precision: number): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return '—'
  return formatPercent(value, Math.min(Math.max(precision, 0), 2))
}

function formatBytes(value: number): string {
  const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB']
  let amount = Math.abs(value)
  let index = 0
  while (amount >= 1024 && index < units.length - 1) {
    amount /= 1024
    index += 1
  }
  const signed = value < 0 ? -amount : amount
  return `${fixed(signed, index === 0 ? 0 : 1)} ${units[index]}`
}

export function formatUnitValue(value: number | null | undefined, unit: Unit, precision = 0): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return '—'
  switch (unit) {
    case 'ms':
      return `${fixed(value, precision)} ms`
    case 'byte':
      return formatBytes(value)
    case 'byte_per_second':
      return `${formatBytes(value)}/s`
    case 'frame_per_second':
      return `${fixed(value, Math.min(precision, 1))} fps`
    case 'ratio':
      return formatRatioValue(value, precision)
    case 'score':
      return fixed(value, Math.max(precision, 2))
    case 'status_code':
      return String(Math.round(value))
    case 'count':
      return fixed(value, precision)
    case 'px':
      return `${fixed(value, precision)} px`
    default:
      return fixed(value, precision)
  }
}

export function defaultPrecisionForUnit(unit: Unit): number {
  switch (unit) {
    case 'ms':
    case 'px':
    case 'byte_per_second':
      return 1
    case 'frame_per_second':
      return 1
    case 'score':
      return 3
    case 'ratio':
      return 2
    case 'byte':
    case 'count':
    case 'status_code':
    default:
      return 0
  }
}

export function formatCount(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return '—'
  return fixed(value, 0)
}

export function formatInteger(value: number | null | undefined): string {
  return formatCount(value)
}

export function formatBoolean(value: boolean): string {
  return value ? '是' : '否'
}

function safeDate(value: string | null | undefined): Date | null {
  if (!value) return null
  const date = new Date(value)
  return Number.isNaN(date.getTime()) ? null : date
}

interface DateTimeOptions {
  timeZone?: string
  dateStyle?: 'full' | 'long' | 'medium' | 'short'
  timeStyle?: 'full' | 'long' | 'medium' | 'short'
}

function formatWithIntl(value: string | null | undefined, timeZone: string | undefined, options: Intl.DateTimeFormatOptions, fallback = '—'): string {
  const date = safeDate(value)
  if (!date) return fallback
  try {
    return new Intl.DateTimeFormat('zh-CN', { ...options, timeZone: timeZone || undefined }).format(date)
  } catch {
    return new Intl.DateTimeFormat('zh-CN', options).format(date)
  }
}

export function formatDateTime(value: string | null | undefined, timeZone?: string): string {
  return formatWithIntl(value, timeZone, { year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false })
}

export function formatDateTimeShort(value: string | null | undefined, timeZone?: string): string {
  return formatWithIntl(value, timeZone, { month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', hour12: false })
}

export function formatTime(value: string | null | undefined, timeZone?: string): string {
  return formatWithIntl(value, timeZone, { hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false })
}

export function formatRange(from: string | null | undefined, to: string | null | undefined, timeZone?: string): string {
  return `${formatDateTime(from, timeZone)} 至 ${formatDateTime(to, timeZone)}`
}

export function formatBucketLabel(
  bucketStart: string | null,
  granularity: string,
  timeZone: string,
): string {
  if (bucketStart === null) return '全部时段'
  const date = safeDate(bucketStart)
  if (!date) return bucketStart
  const timeZoneOption = timeZone || undefined
  switch (granularity) {
    case 'hour':
      return formatWithIntl(bucketStart, timeZoneOption, { month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', hour12: false })
    case 'day':
      return formatWithIntl(bucketStart, timeZoneOption, { month: '2-digit', day: '2-digit' })
    case 'week':
      return `${formatWithIntl(bucketStart, timeZoneOption, { month: '2-digit', day: '2-digit' })} 周`
    case 'month':
      return formatWithIntl(bucketStart, timeZoneOption, { year: 'numeric', month: '2-digit' })
    case 'total':
    default:
      return '全部时段'
  }
}

export function formatAxisLabel(bucketStart: string | null, granularity: string, timeZone: string): string {
  if (bucketStart === null) return '全部'
  const timeZoneOption = timeZone || undefined
  switch (granularity) {
    case 'hour': {
      const hour = formatWithIntl(bucketStart, timeZoneOption, { hour: '2-digit', hourCycle: 'h23' })
      if (hour === '00') return formatWithIntl(bucketStart, timeZoneOption, { month: '2-digit', day: '2-digit' })
      return formatWithIntl(bucketStart, timeZoneOption, { hour: '2-digit', minute: '2-digit', hour12: false })
    }
    case 'day':
    case 'week':
      return formatWithIntl(bucketStart, timeZoneOption, { month: '2-digit', day: '2-digit' })
    case 'month':
      return formatWithIntl(bucketStart, timeZoneOption, { year: 'numeric', month: '2-digit' })
    default:
      return '全部'
  }
}

export function durationBetween(start: string | null | undefined, end: string | null | undefined): string {
  const from = safeDate(start)
  const to = safeDate(end)
  if (!from || !to || to.getTime() < from.getTime()) return '—'
  const totalSeconds = Math.round((to.getTime() - from.getTime()) / 1000)
  if (totalSeconds < 60) return `${totalSeconds} 秒`
  const minutes = Math.floor(totalSeconds / 60)
  const seconds = totalSeconds % 60
  if (minutes < 60) return `${minutes} 分 ${seconds} 秒`
  const hours = Math.floor(minutes / 60)
  return `${hours} 小时 ${minutes % 60} 分`
}

export function formatCoverage(numerator: number, denominator: number, rate: number | null): string {
  if (denominator === 0) return `0 / 0（无测试项）`
  return `${formatInteger(numerator)} / ${formatInteger(denominator)}（${formatPercent(rate)}）`
}

export function formatTimestampInput(value: string | null | undefined): string {
  const date = safeDate(value)
  if (!date) return ''
  const local = new Date(date.getTime() - date.getTimezoneOffset() * 60000)
  return local.toISOString().slice(0, 16)
}

export function isoFromLocalInput(value: string): string | null {
  if (!value) return null
  const date = new Date(value)
  if (Number.isNaN(date.getTime())) return null
  return date.toISOString()
}
