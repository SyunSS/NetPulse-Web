import type { OverviewQuery } from '@/types/contracts'

const formatterCache = new Map<string, Intl.DateTimeFormat>()

function formatterFor(timeZone: string): Intl.DateTimeFormat {
  const cached = formatterCache.get(timeZone)
  if (cached) return cached
  const formatter = new Intl.DateTimeFormat('en-US', {
    timeZone,
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    hourCycle: 'h23',
  })
  formatterCache.set(timeZone, formatter)
  return formatter
}

interface LocalParts {
  year: number
  month: number
  day: number
  hour: number
  minute: number
  second: number
}

function localParts(date: Date, timeZone: string): LocalParts {
  const parts = formatterFor(timeZone).formatToParts(date)
  const read = (type: Intl.DateTimeFormatPartTypes): number => {
    const value = parts.find((part) => part.type === type)?.value
    return value === undefined ? 0 : Number(value)
  }
  return {
    year: read('year'),
    month: read('month'),
    day: read('day'),
    hour: read('hour'),
    minute: read('minute'),
    second: read('second'),
  }
}

function offsetMs(date: Date, timeZone: string): number {
  const parts = localParts(date, timeZone)
  const localAsUtc = Date.UTC(parts.year, parts.month - 1, parts.day, parts.hour, parts.minute, parts.second)
  const actual = Math.floor(date.getTime() / 1000) * 1000
  return localAsUtc - actual
}

function localToUtc(year: number, month: number, day: number, hour: number, minute: number, timeZone: string): Date {
  const naive = Date.UTC(year, month - 1, day, hour, minute, 0, 0)
  const firstOffset = offsetMs(new Date(naive), timeZone)
  let utc = naive - firstOffset
  const secondOffset = offsetMs(new Date(utc), timeZone)
  if (secondOffset !== firstOffset) utc = naive - secondOffset
  return new Date(utc)
}

function normalizeDay(year: number, month: number, day: number): Date {
  return new Date(Date.UTC(year, month - 1, day))
}

function addDays(parts: LocalParts, days: number): LocalParts {
  const date = normalizeDay(parts.year, parts.month, parts.day)
  date.setUTCDate(date.getUTCDate() + days)
  return { ...parts, year: date.getUTCFullYear(), month: date.getUTCMonth() + 1, day: date.getUTCDate() }
}

function startOfWeek(parts: LocalParts): LocalParts {
  const date = normalizeDay(parts.year, parts.month, parts.day)
  const weekday = date.getUTCDay()
  const offset = weekday === 0 ? 6 : weekday - 1
  return addDays(parts, -offset)
}

function addMonths(parts: LocalParts, months: number): LocalParts {
  const date = new Date(Date.UTC(parts.year, parts.month - 1 + months, 1))
  return { ...parts, year: date.getUTCFullYear(), month: date.getUTCMonth() + 1, day: 1 }
}

const MAX_BUCKETS = 240

export function generateTimeBuckets(from: string, to: string, timeZone: string, granularity: OverviewQuery['granularity']): Array<string | null> {
  if (granularity === 'total') return [null]
  const start = new Date(from)
  const end = new Date(to)
  if (Number.isNaN(start.getTime()) || Number.isNaN(end.getTime()) || start.getTime() >= end.getTime()) return []
  const startParts = localParts(start, timeZone)
  const buckets: string[] = []

  if (granularity === 'hour') {
    const aligned = new Date(Date.UTC(startParts.year, startParts.month - 1, startParts.day, startParts.hour, 0, 0))
    let current = aligned.getTime() - offsetMs(new Date(aligned.getTime()), timeZone)
    current = Math.floor(current)
    while (current < end.getTime() && buckets.length < MAX_BUCKETS + 1) {
      buckets.push(new Date(current).toISOString())
      current += 3600 * 1000
    }
  } else if (granularity === 'day' || granularity === 'week') {
    let parts: LocalParts = granularity === 'week' ? startOfWeek(startParts) : { ...startParts, hour: 0, minute: 0, second: 0 }
    for (let index = 0; index < MAX_BUCKETS + 1; index += 1) {
      const bucket = localToUtc(parts.year, parts.month, parts.day, 0, 0, timeZone)
      if (bucket.getTime() >= end.getTime()) break
      buckets.push(bucket.toISOString())
      parts = addDays(parts, granularity === 'week' ? 7 : 1)
    }
  } else if (granularity === 'month') {
    let parts: LocalParts = { ...startParts, day: 1, hour: 0, minute: 0, second: 0 }
    for (let index = 0; index < MAX_BUCKETS + 1; index += 1) {
      const bucket = localToUtc(parts.year, parts.month, 1, 0, 0, timeZone)
      if (bucket.getTime() >= end.getTime()) break
      buckets.push(bucket.toISOString())
      parts = addMonths(parts, 1)
    }
  }

  if (buckets.length > MAX_BUCKETS) return []
  return buckets
}
