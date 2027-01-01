import axios, { type AxiosRequestConfig } from 'axios'
import type { ApiError as ApiErrorBody, ApiResponse } from '@/types/contracts'

export type ApiErrorKind = 'api' | 'network' | 'unexpected' | 'missing_endpoint'

export class ApiError extends Error {
  kind: ApiErrorKind
  code: string
  retryable: boolean
  status: number | null
  requestId: string | null

  constructor(init: {
    kind: ApiErrorKind
    code: string
    message: string
    retryable: boolean
    status?: number | null
    requestId?: string | null
  }) {
    super(init.message)
    this.name = 'ApiError'
    this.kind = init.kind
    this.code = init.code
    this.retryable = init.retryable
    this.status = init.status ?? null
    this.requestId = init.requestId ?? null
  }
}

const AUTH_STORAGE_KEY = 'netpulse-auth'

export function readStoredToken(): string {
  try {
    const raw = localStorage.getItem(AUTH_STORAGE_KEY)
    if (!raw) return ''
    const parsed = JSON.parse(raw) as { token?: unknown }
    return typeof parsed.token === 'string' ? parsed.token : ''
  } catch {
    localStorage.removeItem(AUTH_STORAGE_KEY)
    return ''
  }
}

function notifyUnauthorized(): void {
  window.dispatchEvent(new Event('netpulse:unauthorized'))
}

const v2 = axios.create({ baseURL: '/api/v2', timeout: 30000 })
v2.interceptors.request.use((config) => {
  const token = readStoredToken()
  if (token) config.headers.Authorization = `Bearer ${token}`
  return config
})

const legacy = axios.create({ baseURL: '/api', timeout: 30000 })
legacy.interceptors.request.use((config) => {
  const token = readStoredToken()
  if (token) config.headers.Authorization = `Bearer ${token}`
  return config
})

const auth = axios.create({ baseURL: '/api/auth', timeout: 30000 })

interface LegacyEnvelope<T> {
  code: number
  msg: string
  data: T | null
}

function isApiErrorBody(value: unknown): value is ApiErrorBody {
  if (!value || typeof value !== 'object') return false
  const error = (value as { error?: unknown }).error
  return !!error && typeof error === 'object' && typeof (error as { code?: unknown }).code === 'string'
}

function normalizeFailure(error: unknown, notify: boolean): never {
  if (axios.isAxiosError(error)) {
    const status = error.response?.status ?? null
    const data = error.response?.data
    if (status === 401 && notify) notifyUnauthorized()
    if (isApiErrorBody(data)) {
      throw new ApiError({
        kind: 'api',
        code: data.error.code,
        message: data.error.message,
        retryable: data.error.retryable,
        status,
        requestId: data.request_id,
      })
    }
    if (!error.response) {
      throw new ApiError({
        kind: 'network',
        code: 'network_unreachable',
        message: '无法连接服务器，请检查网络或后端服务后重试。',
        retryable: true,
      })
    }
    if (status === 404) {
      throw new ApiError({
        kind: 'missing_endpoint',
        code: 'endpoint_missing',
        message: '后端未提供该接口或记录不存在。',
        retryable: false,
        status,
      })
    }
    throw new ApiError({
      kind: 'unexpected',
      code: `http_${status ?? 'unknown'}`,
      message: `服务器返回异常状态（${status ?? '未知'}）。`,
      retryable: status !== null && status >= 500,
      status,
    })
  }
  throw error
}

export async function v2Request<T>(config: AxiosRequestConfig): Promise<T> {
  try {
    const response = await v2.request<ApiResponse<T>>(config)
    const body = response.data
    if (!body || typeof body !== 'object' || !('data' in body)) {
      throw new ApiError({
        kind: 'unexpected',
        code: 'invalid_envelope',
        message: '接口响应缺少 data 字段。',
        retryable: false,
        status: response.status,
      })
    }
    return body.data
  } catch (error) {
    if (error instanceof ApiError) throw error
    return normalizeFailure(error, true)
  }
}

export async function legacyRequest<T>(config: AxiosRequestConfig): Promise<T> {
  try {
    const response = await legacy.request<LegacyEnvelope<T>>(config)
    const body = response.data
    if (!body || typeof body !== 'object' || typeof body.code !== 'number') {
      throw new ApiError({
        kind: 'unexpected',
        code: 'invalid_envelope',
        message: '旧接口响应格式无法识别。',
        retryable: false,
        status: response.status,
      })
    }
    if (body.code !== 0) {
      throw new ApiError({
        kind: 'api',
        code: `legacy_${body.code}`,
        message: body.msg || '请求失败',
        retryable: false,
        status: response.status,
      })
    }
    return body.data as T
  } catch (error) {
    if (error instanceof ApiError) throw error
    return normalizeFailure(error, true)
  }
}

export async function v2Text(config: AxiosRequestConfig): Promise<string> {
  try {
    const response = await v2.request<string>({ ...config, responseType: 'text' })
    return typeof response.data === 'string' ? response.data : String(response.data)
  } catch (error) {
    if (error instanceof ApiError) throw error
    return normalizeFailure(error, true)
  }
}

export async function v2Blob(config: AxiosRequestConfig): Promise<Blob> {
  try {
    const response = await v2.request<Blob>({ ...config, responseType: 'blob' })
    return response.data
  } catch (error) {
    if (error instanceof ApiError) throw error
    if (axios.isAxiosError(error)) {
      const status = error.response?.status ?? null
      const data = error.response?.data
      if (data instanceof Blob) {
        const text = await data.text()
        let parsed: unknown = null
        try {
          parsed = JSON.parse(text)
        } catch {
          parsed = null
        }
        if (isApiErrorBody(parsed)) {
          if (status === 401) notifyUnauthorized()
          throw new ApiError({
            kind: 'api',
            code: parsed.error.code,
            message: parsed.error.message,
            retryable: parsed.error.retryable,
            status,
            requestId: parsed.request_id,
          })
        }
        if (status === 404) {
          throw new ApiError({
            kind: 'missing_endpoint',
            code: 'endpoint_missing',
            message: '后端未提供该接口或记录不存在。',
            retryable: false,
            status,
          })
        }
      }
    }
    return normalizeFailure(error, true)
  }
}

export async function authRequest<T>(path: string, payload: unknown): Promise<T> {
  try {
    const response = await auth.post<LegacyEnvelope<T>>(path, payload)
    const body = response.data
    if (!body || typeof body.code !== 'number' || body.code !== 0) {
      throw new ApiError({
        kind: 'api',
        code: 'auth_failed',
        message: body?.msg || '认证失败',
        retryable: false,
        status: response.status,
      })
    }
    return body.data as T
  } catch (error) {
    if (error instanceof ApiError) throw error
    return normalizeFailure(error, false)
  }
}

export function apiErrorMessage(error: unknown, fallback = '请求失败'): string {
  if (error instanceof ApiError) {
    if (error.kind === 'missing_endpoint' && error.status !== 404) return fallback
    return error.message || fallback
  }
  if (error instanceof Error && error.message) return error.message
  return fallback
}

export function apiErrorDetail(error: unknown): string {
  if (error instanceof ApiError) {
    const parts = [`错误类型：${error.kind}`, `错误码：${error.code}`]
    if (error.status !== null) parts.push(`HTTP ${error.status}`)
    if (error.requestId) parts.push(`request_id：${error.requestId}`)
    parts.push(error.retryable ? '可重试' : '不可重试')
    return parts.join(' · ')
  }
  return ''
}

export function isMissingEndpoint(error: unknown): boolean {
  return error instanceof ApiError && error.kind === 'missing_endpoint'
}
