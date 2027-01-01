import { reactive } from 'vue'

const GUIDE_STORAGE_KEY = 'netpulse.guide.v1'
const START_TIP_KEY = 'netpulse.starttip.v1'

interface StoredGuide {
  step?: string
  done?: boolean
}

function readStored(): StoredGuide {
  try {
    const raw = localStorage.getItem(GUIDE_STORAGE_KEY)
    if (!raw) return {}
    const parsed = JSON.parse(raw) as StoredGuide
    return parsed && typeof parsed === 'object' ? parsed : {}
  } catch {
    localStorage.removeItem(GUIDE_STORAGE_KEY)
    return {}
  }
}

function writeStored(value: StoredGuide): void {
  try {
    localStorage.setItem(GUIDE_STORAGE_KEY, JSON.stringify(value))
  } catch {
    // 本地存储不可用时只影响引导进度记忆，不阻断操作。
  }
}

export const guideState = reactive({
  open: false,
  step: readStored().step || 'start',
  seen: readStored().done === true,
  tipDismissed: isStartTipDismissed(),
})

export function openGuide(step?: string): void {
  if (step) guideState.step = step
  guideState.open = true
  dismissStartTip()
}

export function closeGuide(): void {
  guideState.open = false
}

export function setGuideStep(step: string): void {
  guideState.step = step
  const stored = readStored()
  writeStored({ ...stored, step, done: guideState.seen })
}

export function markGuideSeen(): void {
  guideState.seen = true
  const stored = readStored()
  writeStored({ ...stored, done: true })
}

export function isStartTipDismissed(): boolean {
  try {
    return localStorage.getItem(START_TIP_KEY) === 'dismissed'
  } catch {
    return true
  }
}

export function dismissStartTip(): void {
  guideState.tipDismissed = true
  try {
    localStorage.setItem(START_TIP_KEY, 'dismissed')
  } catch {
    // 忽略不可写入的浏览器存储。
  }
}

export function resetGuideMemory(): void {
  try {
    localStorage.removeItem(GUIDE_STORAGE_KEY)
    localStorage.removeItem(START_TIP_KEY)
  } catch {
    // 忽略不可写入的浏览器存储。
  }
  guideState.step = 'start'
  guideState.seen = false
  guideState.tipDismissed = false
}
