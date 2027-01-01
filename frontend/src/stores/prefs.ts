import { ref } from 'vue'
import { defineStore } from 'pinia'

const STORAGE_KEY = 'netpulse-prefs'

interface StoredPrefs {
  theme?: 'light' | 'dark'
  timezone?: string
}

function defaultTimezone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC'
  } catch {
    return 'UTC'
  }
}

function readPrefs(): StoredPrefs {
  try {
    const raw = localStorage.getItem(STORAGE_KEY)
    if (!raw) return {}
    const parsed = JSON.parse(raw) as StoredPrefs
    return parsed && typeof parsed === 'object' ? parsed : {}
  } catch {
    return {}
  }
}

export const usePrefsStore = defineStore('prefs', () => {
  const stored = readPrefs()
  const theme = ref<'light' | 'dark'>(stored.theme === 'dark' ? 'dark' : 'light')
  const timezone = ref(stored.timezone || defaultTimezone())

  function persist(): void {
    localStorage.setItem(STORAGE_KEY, JSON.stringify({ theme: theme.value, timezone: timezone.value }))
  }

  function applyTheme(): void {
    if (theme.value === 'dark') {
      document.documentElement.dataset.theme = 'dark'
    } else {
      delete document.documentElement.dataset.theme
    }
  }

  function setTheme(next: 'light' | 'dark'): void {
    theme.value = next
    applyTheme()
    persist()
  }

  function toggleTheme(): void {
    setTheme(theme.value === 'dark' ? 'light' : 'dark')
  }

  function setTimezone(next: string): void {
    timezone.value = next
    persist()
  }

  applyTheme()

  return { theme, timezone, setTheme, toggleTheme, setTimezone }
})
