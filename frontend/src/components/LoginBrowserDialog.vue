<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, useId, watch } from 'vue'
import { AnimatePresence, motion } from 'motion-v'
import { fadeFast, resolveMotionElement, springSoft } from '@/utils/motion'
import { ApiError, apiErrorDetail, apiErrorMessage, isMissingEndpoint } from '@/api/http'
import {
  browserSessionStreamUrl,
  closeBrowserSession,
  createBrowserSession,
  getBrowserSession,
  isBrowserSessionGone,
  listBrowserSessions,
  parseBrowserSessionMessage,
  type BrowserPointerButton,
  type BrowserSession,
  type BrowserSessionCommand,
  type CreateBrowserSessionInput,
} from '@/api/login_browser'

type Phase = 'idle' | 'creating' | 'connecting' | 'waiting' | 'streaming' | 'reconnecting' | 'closed' | 'expired' | 'error'
type CloseMode = 'dismiss' | 'save'

const PLATFORM_LABELS: Record<string, string> = {
  youtube: 'YouTube',
  bilibili: '哔哩哔哩',
  sohu: '搜狐视频',
  youku: '优酷',
  mgtv: '芒果TV',
  pptv: 'PPTV',
  qq: '腾讯视频',
}

const MAX_RECONNECT_ATTEMPTS = 3
const RECONNECT_DELAYS_MS = [600, 1500, 3000]
const STABLE_CONNECTION_MS = 5000
const FUNCTION_KEY_CODES: Record<string, string> = {
  Enter: 'Enter',
  Backspace: 'Backspace',
  Tab: 'Tab',
  Escape: 'Escape',
  ArrowUp: 'ArrowUp',
  ArrowDown: 'ArrowDown',
  ArrowLeft: 'ArrowLeft',
  ArrowRight: 'ArrowRight',
  Delete: 'Delete',
  Home: 'Home',
  End: 'End',
  PageUp: 'PageUp',
  PageDown: 'PageDown',
}
const COMBO_LETTERS = new Set(['a', 'c', 'x', 'z', 'y'])
const COMBO_FUNCTION_KEYS = new Set([
  'Backspace',
  'Delete',
  'ArrowLeft',
  'ArrowRight',
  'ArrowUp',
  'ArrowDown',
  'Home',
  'End',
  'Tab',
  'Enter',
])
const CONTROL_COMMANDS: Record<'reload' | 'back' | 'forward', BrowserSessionCommand> = {
  reload: { type: 'reload' },
  back: { type: 'back' },
  forward: { type: 'forward' },
}

const props = defineProps<{
  open: boolean
  targetUrl: string
  platform?: string
}>()

const emit = defineEmits<{
  (event: 'saved'): void
  (event: 'close'): void
}>()

const idBase = useId()
const titleId = `np-login-title-${idBase}`
const descId = `np-login-desc-${idBase}`
const addressId = `np-login-address-${idBase}`
const addressErrorId = `np-login-address-error-${idBase}`

const dialogRef = ref<HTMLElement | null>(null)
function setDialogRef(value: unknown): void {
  dialogRef.value = resolveMotionElement(value)
}
const closeButtonRef = ref<HTMLButtonElement | null>(null)
const canvasRef = ref<HTMLCanvasElement | null>(null)
const keyboardRef = ref<HTMLInputElement | null>(null)
const addressRef = ref<HTMLInputElement | null>(null)

const phase = ref<Phase>('idle')
const session = ref<BrowserSession | null>(null)
const sessionClosed = ref(false)
const actionError = ref('')
const actionDetail = ref('')
const serverMessage = ref('')
const streamWarning = ref('')
const frameWarning = ref('')
const closeError = ref('')
const closeDetail = ref('')
const savedNotice = ref('')
const pendingClose = ref<CloseMode | null>(null)
const addressInput = ref('')
const addressEditing = ref(false)
const addressError = ref('')
const currentUrl = ref('')
const title = ref('')
const keyboardFocused = ref(false)
const reconnectAttempt = ref(0)
const hasFrame = ref(false)
const frameWidth = ref(0)
const frameHeight = ref(0)
const resumable = ref<BrowserSession[]>([])
const resumableLoading = ref(false)
const resumableLoaded = ref(false)
const resumableError = ref('')

let runSequence = 0
let pendingCreate: { run: number; promise: Promise<BrowserSession> } | null = null
let socket: WebSocket | null = null
let reconnectTimer: number | null = null
let stableTimer: number | null = null
let frameEpoch = 0
let lastFrameSequence = -1
let pendingFrame: { image: string; width: number; height: number; epoch: number } | null = null
let decodingFrame = false
let previousFocus: HTMLElement | null = null
let previousBodyOverflow: string | null = null
let activePointerId: number | null = null
let activePointerButton: BrowserPointerButton = 'left'
let lastPointerPoint: { x: number; y: number } | null = null
let moveFrame: number | null = null
let pendingMove: { x: number; y: number } | null = null
let wheelFrame: number | null = null
let pendingWheel: { x: number; y: number; delta_x: number; delta_y: number } | null = null
let composing = false

const hasSession = computed(() => !!session.value && !sessionClosed.value)
const busyClosing = computed(() => pendingClose.value !== null)
const canSend = computed(() => hasSession.value && (phase.value === 'waiting' || phase.value === 'streaming'))
const canSave = computed(
  () => hasSession.value && hasFrame.value && phase.value !== 'expired' && phase.value !== 'closed' && !busyClosing.value,
)
const platformLabel = computed(() => {
  const platform = (session.value?.profile_platform || props.platform || '').trim()
  if (!platform) return '通用'
  return PLATFORM_LABELS[platform] ?? platform
})
const expiryLabel = computed(() => {
  if (sessionClosed.value || phase.value === 'expired' || phase.value === 'closed') return ''
  const raw = session.value?.expires_at ?? ''
  if (!raw) return ''
  const time = new Date(raw)
  if (Number.isNaN(time.getTime())) return ''
  return `会话有效至 ${time.toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit', hour12: false })}`
})
const statusTone = computed<'busy' | 'ok' | 'warn' | 'fail' | 'neutral'>(() => {
  if (phase.value === 'streaming') return 'ok'
  if (phase.value === 'reconnecting' || phase.value === 'expired') return 'warn'
  if (phase.value === 'error') return 'fail'
  if (phase.value === 'creating' || phase.value === 'connecting' || phase.value === 'waiting') return 'busy'
  return 'neutral'
})
const statusLabel = computed(() => {
  switch (phase.value) {
    case 'creating':
      return '正在创建登录会话'
    case 'connecting':
      return '正在连接实时画面'
    case 'waiting':
      return '已连接，等待画面'
    case 'streaming':
      return '实时画面已连接'
    case 'reconnecting':
      return `正在重连（${reconnectAttempt.value}/${MAX_RECONNECT_ATTEMPTS}）`
    case 'expired':
      return '登录会话已过期或已结束'
    case 'closed':
      return '登录会话已关闭'
    case 'error':
      return '登录会话异常'
    default:
      return '正在准备登录窗口'
  }
})
const stageBlocked = computed(
  () =>
    !hasFrame.value ||
    phase.value === 'idle' ||
    phase.value === 'creating' ||
    phase.value === 'connecting' ||
    phase.value === 'error' ||
    phase.value === 'expired' ||
    phase.value === 'closed',
)
const overlayBusy = computed(
  () =>
    phase.value === 'idle' ||
    phase.value === 'creating' ||
    phase.value === 'connecting' ||
    phase.value === 'waiting' ||
    phase.value === 'reconnecting',
)
const overlayDetail = computed(() => {
  switch (phase.value) {
    case 'creating':
      return '正在向后端申请独立的浏览器会话，稍后会自动建立实时画面连接。'
    case 'connecting':
      return '会话已建立，正在建立实时画面连接。'
    case 'waiting':
      return '实时连接已建立，等待浏览器推送第一帧画面。'
    case 'reconnecting':
      return `实时连接中断，已自动重试 ${reconnectAttempt.value} / ${MAX_RECONNECT_ATTEMPTS} 次；恢复后画面会继续显示。`
    case 'error':
      return actionError.value || serverMessage.value || '登录会话出现异常。'
    case 'expired':
      return serverMessage.value || '登录会话已过期或已结束，登录状态未保存。请重新建立会话或关闭窗口。'
    case 'closed':
      return serverMessage.value || '登录会话已关闭，登录状态未保存。请重新建立会话或关闭窗口。'
    default:
      return '正在准备登录窗口。'
  }
})
const notices = computed(() => {
  const items: string[] = []
  if (!stageBlocked.value && serverMessage.value) items.push(serverMessage.value)
  if (!stageBlocked.value && streamWarning.value) items.push(streamWarning.value)
  if (frameWarning.value) items.push(frameWarning.value)
  return items
})
const canvasStyle = computed(() => ({
  aspectRatio: frameWidth.value > 0 && frameHeight.value > 0 ? `${frameWidth.value} / ${frameHeight.value}` : '16 / 9',
}))
const canvasLabel = computed(() =>
  hasFrame.value ? '登录网页实时画面，点击画面后可输入。' : '登录网页实时画面，等待画面载入。',
)

function normalizeAddress(raw: string): string {
  const trimmed = raw.trim()
  if (!trimmed) return ''
  if (/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(trimmed)) return trimmed
  return `https://${trimmed}`
}

function isHttpAddress(value: string): boolean {
  try {
    const url = new URL(value)
    return url.protocol === 'http:' || url.protocol === 'https:'
  } catch {
    return false
  }
}

function buildTargetUrl(): string {
  const value = normalizeAddress(props.targetUrl)
  return value && isHttpAddress(value) ? value : ''
}

function describeApiFailure(cause: unknown, fallback: string): string {
  if (isMissingEndpoint(cause)) return '后端未提供浏览器会话接口，无法完成登录窗口操作。'
  if (cause instanceof ApiError && cause.status === 401) return '登录凭证已失效，请重新登录后重新打开登录窗口。'
  return apiErrorMessage(cause, fallback)
}

function clearTimers(): void {
  if (reconnectTimer !== null) {
    clearTimeout(reconnectTimer)
    reconnectTimer = null
  }
  if (stableTimer !== null) {
    clearTimeout(stableTimer)
    stableTimer = null
  }
}

function cancelPointerFrames(): void {
  if (moveFrame !== null) {
    cancelAnimationFrame(moveFrame)
    moveFrame = null
  }
  if (wheelFrame !== null) {
    cancelAnimationFrame(wheelFrame)
    wheelFrame = null
  }
  pendingMove = null
  pendingWheel = null
}

function stopStream(): void {
  clearTimers()
  cancelPointerFrames()
  if (socket) {
    const closingSocket = socket
    socket = null
    closingSocket.onopen = null
    closingSocket.onmessage = null
    closingSocket.onerror = null
    closingSocket.onclose = null
    try {
      closingSocket.close()
    } catch {
      // 连接已由浏览器关闭时 close 可能抛错
    }
  }
}

function lockDialogEnvironment(): void {
  previousFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null
  previousBodyOverflow = document.body.style.overflow
  document.body.style.overflow = 'hidden'
}

function restoreDialogEnvironment(): void {
  if (previousBodyOverflow !== null) {
    document.body.style.overflow = previousBodyOverflow
    previousBodyOverflow = null
  }
  if (previousFocus && previousFocus.isConnected) previousFocus.focus()
  previousFocus = null
}

function resetDialogState(): void {
  runSequence += 1
  stopStream()
  frameEpoch += 1
  phase.value = 'idle'
  session.value = null
  sessionClosed.value = false
  actionError.value = ''
  actionDetail.value = ''
  serverMessage.value = ''
  streamWarning.value = ''
  frameWarning.value = ''
  closeError.value = ''
  closeDetail.value = ''
  savedNotice.value = ''
  pendingClose.value = null
  addressInput.value = ''
  addressEditing.value = false
  addressError.value = ''
  currentUrl.value = ''
  title.value = ''
  keyboardFocused.value = false
  reconnectAttempt.value = 0
  hasFrame.value = false
  frameWidth.value = 0
  frameHeight.value = 0
  resumable.value = []
  resumableLoading.value = false
  resumableLoaded.value = false
  resumableError.value = ''
  activePointerId = null
  activePointerButton = 'left'
  lastPointerPoint = null
  lastFrameSequence = -1
  pendingFrame = null
  decodingFrame = false
  composing = false
}

function leaveDialog(): void {
  runSequence += 1
  stopStream()
  frameEpoch += 1
  const active = session.value
  if (active && !sessionClosed.value && pendingClose.value === null) {
    sessionClosed.value = true
    void closeBrowserSession(active.session_id).catch(() => undefined)
  }
  session.value = null
  sessionClosed.value = true
  phase.value = 'idle'
  pendingClose.value = null
  hasFrame.value = false
  frameWidth.value = 0
  frameHeight.value = 0
  activePointerId = null
  lastPointerPoint = null
  pendingFrame = null
  decodingFrame = false
  keyboardFocused.value = false
  restoreDialogEnvironment()
}

function applySnapshot(next: BrowserSession, fallbackUrl = ''): void {
  const url = next.current_url || fallbackUrl
  if (url) {
    currentUrl.value = url
    if (!addressEditing.value) addressInput.value = url
  }
  title.value = next.title
}

function applyState(url: string, nextTitle: string): void {
  if (url) {
    currentUrl.value = url
    if (!addressEditing.value) addressInput.value = url
  }
  title.value = nextTitle
}

function onAddressFocus(): void {
  addressEditing.value = true
}

function onAddressBlur(): void {
  addressEditing.value = false
}

function onAddressCancel(): void {
  addressInput.value = currentUrl.value
  addressError.value = ''
  addressEditing.value = false
  addressRef.value?.blur()
}

function onAddressSubmit(): void {
  addressError.value = ''
  const value = normalizeAddress(addressInput.value)
  if (!value) {
    addressError.value = '请输入要访问的地址。'
    return
  }
  if (!isHttpAddress(value)) {
    addressError.value = '地址仅支持 http 或 https。'
    return
  }
  if (!sendCommand({ type: 'navigate', url: value })) {
    addressError.value = '实时连接未就绪，无法导航；请等待连接恢复。'
    return
  }
  addressEditing.value = false
  addressInput.value = value
  addressRef.value?.blur()
}

function sendCommand(command: BrowserSessionCommand): boolean {
  if (!socket || socket.readyState !== WebSocket.OPEN) return false
  try {
    socket.send(JSON.stringify(command))
    return true
  } catch {
    return false
  }
}

function sendControl(command: 'reload' | 'back' | 'forward'): void {
  sendCommand(CONTROL_COMMANDS[command])
}

function sendPointer(command: Extract<BrowserSessionCommand, { type: 'pointer' }>): void {
  sendCommand(command)
}

function sendKeyPress(key: string, code?: string): void {
  const command: BrowserSessionCommand = code
    ? { type: 'key', action: 'press', key, code }
    : { type: 'key', action: 'press', key }
  sendCommand(command)
}

function pointerCoordinates(event: PointerEvent | WheelEvent): { x: number; y: number } | null {
  const canvas = canvasRef.value
  if (!canvas || !hasFrame.value || frameWidth.value <= 0 || frameHeight.value <= 0) return null
  const rect = canvas.getBoundingClientRect()
  if (rect.width <= 0 || rect.height <= 0) return null
  const nx = (event.clientX - rect.left) / rect.width
  const ny = (event.clientY - rect.top) / rect.height
  const x = Math.min(frameWidth.value - 1, Math.max(0, Math.round(nx * (frameWidth.value - 1))))
  const y = Math.min(frameHeight.value - 1, Math.max(0, Math.round(ny * (frameHeight.value - 1))))
  return { x, y }
}

function buttonName(button: number): BrowserPointerButton {
  if (button === 1) return 'middle'
  if (button === 2) return 'right'
  return 'left'
}

function queuePointerMove(point: { x: number; y: number }): void {
  pendingMove = point
  if (moveFrame !== null) return
  moveFrame = requestAnimationFrame(() => {
    moveFrame = null
    const next = pendingMove
    pendingMove = null
    if (!next) return
    sendPointer({ type: 'pointer', action: 'move', x: next.x, y: next.y })
  })
}

function focusRemoteKeyboard(): void {
  const input = keyboardRef.value
  if (!input) return
  input.value = ''
  input.focus({ preventScroll: true })
}

function onPointerDown(event: PointerEvent): void {
  if (stageBlocked.value || busyClosing.value) return
  if (event.pointerType === 'mouse' && event.button > 2) return
  if (activePointerId !== null) return
  const point = pointerCoordinates(event)
  if (!point) return
  event.preventDefault()
  focusRemoteKeyboard()
  activePointerId = event.pointerId
  activePointerButton = buttonName(event.button)
  lastPointerPoint = point
  const target = event.currentTarget
  if (target instanceof HTMLElement) {
    try {
      target.setPointerCapture(event.pointerId)
    } catch {
      // 某些触摸设备不支持指针捕获，后续事件仍按画布内坐标处理
    }
  }
  sendPointer({ type: 'pointer', action: 'down', x: point.x, y: point.y, button: activePointerButton })
}

function onPointerMove(event: PointerEvent): void {
  if (stageBlocked.value) return
  if (event.pointerType !== 'mouse' && event.pointerId !== activePointerId) return
  const point = pointerCoordinates(event)
  if (!point) return
  if (event.pointerId === activePointerId) lastPointerPoint = point
  queuePointerMove(point)
}

function endActivePointer(event: PointerEvent, sendUp: boolean): void {
  if (event.pointerId !== activePointerId) return
  if (sendUp) {
    const point = pointerCoordinates(event) ?? lastPointerPoint
    if (point) sendPointer({ type: 'pointer', action: 'up', x: point.x, y: point.y, button: activePointerButton })
  }
  activePointerId = null
  lastPointerPoint = null
  const target = event.currentTarget
  if (target instanceof HTMLElement && target.hasPointerCapture(event.pointerId)) {
    try {
      target.releasePointerCapture(event.pointerId)
    } catch {
      // 指针捕获已由浏览器释放
    }
  }
}

function onPointerUp(event: PointerEvent): void {
  if (event.pointerId !== activePointerId) return
  event.preventDefault()
  endActivePointer(event, true)
}

function onPointerCancel(event: PointerEvent): void {
  endActivePointer(event, true)
}

function onPointerLost(event: PointerEvent): void {
  endActivePointer(event, true)
}

function onWindowBlur(): void {
  if (activePointerId === null) return
  if (lastPointerPoint) {
    sendPointer({ type: 'pointer', action: 'up', x: lastPointerPoint.x, y: lastPointerPoint.y, button: activePointerButton })
  }
  activePointerId = null
  lastPointerPoint = null
}

function onWheel(event: WheelEvent): void {
  if (stageBlocked.value || busyClosing.value) return
  const point = pointerCoordinates(event)
  if (!point) return
  event.preventDefault()
  const factor = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? 400 : 1
  const deltaX = event.deltaX * factor
  const deltaY = event.deltaY * factor
  if (deltaX === 0 && deltaY === 0) return
  pendingWheel = {
    x: point.x,
    y: point.y,
    delta_x: (pendingWheel?.delta_x ?? 0) + deltaX,
    delta_y: (pendingWheel?.delta_y ?? 0) + deltaY,
  }
  if (wheelFrame !== null) return
  wheelFrame = requestAnimationFrame(() => {
    wheelFrame = null
    const wheel = pendingWheel
    pendingWheel = null
    if (!wheel || stageBlocked.value) return
    sendPointer({ type: 'pointer', action: 'wheel', ...wheel })
  })
}

function isAllowedComboKey(key: string): boolean {
  if (key.length === 1) return COMBO_LETTERS.has(key.toLowerCase())
  return COMBO_FUNCTION_KEYS.has(key)
}

function buildComboKey(event: KeyboardEvent, key: string): string {
  const parts: string[] = []
  if (event.ctrlKey) parts.push('Control')
  if (event.altKey) parts.push('Alt')
  if (event.shiftKey) parts.push('Shift')
  if (event.metaKey) parts.push('Meta')
  parts.push(key.length === 1 ? key.toUpperCase() : key)
  return parts.join('+')
}

function onRemoteKeydown(event: KeyboardEvent): void {
  if (event.isComposing || composing || event.key === 'Process' || event.keyCode === 229) return
  if ((event.ctrlKey || event.metaKey) && event.key === '.') return

  const hasModifier = event.ctrlKey || event.metaKey || event.altKey
  if (hasModifier) {
    const lower = event.key.length === 1 ? event.key.toLowerCase() : event.key
    if (lower === 'v') return
    if (!isAllowedComboKey(event.key)) return
    event.preventDefault()
    event.stopPropagation()
    sendKeyPress(buildComboKey(event, event.key), event.code)
    return
  }

  if (event.shiftKey && COMBO_FUNCTION_KEYS.has(event.key)) {
    event.preventDefault()
    event.stopPropagation()
    sendKeyPress(buildComboKey(event, event.key), event.code)
    return
  }

  if (event.key === ' ') {
    event.preventDefault()
    event.stopPropagation()
    sendKeyPress('Space', event.code || 'Space')
    return
  }

  const functionCode = FUNCTION_KEY_CODES[event.key]
  if (functionCode) {
    event.preventDefault()
    event.stopPropagation()
    sendKeyPress(event.key, event.code || functionCode)
  }
}

function flushKeyboardText(): void {
  const input = keyboardRef.value
  if (!input) return
  const text = input.value
  input.value = ''
  if (text) sendCommand({ type: 'key', action: 'text', text })
}

function onKeyboardInput(event: Event): void {
  const inputEvent = event as InputEvent
  if (composing || inputEvent.isComposing) return
  flushKeyboardText()
}

function onCompositionStart(): void {
  composing = true
  if (keyboardRef.value) keyboardRef.value.value = ''
}

function onCompositionEnd(): void {
  composing = false
  flushKeyboardText()
}

function onKeyboardFocus(): void {
  keyboardFocused.value = true
}

function onKeyboardBlur(): void {
  keyboardFocused.value = false
  if (composing) {
    composing = false
    if (keyboardRef.value) keyboardRef.value.value = ''
  }
}

function wakeReconnectAttempt(): void {
  if (stableTimer !== null) {
    clearTimeout(stableTimer)
    stableTimer = null
  }
  if (reconnectAttempt.value !== 0) reconnectAttempt.value = 0
}

function queueFrame(frame: { image: string; width: number; height: number; sequence: number }, epoch: number): void {
  if (Number.isFinite(frame.sequence)) {
    if (frame.sequence <= lastFrameSequence) return
    lastFrameSequence = frame.sequence
  }
  wakeReconnectAttempt()
  streamWarning.value = ''
  pendingFrame = { image: frame.image, width: frame.width, height: frame.height, epoch }
  flushFrames()
}

function flushFrames(): void {
  if (decodingFrame || !pendingFrame) return
  const frame = pendingFrame
  pendingFrame = null
  decodingFrame = true
  const image = new Image()
  image.decoding = 'async'
  image.onload = () => {
    decodingFrame = false
    if (frame.epoch === frameEpoch && props.open) {
      const canvas = canvasRef.value
      const context = canvas?.getContext('2d')
      if (canvas && context) {
        if (canvas.width !== frame.width) canvas.width = frame.width
        if (canvas.height !== frame.height) canvas.height = frame.height
        try {
          context.drawImage(image, 0, 0, frame.width, frame.height)
          frameWidth.value = frame.width
          frameHeight.value = frame.height
          hasFrame.value = true
          frameWarning.value = ''
          if (phase.value === 'waiting' || phase.value === 'reconnecting' || phase.value === 'connecting') {
            phase.value = 'streaming'
          }
        } catch {
          frameWarning.value = '画面帧绘制失败，等待下一帧。'
        }
      }
    }
    flushFrames()
  }
  image.onerror = () => {
    decodingFrame = false
    frameWarning.value = '画面帧解码失败，等待下一帧。'
    flushFrames()
  }
  image.src = frame.image.startsWith('data:') ? frame.image : `data:image/jpeg;base64,${frame.image}`
}

function handleServerMessage(raw: unknown, epoch: number): void {
  const message = parseBrowserSessionMessage(raw)
  if (!message) return
  if (message.type === 'frame') {
    queueFrame(message, epoch)
    return
  }
  if (message.type === 'state') {
    applyState(message.url, message.title)
    return
  }
  streamWarning.value = ''
  serverMessage.value = message.message
}

function markSessionEnded(kind: 'expired' | 'closed', message?: string): void {
  stopStream()
  sessionClosed.value = true
  phase.value = kind
  if (message) {
    serverMessage.value = message
  } else if (!serverMessage.value) {
    serverMessage.value =
      kind === 'expired' ? '登录会话已过期或已结束。' : '登录会话已关闭。'
  }
}

function connectStream(): void {
  const active = session.value
  if (!active || !props.open) return
  stopStream()
  const run = runSequence
  frameEpoch += 1
  const epoch = frameEpoch
  lastFrameSequence = -1
  pendingFrame = null
  let nextSocket: WebSocket
  try {
    nextSocket = new WebSocket(browserSessionStreamUrl(active))
  } catch (cause) {
    phase.value = 'error'
    actionError.value = '无法建立实时画面连接。'
    actionDetail.value = cause instanceof Error ? cause.message : ''
    return
  }
  socket = nextSocket
  phase.value = reconnectAttempt.value > 0 ? 'reconnecting' : 'connecting'

  nextSocket.onopen = () => {
    if (run !== runSequence || socket !== nextSocket) return
    phase.value = 'waiting'
    serverMessage.value = ''
    streamWarning.value = ''
    if (stableTimer !== null) clearTimeout(stableTimer)
    stableTimer = window.setTimeout(() => {
      stableTimer = null
      if (run !== runSequence || socket !== nextSocket) return
      reconnectAttempt.value = 0
    }, STABLE_CONNECTION_MS)
  }
  nextSocket.onmessage = (event) => {
    if (run !== runSequence || socket !== nextSocket) return
    handleServerMessage(event.data, epoch)
  }
  nextSocket.onerror = () => {
    if (run !== runSequence || socket !== nextSocket) return
    streamWarning.value = '实时画面连接出现错误，正在确认连接状态。'
  }
  nextSocket.onclose = () => {
    if (run !== runSequence || socket !== nextSocket) return
    socket = null
    if (stableTimer !== null) {
      clearTimeout(stableTimer)
      stableTimer = null
    }
    void handleStreamClosed(run)
  }
}

async function handleStreamClosed(run: number): Promise<void> {
  if (run !== runSequence || !props.open || pendingClose.value || sessionClosed.value) return
  if (phase.value === 'expired' || phase.value === 'closed' || phase.value === 'error') return
  if (reconnectAttempt.value >= MAX_RECONNECT_ATTEMPTS) {
    phase.value = 'error'
    actionError.value = `实时画面连接已断开，重连 ${MAX_RECONNECT_ATTEMPTS} 次后仍未恢复。请重新建立会话或关闭窗口。`
    actionDetail.value = serverMessage.value
    return
  }
  reconnectAttempt.value += 1
  phase.value = 'reconnecting'
  const delay = RECONNECT_DELAYS_MS[Math.min(reconnectAttempt.value - 1, RECONNECT_DELAYS_MS.length - 1)] ?? 1000
  if (reconnectTimer !== null) clearTimeout(reconnectTimer)
  reconnectTimer = window.setTimeout(() => {
    reconnectTimer = null
    void reconnectStream(run)
  }, delay)
}

async function reconnectStream(run: number): Promise<void> {
  if (run !== runSequence || !props.open || pendingClose.value || sessionClosed.value) return
  const active = session.value
  if (!active) return
  try {
    const fresh = await getBrowserSession(active.session_id)
    if (run !== runSequence || !props.open || pendingClose.value) return
    session.value = fresh
    applySnapshot(fresh, currentUrl.value)
    if (fresh.state === 'closed') {
      markSessionEnded('closed')
      return
    }
    if (fresh.state === 'expired') {
      markSessionEnded('expired')
      return
    }
  } catch (cause) {
    if (run !== runSequence || !props.open || pendingClose.value) return
    if (isBrowserSessionGone(cause)) {
      markSessionEnded('expired')
      return
    }
    if (cause instanceof ApiError && cause.status === 401) {
      markSessionEnded('expired', '登录凭证已失效，请重新登录后重新打开登录窗口。')
      return
    }
  }
  if (run !== runSequence || !props.open || pendingClose.value || sessionClosed.value) return
  connectStream()
}

function startSession(): Promise<void> {
  if (!props.open) return Promise.resolve()
  if (pendingCreate && pendingCreate.run === runSequence) return Promise.resolve()
  if (session.value && !sessionClosed.value) return Promise.resolve()
  const run = runSequence
  actionError.value = ''
  actionDetail.value = ''
  serverMessage.value = ''
  streamWarning.value = ''
  frameWarning.value = ''
  closeError.value = ''
  closeDetail.value = ''
  savedNotice.value = ''
  resumable.value = []
  resumableLoaded.value = false
  resumableError.value = ''
  addressEditing.value = false
  addressError.value = ''
  const target = buildTargetUrl()
  if (!target) {
    phase.value = 'error'
    actionError.value = '目标地址无效，仅支持 http 或 https 地址。'
    return Promise.resolve()
  }
  session.value = null
  sessionClosed.value = false
  hasFrame.value = false
  frameWidth.value = 0
  frameHeight.value = 0
  pendingFrame = null
  decodingFrame = false
  lastFrameSequence = -1
  reconnectAttempt.value = 0
  phase.value = 'creating'
  currentUrl.value = target
  title.value = ''
  addressInput.value = target
  const platform = props.platform?.trim()
  const payload: CreateBrowserSessionInput = { target_url: target }
  if (platform) payload.platform = platform
  const request = createBrowserSession(payload)
  const pending = { run, promise: request }
  pendingCreate = pending
  return (async () => {
    try {
      const created = await request
      if (run !== runSequence || !props.open) {
        void closeBrowserSession(created.session_id).catch(() => undefined)
        return
      }
      session.value = created
      sessionClosed.value = false
      applySnapshot(created, target)
      phase.value = 'connecting'
      connectStream()
    } catch (cause) {
      if (run !== runSequence) return
      phase.value = 'error'
      actionError.value = describeApiFailure(cause, '创建登录会话失败。')
      actionDetail.value = apiErrorDetail(cause)
    } finally {
      if (pendingCreate === pending) pendingCreate = null
    }
  })()
}

async function restartSession(): Promise<void> {
  if (!props.open || pendingClose.value) return
  if (pendingCreate && pendingCreate.run === runSequence) return
  const active = session.value
  const previousClosed = sessionClosed.value
  runSequence += 1
  stopStream()
  frameEpoch += 1
  if (active && !previousClosed) {
    try {
      await closeBrowserSession(active.session_id)
    } catch {
      // 旧会话可能已过期，继续尝试建立新会话
    }
  }
  if (!props.open) return
  session.value = null
  sessionClosed.value = false
  phase.value = 'idle'
  hasFrame.value = false
  frameWidth.value = 0
  frameHeight.value = 0
  pendingFrame = null
  decodingFrame = false
  lastFrameSequence = -1
  reconnectAttempt.value = 0
  actionError.value = ''
  actionDetail.value = ''
  serverMessage.value = ''
  streamWarning.value = ''
  frameWarning.value = ''
  closeError.value = ''
  closeDetail.value = ''
  savedNotice.value = ''
  resumable.value = []
  resumableLoaded.value = false
  resumableError.value = ''
  await startSession()
}

async function loadResumable(): Promise<void> {
  if (resumableLoading.value || !props.open) return
  const run = runSequence
  resumableLoading.value = true
  resumableError.value = ''
  try {
    const items = await listBrowserSessions()
    if (run !== runSequence) return
    const target = buildTargetUrl()
    resumable.value = items
      .filter((item) => item.state !== 'closed' && item.state !== 'expired')
      .sort((left, right) => Number(right.current_url === target) - Number(left.current_url === target))
    resumableLoaded.value = true
  } catch (cause) {
    if (run !== runSequence) return
    resumableError.value = describeApiFailure(cause, '读取已有会话失败。')
  } finally {
    if (run === runSequence) resumableLoading.value = false
  }
}

function adoptSession(item: BrowserSession): void {
  if (!props.open || pendingClose.value) return
  if (pendingCreate && pendingCreate.run === runSequence) return
  if (session.value && !sessionClosed.value) return
  runSequence += 1
  stopStream()
  frameEpoch += 1
  session.value = item
  sessionClosed.value = false
  phase.value = 'connecting'
  hasFrame.value = false
  frameWidth.value = 0
  frameHeight.value = 0
  pendingFrame = null
  decodingFrame = false
  lastFrameSequence = -1
  reconnectAttempt.value = 0
  actionError.value = ''
  actionDetail.value = ''
  serverMessage.value = ''
  streamWarning.value = ''
  frameWarning.value = ''
  closeError.value = ''
  closeDetail.value = ''
  savedNotice.value = ''
  resumable.value = []
  resumableLoaded.value = false
  resumableError.value = ''
  addressEditing.value = false
  applySnapshot(item, buildTargetUrl())
  if (!addressInput.value) addressInput.value = currentUrl.value
  connectStream()
}

function commitClose(mode: CloseMode): void {
  sessionClosed.value = true
  stopStream()
  pendingClose.value = null
  closeError.value = ''
  closeDetail.value = ''
  if (mode === 'save') {
    savedNotice.value = '已由你确认保存'
    emit('saved')
  }
  emit('close')
}

async function requestClose(mode: CloseMode): Promise<void> {
  if (pendingClose.value || !props.open) return
  const run = runSequence
  pendingClose.value = mode
  closeError.value = ''
  closeDetail.value = ''
  const inflight = pendingCreate && pendingCreate.run === run ? pendingCreate.promise : null
  if (inflight) {
    try {
      await inflight
    } catch {
      // 创建失败时没有远端会话可关闭
    }
    if (run !== runSequence || !props.open) {
      pendingClose.value = null
      return
    }
  }
  const active = session.value
  if (!active || sessionClosed.value) {
    pendingClose.value = null
    if (run === runSequence && props.open) emit('close')
    return
  }
  try {
    const result = await closeBrowserSession(active.session_id)
    if (run !== runSequence || !props.open) return
    if (!result.closed) {
      pendingClose.value = null
      closeError.value =
        mode === 'save' ? '后端未确认会话关闭，登录状态未保存。请重试“登录完成并保存”。' : '后端未确认会话关闭，会话可能仍在运行。请重试关闭。'
      return
    }
    commitClose(mode)
  } catch (cause) {
    if (run !== runSequence || !props.open) return
    if (isBrowserSessionGone(cause)) {
      if (mode === 'dismiss') {
        commitClose('dismiss')
        return
      }
      pendingClose.value = null
      const message = '登录会话已过期或已结束，登录状态未保存。请关闭窗口后重新登录。'
      closeError.value = message
      markSessionEnded('expired', message)
      return
    }
    pendingClose.value = null
    const message = apiErrorMessage(cause, '请稍后重试。')
    closeError.value =
      mode === 'save'
        ? `保存前关闭登录会话失败，登录状态未保存：${message}`
        : `关闭登录会话失败，会话可能仍在运行：${message}`
    closeDetail.value = apiErrorDetail(cause)
  }
}

function getFocusableElements(): HTMLElement[] {
  const root = dialogRef.value
  if (!root) return []
  return Array.from(
    root.querySelectorAll<HTMLElement>(
      'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
    ),
  ).filter((element) => element.tabIndex >= 0 && element.getClientRects().length > 0)
}

function onDialogKeydown(event: KeyboardEvent): void {
  if ((event.ctrlKey || event.metaKey) && event.key === '.') {
    event.preventDefault()
    void requestClose('dismiss')
    return
  }
  if (event.defaultPrevented || event.key !== 'Tab') return
  if (event.ctrlKey || event.metaKey || event.altKey) return
  const root = dialogRef.value
  if (!root) return
  const focusable = getFocusableElements()
  if (focusable.length === 0) {
    event.preventDefault()
    root.focus()
    return
  }
  const first = focusable[0]
  const last = focusable[focusable.length - 1]
  if (!first || !last) return
  const active = document.activeElement
  if (!focusable.includes(active as HTMLElement)) {
    event.preventDefault()
    ;(event.shiftKey ? last : first).focus()
    return
  }
  if (event.shiftKey && active === first) {
    event.preventDefault()
    last.focus()
    return
  }
  if (!event.shiftKey && active === last) {
    event.preventDefault()
    first.focus()
  }
}

async function enterDialog(): Promise<void> {
  lockDialogEnvironment()
  resetDialogState()
  await nextTick()
  if (!props.open) return
  closeButtonRef.value?.focus()
  await startSession()
}

watch(
  () => props.open,
  (open, previous) => {
    if (open === previous) return
    if (open) void enterDialog()
    else leaveDialog()
  },
)

onMounted(() => {
  window.addEventListener('blur', onWindowBlur)
  if (props.open) void enterDialog()
})

onBeforeUnmount(() => {
  window.removeEventListener('blur', onWindowBlur)
  if (props.open) {
    leaveDialog()
    return
  }
  runSequence += 1
  stopStream()
})
</script>

<template>
  <Teleport to="body">
    <AnimatePresence :initial="false">
      <motion.div
        v-if="open"
        key="np-login-layer"
        class="np-login-layer"
        :initial="{ opacity: 0 }"
        :animate="{ opacity: 1 }"
        :exit="{ opacity: 0 }"
        :transition="fadeFast"
      >
        <div class="np-login-scrim" aria-hidden="true"></div>
        <motion.div
          :ref="setDialogRef"
          class="np-login-dialog"
          role="dialog"
          aria-modal="true"
          :aria-labelledby="titleId"
          :aria-describedby="descId"
          :aria-busy="overlayBusy ? 'true' : undefined"
          tabindex="-1"
          :initial="{ opacity: 0, y: 18, scale: 0.98 }"
          :animate="{ opacity: 1, y: 0, scale: 1 }"
          :exit="{ opacity: 0, y: 12, scale: 0.985 }"
          :transition="springSoft"
          @keydown="onDialogKeydown"
        >
        <header class="np-login-head">
          <div class="np-login-heading">
            <p class="np-login-kicker">网页内登录 · {{ platformLabel }}</p>
            <h2 :id="titleId" class="np-login-title" :title="title || '网页内登录窗口'">
              {{ title || '网页内登录窗口' }}
            </h2>
            <p :id="descId" class="np-login-sub">
              <span>在窗口内完成登录后，由你确认是否保存。</span>
              <span v-if="expiryLabel">{{ expiryLabel }}</span>
            </p>
          </div>
          <div class="np-login-head-meta">
            <span class="np-login-status" :class="`is-${statusTone}`" role="status" aria-live="polite">
              <span class="np-login-dot" aria-hidden="true"></span>{{ statusLabel }}
            </span>
            <button
              ref="closeButtonRef"
              class="icon-btn np-login-close"
              type="button"
              aria-label="关闭登录窗口"
              title="关闭登录窗口（Ctrl+.）"
              :disabled="busyClosing"
              @click="requestClose('dismiss')"
            >
              <svg viewBox="0 0 20 20" aria-hidden="true">
                <path d="M5 5l10 10M15 5 5 15" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" />
              </svg>
            </button>
          </div>
        </header>

        <div class="np-login-toolbar">
          <div class="np-login-nav" role="group" aria-label="网页导航">
            <button
              class="icon-btn np-login-nav-btn"
              type="button"
              aria-label="后退"
              title="后退"
              :disabled="!canSend"
              @click="sendControl('back')"
            >
              <svg viewBox="0 0 20 20" aria-hidden="true">
                <path d="M12.5 4.5L7 10l5.5 5.5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" />
              </svg>
            </button>
            <button
              class="icon-btn np-login-nav-btn"
              type="button"
              aria-label="前进"
              title="前进"
              :disabled="!canSend"
              @click="sendControl('forward')"
            >
              <svg viewBox="0 0 20 20" aria-hidden="true">
                <path d="M7.5 4.5L13 10l-5.5 5.5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" />
              </svg>
            </button>
            <button
              class="icon-btn np-login-nav-btn"
              type="button"
              aria-label="刷新"
              title="刷新"
              :disabled="!canSend"
              @click="sendControl('reload')"
            >
              <svg viewBox="0 0 20 20" aria-hidden="true">
                <path d="M15.5 8.2A5.8 5.8 0 104 13.4" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" />
                <path d="M15.8 4.4v3.9h-3.9" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" />
              </svg>
            </button>
          </div>
          <form class="np-login-address-form" @submit.prevent="onAddressSubmit">
            <label class="np-login-sr" :for="addressId">网页地址</label>
            <input
              :id="addressId"
              ref="addressRef"
              v-model="addressInput"
              class="np-login-address-input"
              type="text"
              inputmode="url"
              autocomplete="off"
              autocapitalize="none"
              spellcheck="false"
              placeholder="输入 http 或 https 地址"
              :aria-invalid="addressError ? 'true' : undefined"
              :aria-describedby="addressError ? addressErrorId : undefined"
              @focus="onAddressFocus"
              @blur="onAddressBlur"
              @keydown.esc.prevent="onAddressCancel"
            />
            <button class="btn btn--secondary btn--sm np-login-go" type="submit" :disabled="!canSend">前往</button>
          </form>
        </div>

        <p v-if="addressError" :id="addressErrorId" class="np-login-notice np-login-notice--error" role="alert">
          {{ addressError }}
        </p>
        <p v-for="(notice, index) in notices" :key="index" class="np-login-notice" role="status">{{ notice }}</p>

        <div class="np-login-stage-wrap">
          <div class="np-login-stage" :class="{ 'is-focused': keyboardFocused }">
            <canvas
              ref="canvasRef"
              v-show="hasFrame"
              class="np-login-canvas"
              role="img"
              :aria-label="canvasLabel"
              :style="canvasStyle"
              @pointerdown="onPointerDown"
              @pointermove="onPointerMove"
              @pointerup="onPointerUp"
              @pointercancel="onPointerCancel"
              @lostpointercapture="onPointerLost"
              @wheel="onWheel"
              @contextmenu.prevent
            />
            <input
              ref="keyboardRef"
              class="np-login-keyboard"
              type="text"
              tabindex="-1"
              autocomplete="off"
              autocapitalize="none"
              autocorrect="off"
              spellcheck="false"
              aria-label="登录网页键盘输入，点击画面后可直接输入"
              @keydown="onRemoteKeydown"
              @input="onKeyboardInput"
              @compositionstart="onCompositionStart"
              @compositionend="onCompositionEnd"
              @focus="onKeyboardFocus"
              @blur="onKeyboardBlur"
            />
            <div v-if="stageBlocked" class="np-login-overlay">
              <span v-if="overlayBusy" class="np-login-spinner" aria-hidden="true"></span>
              <h3 class="np-login-overlay-title">{{ statusLabel }}</h3>
              <p class="np-login-overlay-text">{{ overlayDetail }}</p>
              <p v-if="phase === 'error' && actionDetail" class="np-login-overlay-detail">{{ actionDetail }}</p>
              <div
                v-if="phase === 'error' || phase === 'expired' || phase === 'closed'"
                class="np-login-overlay-actions"
              >
                <button
                  v-if="phase === 'error' && !hasSession"
                  class="btn btn--primary btn--sm"
                  type="button"
                  :disabled="busyClosing"
                  @click="startSession()"
                >
                  重试创建
                </button>
                <button
                  v-else
                  class="btn btn--primary btn--sm"
                  type="button"
                  :disabled="busyClosing"
                  @click="restartSession()"
                >
                  重新建立会话
                </button>
              </div>
              <div
                v-if="(phase === 'error' || phase === 'expired' || phase === 'closed') && !hasSession"
                class="np-login-resume"
              >
                <button
                  class="btn btn--secondary btn--sm"
                  type="button"
                  :disabled="resumableLoading || busyClosing"
                  @click="loadResumable()"
                >
                  {{ resumableLoading ? '正在读取已有会话…' : '查看可恢复的已有会话' }}
                </button>
                <p v-if="resumableError" class="np-login-resume-error" role="alert">{{ resumableError }}</p>
                <p v-else-if="resumableLoaded && resumable.length === 0" class="np-login-resume-empty">
                  当前用户没有可恢复的活动会话。
                </p>
                <ul v-if="resumable.length > 0" class="np-login-resume-list">
                  <li v-for="item in resumable" :key="item.session_id" class="np-login-resume-item">
                    <div class="np-login-resume-meta">
                      <span class="np-login-resume-url">{{ item.current_url || item.session_id }}</span>
                      <span class="np-login-resume-title">{{ item.title || '未命名页面' }}</span>
                    </div>
                    <button
                      class="btn btn--secondary btn--sm"
                      type="button"
                      :disabled="busyClosing"
                      @click="adoptSession(item)"
                    >
                      恢复会话
                    </button>
                  </li>
                </ul>
              </div>
            </div>
            <div
              v-else-if="phase === 'waiting' || phase === 'reconnecting'"
              class="np-login-stage-pill"
              role="status"
            >
              <span class="np-login-pill-dot" aria-hidden="true"></span>{{ statusLabel }}
            </div>
          </div>
        </div>

        <footer class="np-login-foot">
          <div class="np-login-foot-info">
            <p class="np-login-note">
              点击画面后可直接输入；按 Ctrl+. 或点击右上角按钮关闭窗口，Escape 会转发给登录网页。
            </p>
            <p class="np-login-note">
              登录是否完成由你确认；“登录完成并保存”先关闭远端会话，成功后才显示“已由你确认保存”。系统不自动记录或回放登录输入。
            </p>
            <p v-if="savedNotice" class="np-login-saved" role="status">{{ savedNotice }}</p>
            <div v-if="closeError" class="np-login-close-error" role="alert">
              <p>{{ closeError }}</p>
              <p v-if="closeDetail" class="np-login-overlay-detail">{{ closeDetail }}</p>
            </div>
          </div>
          <div class="np-login-actions">
            <button class="btn btn--secondary" type="button" :disabled="busyClosing" @click="requestClose('dismiss')">
              {{ pendingClose === 'dismiss' ? '正在关闭…' : '关闭窗口' }}
            </button>
            <button
              class="btn btn--primary"
              type="button"
              :disabled="!canSave || busyClosing"
              @click="requestClose('save')"
            >
              {{ pendingClose === 'save' ? '正在保存…' : '登录完成并保存' }}
            </button>
          </div>
        </footer>
        </motion.div>
      </motion.div>
    </AnimatePresence>
  </Teleport>
</template>

<style scoped>
.np-login-layer {
  position: fixed;
  inset: 0;
  z-index: 200;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
  font-family: var(--np-font-sans);
}

.np-login-scrim {
  position: absolute;
  inset: 0;
  background: var(--np-scrim, rgba(20, 24, 20, 0.42));
  backdrop-filter: blur(2px);
}

.np-login-dialog {
  position: relative;
  z-index: 1;
  display: flex;
  flex-direction: column;
  width: min(1100px, 100%);
  height: min(90vh, 880px);
  height: min(90dvh, 880px);
  max-height: 100%;
  overflow: hidden;
  border: 1px solid var(--np-line);
  border-radius: var(--np-r-xl, 12px);
  background: var(--np-surface);
  color: var(--np-ink);
  box-shadow: var(--np-shadow-drawer, 0 18px 48px rgba(15, 34, 54, 0.18));
}

.np-login-dialog:focus {
  outline: none;
}

.np-login-dialog :focus-visible {
  outline: 2px solid var(--np-focus, var(--np-accent));
  outline-offset: 2px;
}

@keyframes np-login-in {
  from {
    opacity: 0;
    transform: translateY(10px) scale(0.992);
  }
  to {
    opacity: 1;
    transform: none;
  }
}

.np-login-dialog button {
  font-family: inherit;
}

.np-login-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 16px;
  padding: 20px 22px 15px 26px;
  border-bottom: 1px solid var(--np-line);
  background: var(--np-surface);
}

.np-login-heading {
  min-width: 0;
}

.np-login-kicker {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 0 0 5px;
  font-size: 12px;
  font-weight: 600;
  line-height: 1.4;
  letter-spacing: 0.06em;
  color: var(--np-warm-ink, var(--np-accent));
}

.np-login-kicker::before {
  flex: none;
  width: 18px;
  height: 2px;
  border-radius: 2px;
  background: var(--np-warm, var(--np-accent));
  content: "";
}

.np-login-title {
  margin: 0;
  overflow: hidden;
  font-family: var(--np-font-serif, var(--np-font-sans));
  font-size: clamp(20px, 2.3vw, 27px);
  font-weight: 600;
  line-height: 1.25;
  letter-spacing: 0.005em;
  color: var(--np-ink);
  text-overflow: ellipsis;
  white-space: nowrap;
}

.np-login-sub {
  display: flex;
  flex-wrap: wrap;
  gap: 2px 12px;
  margin: 5px 0 0;
  font-size: 12.5px;
  line-height: 1.5;
  color: var(--np-ink-3);
}

.np-login-head-meta {
  display: flex;
  flex: none;
  align-items: center;
  gap: 10px;
}

.np-login-status {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 5px 11px;
  border: 1px solid transparent;
  border-radius: var(--np-r-btn, 999px);
  background: var(--np-surface-2);
  color: var(--np-ink-2);
  font-size: 12.5px;
  font-weight: 600;
  line-height: 1.3;
  white-space: nowrap;
}

.np-login-status.is-busy {
  background: var(--np-accent-tint);
  color: var(--np-accent);
}

.np-login-status.is-ok {
  background: var(--np-ok-tint);
  color: var(--np-ok);
}

.np-login-status.is-warn {
  background: var(--np-warn-tint);
  color: var(--np-warn);
}

.np-login-status.is-fail {
  background: var(--np-fail-tint);
  color: var(--np-fail);
}

.np-login-dot {
  flex: none;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: currentColor;
}

.np-login-status.is-busy .np-login-dot {
  animation: np-login-pulse 1.4s ease-in-out infinite;
}

@keyframes np-login-pulse {
  50% {
    opacity: 0.35;
  }
}

.np-login-close {
  width: 36px;
  height: 36px;
  flex: none;
}

.np-login-toolbar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 10px;
  padding: 10px 22px;
  border-bottom: 1px solid var(--np-line);
  background: var(--np-surface);
}

.np-login-nav {
  display: flex;
  flex: none;
  gap: 4px;
}

.np-login-nav-btn {
  width: 34px;
  height: 34px;
  border: 1px solid var(--np-line);
  background: var(--np-surface);
  color: var(--np-ink-2);
}

.np-login-nav-btn:hover:not(:disabled) {
  border-color: var(--np-accent);
  color: var(--np-accent);
}

.np-login-nav-btn svg {
  width: 17px;
  height: 17px;
}

.np-login-address-form {
  display: flex;
  flex: 1 1 320px;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.np-login-address-input {
  flex: 1;
  min-width: 0;
  font-family: var(--np-font-mono, monospace);
  font-size: 12.5px;
}

.np-login-go {
  flex: none;
}

.np-login-sr {
  position: absolute;
  width: 1px;
  height: 1px;
  padding: 0;
  overflow: hidden;
  clip: rect(0, 0, 0, 0);
  white-space: nowrap;
  border: 0;
}

.np-login-notice {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  margin: 0;
  padding: 8px 22px;
  border-bottom: 1px solid var(--np-line);
  background: var(--np-warn-tint);
  color: var(--np-warn);
  font-size: 13px;
  line-height: 1.5;
}

.np-login-notice--error {
  background: var(--np-fail-tint);
  color: var(--np-fail);
}

.np-login-stage-wrap {
  display: flex;
  flex: 1;
  min-height: 0;
  background: var(--np-surface-2);
  border-bottom: 1px solid var(--np-line);
}

.np-login-stage {
  position: relative;
  display: flex;
  flex: 1;
  align-items: center;
  justify-content: center;
  min-width: 0;
  min-height: 0;
  padding: 16px;
  overflow: hidden;
}

.np-login-canvas {
  display: block;
  width: auto;
  height: auto;
  max-width: 100%;
  max-height: 100%;
  border: 1px solid var(--np-line);
  border-radius: var(--np-r-sm, 3px);
  background: var(--np-surface);
  box-shadow: var(--np-shadow-slide, 0 8px 22px rgba(15, 34, 54, 0.07));
  cursor: default;
  touch-action: none;
  user-select: none;
  -webkit-user-select: none;
}

.np-login-stage.is-focused .np-login-canvas {
  border-color: var(--np-focus, var(--np-accent));
  box-shadow: var(--np-focus-ring, 0 0 0 3px rgba(47, 102, 84, 0.22));
}

.np-login-keyboard {
  position: absolute;
  top: 50%;
  left: 50%;
  width: 1px;
  height: 1px;
  min-height: 0;
  padding: 0;
  border: 0;
  border-radius: 0;
  background: transparent;
  opacity: 0;
  pointer-events: none;
}

.np-login-keyboard:focus-visible {
  outline: none;
}

.np-login-stage-pill {
  position: absolute;
  top: 12px;
  left: 50%;
  display: inline-flex;
  align-items: center;
  gap: 7px;
  max-width: calc(100% - 24px);
  padding: 6px 14px;
  border: 1px solid var(--np-glass-edge, var(--np-line));
  border-radius: var(--np-r-btn, 999px);
  background: var(--np-glass-strong, var(--np-surface));
  color: var(--np-ink-2);
  font-size: 12.5px;
  line-height: 1.4;
  box-shadow: var(--np-shadow-slide, 0 8px 22px rgba(15, 34, 54, 0.07));
  transform: translateX(-50%);
  pointer-events: none;
}

.np-login-pill-dot {
  flex: none;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--np-warm, var(--np-accent));
}

.np-login-overlay {
  position: absolute;
  inset: 0;
  z-index: 3;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 12px;
  padding: 24px;
  overflow-y: auto;
  background: var(--np-glass-strong, var(--np-surface));
  text-align: center;
  backdrop-filter: blur(2px);
}

.np-login-spinner {
  flex: none;
  width: 28px;
  height: 28px;
  border: 2px solid var(--np-line);
  border-top-color: var(--np-warm, var(--np-accent));
  border-radius: 50%;
  animation: np-login-spin 0.9s linear infinite;
}

@keyframes np-login-spin {
  to {
    transform: rotate(360deg);
  }
}

.np-login-overlay-title {
  margin: 0;
  font-family: var(--np-font-serif, var(--np-font-sans));
  font-size: clamp(18px, 2.2vw, 22px);
  font-weight: 600;
  line-height: 1.3;
  color: var(--np-ink);
}

.np-login-overlay-text {
  max-width: 48ch;
  margin: 0;
  font-size: 14px;
  line-height: 1.6;
  color: var(--np-ink-2);
}

.np-login-overlay-detail {
  max-width: 62ch;
  margin: 0;
  font-family: var(--np-font-mono, monospace);
  font-size: 12px;
  line-height: 1.5;
  color: var(--np-ink-3);
  overflow-wrap: anywhere;
}

.np-login-overlay-actions {
  display: flex;
  flex-wrap: wrap;
  justify-content: center;
  gap: 10px;
}

.np-login-resume {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
  width: min(520px, 100%);
  margin-top: 6px;
  text-align: left;
}

.np-login-resume > .btn {
  align-self: center;
}

.np-login-resume-error {
  margin: 0;
  font-size: 13px;
  line-height: 1.5;
  color: var(--np-fail);
}

.np-login-resume-empty {
  margin: 0;
  font-size: 13px;
  line-height: 1.5;
  color: var(--np-ink-3);
}

.np-login-resume-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  width: 100%;
  max-height: 180px;
  margin: 0;
  padding: 0;
  overflow-y: auto;
  list-style: none;
}

.np-login-resume-item {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 8px 10px;
  border: 1px solid var(--np-line);
  border-radius: var(--np-r-sm, 3px);
  background: var(--np-surface);
}

.np-login-resume-meta {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
}

.np-login-resume-url {
  overflow: hidden;
  font-family: var(--np-font-mono, monospace);
  font-size: 12px;
  line-height: 1.4;
  color: var(--np-ink);
  text-overflow: ellipsis;
  white-space: nowrap;
}

.np-login-resume-title {
  overflow: hidden;
  font-size: 12px;
  line-height: 1.4;
  color: var(--np-ink-3);
  text-overflow: ellipsis;
  white-space: nowrap;
}

.np-login-resume-item .btn {
  flex: none;
}

.np-login-foot {
  display: flex;
  flex-wrap: wrap;
  align-items: flex-start;
  justify-content: space-between;
  gap: 14px 20px;
  padding: 13px 22px 15px;
  background: var(--np-surface);
}

.np-login-foot-info {
  display: flex;
  flex: 1 1 380px;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}

.np-login-note {
  margin: 0;
  font-size: 12.5px;
  line-height: 1.55;
  color: var(--np-ink-3);
}

.np-login-saved {
  margin: 2px 0 0;
  font-size: 13px;
  font-weight: 600;
  line-height: 1.5;
  color: var(--np-ok);
}

.np-login-close-error {
  display: flex;
  flex-direction: column;
  gap: 2px;
  margin-top: 2px;
  color: var(--np-fail);
  font-size: 13px;
  line-height: 1.5;
}

.np-login-close-error p {
  margin: 0;
}

.np-login-actions {
  display: flex;
  flex: none;
  flex-wrap: wrap;
  align-items: center;
  justify-content: flex-end;
  gap: 10px;
}

.np-login-actions .btn {
  min-height: 42px;
}

@media (max-width: 760px), (max-height: 560px) {
  .np-login-layer {
    padding: 0;
  }

  .np-login-dialog {
    width: 100vw;
    height: 100vh;
    height: 100dvh;
    max-height: none;
    border: 0;
    border-radius: 0;
  }

  .np-login-head {
    padding: 13px 14px 10px 16px;
    gap: 10px;
  }

  .np-login-title {
    font-size: 19px;
  }

  .np-login-status {
    padding: 4px 9px;
    font-size: 12px;
  }

  .np-login-toolbar {
    padding: 8px 12px;
    gap: 8px;
  }

  .np-login-address-form {
    flex-basis: 200px;
  }

  .np-login-notice {
    padding: 7px 14px;
  }

  .np-login-stage {
    padding: 8px;
  }

  .np-login-overlay {
    padding: 16px;
  }

  .np-login-foot {
    flex-direction: column;
    align-items: stretch;
    gap: 10px;
    padding: 10px 14px 12px;
  }

  .np-login-foot-info {
    flex: none;
  }

  .np-login-actions {
    width: 100%;
  }

  .np-login-actions .btn {
    flex: 1 1 0;
    min-height: 44px;
  }
}

@media (max-width: 460px) {
  .np-login-head {
    flex-wrap: wrap;
  }

  .np-login-head-meta {
    width: 100%;
    justify-content: space-between;
  }

  .np-login-nav-btn {
    width: 38px;
    height: 38px;
  }
}

@media (prefers-reduced-motion: reduce) {
  .np-login-dialog {
    animation: none;
  }

  .np-login-spinner {
    animation: none;
  }

  .np-login-status.is-busy .np-login-dot {
    animation: none;
  }
}
</style>
