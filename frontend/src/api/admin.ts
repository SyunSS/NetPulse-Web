import { legacyRequest } from './http'

export type AdminRole = 'admin' | 'user'

export interface AdminUser {
  id: string
  username: string
  role: AdminRole
  created_at: string
  updated_at: string
}

export const adminApi = {
  listUsers() {
    return legacyRequest<AdminUser[]>({ method: 'GET', url: '/admin/users' })
  },
  updateUserRole(userId: string, role: AdminRole) {
    return legacyRequest<null>({ method: 'POST', url: '/admin/users/role', data: { user_id: userId, role } })
  },
  deleteUser(userId: string) {
    return legacyRequest<null>({ method: 'DELETE', url: `/admin/users/${encodeURIComponent(userId)}` })
  },
}
