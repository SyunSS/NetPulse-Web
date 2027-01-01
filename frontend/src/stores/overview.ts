import { ref } from 'vue'
import { defineStore } from 'pinia'
import type { Overview } from '@/types/contracts'
import type { OverviewOptions } from '@/utils/overview'
import { buildOverviewQuery } from '@/utils/overview'

const STORAGE_KEY = 'netpulse-overview-snapshot'

interface StoredSnapshot {
  options: OverviewOptions
  overview: Overview
  savedAt: string
}

function queryKey(options: OverviewOptions): string {
  return JSON.stringify(buildOverviewQuery(options))
}

function readSnapshot(): StoredSnapshot | null {
  try {
    const raw = sessionStorage.getItem(STORAGE_KEY)
    if (!raw) return null
    const parsed = JSON.parse(raw) as StoredSnapshot
    if (!parsed || typeof parsed !== 'object' || !parsed.overview || !parsed.options) return null
    return parsed
  } catch {
    sessionStorage.removeItem(STORAGE_KEY)
    return null
  }
}

export const useOverviewStore = defineStore('overview', () => {
  const stored = readSnapshot()
  const options = ref<OverviewOptions | null>(stored?.options ?? null)
  const overview = ref<Overview | null>(stored?.overview ?? null)
  const savedAt = ref<string | null>(stored?.savedAt ?? null)

  function save(nextOptions: OverviewOptions, nextOverview: Overview): void {
    options.value = nextOptions
    overview.value = nextOverview
    savedAt.value = new Date().toISOString()
    try {
      sessionStorage.setItem(
        STORAGE_KEY,
        JSON.stringify({ options: nextOptions, overview: nextOverview, savedAt: savedAt.value }),
      )
    } catch {
      sessionStorage.removeItem(STORAGE_KEY)
    }
  }

  function matches(candidate: OverviewOptions): boolean {
    if (!options.value || !overview.value) return false
    return queryKey(options.value) === queryKey(candidate)
  }

  function getSnapshot(candidate: OverviewOptions): { options: OverviewOptions; overview: Overview; savedAt: string | null } | null {
    if (!matches(candidate) || !overview.value || !options.value) return null
    return { options: options.value, overview: overview.value, savedAt: savedAt.value }
  }

  function clear(): void {
    options.value = null
    overview.value = null
    savedAt.value = null
    sessionStorage.removeItem(STORAGE_KEY)
  }

  return { options, overview, savedAt, save, matches, getSnapshot, clear }
})
