import { computed, ref, watch } from 'vue'
import { defineStore } from 'pinia'
import type { UserInfo } from '@/api/auth'

const STORAGE_KEY = 'netpulse-auth'

interface StoredAuth {
  token?: string
  user?: UserInfo | null
}

function loadStored(): StoredAuth {
  try {
    const raw = localStorage.getItem(STORAGE_KEY)
    if (!raw) return {}
    const parsed = JSON.parse(raw) as StoredAuth
    return parsed && typeof parsed === 'object' ? parsed : {}
  } catch {
    localStorage.removeItem(STORAGE_KEY)
    return {}
  }
}

export const useAuthStore = defineStore('auth', () => {
  const stored = loadStored()
  const token = ref(stored.token ?? '')
  const user = ref<UserInfo | null>(stored.user ?? null)

  const isLoggedIn = computed(() => token.value.length > 0)
  const isAdmin = computed(() => user.value?.role === 'admin')

  watch([token, user], () => {
    localStorage.setItem(STORAGE_KEY, JSON.stringify({ token: token.value, user: user.value }))
  })

  function setAuth(nextToken: string, nextUser: UserInfo): void {
    token.value = nextToken
    user.value = nextUser
  }

  function logout(): void {
    token.value = ''
    user.value = null
  }

  function tokenSnapshot(): string {
    return token.value
  }

  return { token, user, isLoggedIn, isAdmin, setAuth, logout, tokenSnapshot }
})
