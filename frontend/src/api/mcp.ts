import { v2Request } from './http'

export type McpScope = 'read' | 'execute' | 'plans'

export interface McpKey {
  id: string
  name: string
  scope: McpScope
  created_at: string
  prefix: string
}

export const mcpApi = {
  list() {
    return v2Request<McpKey[]>({ method: 'GET', url: '/mcp-keys' })
  },
  create(name: string, scope: McpScope) {
    return v2Request<{ key: McpKey; token: string }>({ method: 'POST', url: '/mcp-keys', data: { name, scope } })
  },
  revoke(id: string) {
    return v2Request<null>({ method: 'DELETE', url: `/mcp-keys/${encodeURIComponent(id)}` })
  },
}
