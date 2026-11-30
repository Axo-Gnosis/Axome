// Project activity from the local host's axo session cache, not external agent history.

import { backend } from '$lib/api/backend'
import type { ActivityMapSnapshot } from '$lib/types/backend'

let projects = $state<ActivityMapSnapshot>([])
let loading = $state(false)
let loaded = false

export function getProjectActivity() {
  return projects
}

export function isActivityMapLoading() {
  return loading
}

export async function loadActivityMap() {
  if (loaded) return
  try {
    await refreshActivityMap()
  } catch (error) {
    console.error('Failed to load activity map:', error)
  }
}

/** Re-read cached activity; the journal index refreshes separately. */
export async function refreshActivityMap() {
  if (loading) return
  loading = true
  try {
    projects = await backend.activityMap.get()
    loaded = true
  } finally {
    loading = false
  }
}
