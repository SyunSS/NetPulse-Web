import type { TaskType } from '@/types/contracts'
import { TASK_TYPE_LABELS } from '@/utils/labels'
import { validateTarget } from '@/utils/targets'

export interface PlanImportEntry {
  taskType: TaskType
  target: string
  line: number
}

export interface PlanImportParseResult {
  entries: PlanImportEntry[]
  errors: string[]
}

const SECTIONS: Record<string, TaskType> = {
  site: 'website',
  website: 'website',
  '网站': 'website',
  '网页': 'website',
  '网站测试': 'website',
  '网页打开': 'website',
  video: 'video',
  '视频': 'video',
  '视频测试': 'video',
  '视频播放': 'video',
  download: 'download',
  '下载': 'download',
  '下载测试': 'download',
  '文件下载': 'download',
  ping: 'ping',
  '连通': 'ping',
  '连通性': 'ping',
  '网络连通': 'ping',
  'ping测试': 'ping',
}

function parseSection(line: string): { kind: 'none' } | { kind: 'invalid' } | { kind: 'type'; taskType: TaskType } {
  const bracketed = /^\[([^\]\n]+)\]$/.exec(line)
  const colon = /^([^:：\s]+)[:：]$/.exec(line)
  const raw = bracketed?.[1] ?? colon?.[1]
  if (!raw) return { kind: 'none' }
  const taskType = SECTIONS[raw.trim().toLowerCase()]
  return taskType ? { kind: 'type', taskType } : { kind: 'invalid' }
}

export function parsePlanImport(text: string): PlanImportParseResult {
  const entries: PlanImportEntry[] = []
  const errors: string[] = []
  let current: TaskType = 'website'
  const lines = text.replace(/^\uFEFF/, '').split(/\r?\n/)
  lines.forEach((raw, index) => {
    const line = raw.trim()
    if (!line || line.startsWith('#') || line.startsWith('//')) return
    const section = parseSection(line)
    if (section.kind === 'type') {
      current = section.taskType
      return
    }
    if (section.kind === 'invalid') {
      errors.push(`第 ${index + 1} 行：无法识别的类型分区“${line}”。`)
      return
    }
    const issue = validateTarget(current, line)
    if (issue) {
      errors.push(`第 ${index + 1} 行（${TASK_TYPE_LABELS[current]}）：${issue}`)
      return
    }
    entries.push({ taskType: current, target: line, line: index + 1 })
  })
  return { entries, errors }
}
