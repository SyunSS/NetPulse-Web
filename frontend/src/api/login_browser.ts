import { ApiError, readStoredToken, v2Request } from './http'

export type BrowserSessionState = 'active' | 'closed' | 'expired' | (string & {})

export interface BrowserSession {
  session_id: string
  state: BrowserSessionState
  profile_platform: string
  current_url: string
  title: string
  expires_at: string
  websocket_path: string
}

export interface CreateBrowserSessionInput {
  target_url: string
  platform?: string
}

export interface CloseBrowserSessionResult {
  closed: boolean
}

export type BrowserPointerButton = 'left' | 'right' | 'middle'

export type BrowserSessionCommand =
  | { type: 'pointer'; action: 'move' | 'down' | 'up' | 'click'; x: number; y: number; button?: BrowserPointerButton }
  | { type: 'pointer'; action: 'wheel'; x: number; y: number; delta_x: number; delta_y: number }
  | { type: 'key'; action: 'text'; text: string }
  | { type: 'key'; action: 'press'; key: string; code?: string }
  | { type: 'navigate'; url: string }
  | { type: 'reload' }
  | { type: 'back' }
  | { type: 'forward' }
  | { type: 'close' }

export type BrowserSessionServerMessage =
  | { type: 'frame'; image: string; width: number; height: number; sequence: number }
  | { type: 'state'; url: string; title: string }
  | { type: 'error'; message: string }

function isRecord(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value)
}

function isPositiveNumber(value: unknown): value is number {
  return typeof value === 'number' && Number.isFinite(value) && value > 0
}

function stringField(record: Record<string, unknown>, key: string): string {
  const value = record[key]
  return typeof value === 'string' ? value : ''
}

function parseBrowserSession(value: unknown): BrowserSession {
  if (!isRecord(value) || typeof value.session_id !== 'string' || value.session_id.length === 0) {
    throw new ApiError({
      kind: 'unexpected',
      code: 'invalid_payload',
      message: '浏览器会话响应缺少 session_id。',
      retryable: false,
    })
  }
  return {
    session_id: value.session_id,
    state: stringField(value, 'state') || 'active',
    profile_platform: stringField(value, 'profile_platform'),
    current_url: stringField(value, 'current_url'),
    title: stringField(value, 'title'),
    expires_at: stringField(value, 'expires_at'),
    websocket_path: stringField(value, 'websocket_path'),
  }
}

function parseCloseResult(value: unknown): CloseBrowserSessionResult {
  return { closed: isRecord(value) && value.closed === true }
}

export function parseBrowserSessionMessage(raw: unknown): BrowserSessionServerMessage | null {
  if (typeof raw !== 'string') return null
  let parsed: unknown
  try {
    parsed = JSON.parse(raw)
  } catch {
    return null
  }
  if (!isRecord(parsed)) return null
  if (parsed.type === 'frame') {
    if (typeof parsed.image !== 'string' || parsed.image.length === 0) return null
    if (!isPositiveNumber(parsed.width) || !isPositiveNumber(parsed.height)) return null
    return {
      type: 'frame',
      image: parsed.image,
      width: parsed.width,
      height: parsed.height,
      sequence: typeof parsed.sequence === 'number' && Number.isFinite(parsed.sequence) ? parsed.sequence : Number.NaN,
    }
  }
  if (parsed.type === 'state') {
    return { type: 'state', url: stringField(parsed, 'url'), title: stringField(parsed, 'title') }
  }
  if (parsed.type === 'error') {
    const message = stringField(parsed, 'message')
    return { type: 'error', message: message || '浏览器会话返回错误。' }
  }
  return null
}

export function browserSessionStreamUrl(session: Pick<BrowserSession, 'session_id' | 'websocket_path'>, token = readStoredToken()): string {
  const fallbackPath = `/api/v2/browser-sessions/${encodeURIComponent(session.session_id)}/stream`
  const rawPath = session.websocket_path || fallbackPath
  const url = new URL(rawPath, window.location.href)
  if (url.protocol === 'http:') url.protocol = 'ws:'
  if (url.protocol === 'https:') url.protocol = 'wss:'
  url.searchParams.set('token', token)
  return url.toString()
}

export function isBrowserSessionGone(error: unknown): boolean {
  return error instanceof ApiError && error.status === 404
}

export async function createBrowserSession(input: CreateBrowserSessionInput): Promise<BrowserSession> {
  const payload: CreateBrowserSessionInput = { target_url: input.target_url }
  if (input.platform) payload.platform = input.platform
  const data = await v2Request<unknown>({ method: 'POST', url: '/browser-sessions', data: payload })
  return parseBrowserSession(data)
}

export async function getBrowserSession(sessionId: string): Promise<BrowserSession> {
  const data = await v2Request<unknown>({ method: 'GET', url: `/browser-sessions/${encodeURIComponent(sessionId)}` })
  return parseBrowserSession(data)
}

export async function listBrowserSessions(): Promise<BrowserSession[]> {
  const data = await v2Request<unknown>({ method: 'GET', url: '/browser-sessions' })
  if (Array.isArray(data)) return data.map(parseBrowserSession)
  if (!isRecord(data) || !Array.isArray(data.items)) return []
  return data.items.map(parseBrowserSession)
}

export async function closeBrowserSession(sessionId: string): Promise<CloseBrowserSessionResult> {
  const data = await v2Request<unknown>({ method: 'DELETE', url: `/browser-sessions/${encodeURIComponent(sessionId)}` })
  return parseCloseResult(data)
}

export const browserSessionApi = {
  createSession: createBrowserSession,
  getSession: getBrowserSession,
  listSessions: listBrowserSessions,
  closeSession: closeBrowserSession,
  streamUrl: browserSessionStreamUrl,
}
