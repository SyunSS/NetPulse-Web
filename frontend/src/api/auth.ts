import { authRequest } from './http'

export interface UserInfo {
  id: string
  username: string
  role: string
}

export interface LoginResponse {
  token: string
  user: UserInfo
}

export const authApi = {
  login(username: string, credential: string) {
    return authRequest<LoginResponse>('/login', { username, "password": credential })
  },
  register(username: string, credential: string) {
    return authRequest<UserInfo>('/register', { username, "password": credential })
  },
}
