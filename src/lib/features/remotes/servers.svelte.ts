// Paired server inventory; connection states are owned by the status store.

import { backend } from '$lib/api/backend'
import { platform } from '$lib/platform'
import { getRemoteStatus, refreshRemoteStatus, watchRemoteStatuses } from './status.svelte'
import type { RemoteStatus } from '$lib/types/backend'
import { logClientError } from '$lib/utils/client-error'

export type ServerState = RemoteStatus['state'] | 'checking'

interface PairedServer {
  name: string
  state: ServerState
  lastError: string | null
}

let serverNames = $state<string[]>([])
let watchers = 0
let teardown: (() => void) | null = null
let refreshing: Promise<void> | null = null
let queued = false
let generation = 0

/** Paired servers in settings order; empty where this client has no remote hosts. */
export function getServers(): PairedServer[] {
  return serverNames.map((name) => ({
    name,
    state: getRemoteStatus(name)?.state ?? 'checking',
    lastError: getRemoteStatus(name)?.last_error ?? null
  }))
}

/** What the local host is called next to paired servers; read after the platform installs. */
export function localHostLabel(): string {
  return platform.native ? 'This Machine' : 'This Server'
}

async function load(current: number): Promise<void> {
  const native = platform.native
  if (!native) return
  const names = Object.keys((await backend.settings.getEffective()).settings.remotes)
  if (current !== generation) return
  serverNames = names
  await Promise.all(names.map(refreshRemoteStatus))
}

/** Re-read paired servers and their statuses; overlapping calls coalesce into one trailing pass. */
export function refreshServers(): Promise<void> {
  if (refreshing) {
    queued = true
    return refreshing
  }
  refreshing = (async () => {
    do {
      queued = false
      try {
        await load(++generation)
      } catch (error) {
        logClientError('Failed to list paired servers', { error })
      }
    } while (queued && watchers > 0)
    refreshing = null
  })()
  return refreshing
}

/** Keep paired server names and their states live. */
export function watchServers(): () => void {
  watchers++
  if (watchers === 1) teardown = subscribe()
  return () => {
    watchers--
    if (watchers > 0) return
    teardown?.()
    teardown = null
    generation++
  }
}

function subscribe(): () => void {
  let disposed = false
  const stopStatuses = watchRemoteStatuses()
  const refresh = () => {
    if (!disposed) void refreshServers()
  }
  const native = platform.native
  const listeners = native
    ? [
        backend.settings.onChanged(({ layer }) => {
          if (layer === 'global') refresh()
        })
      ]
    : []
  void Promise.allSettled(listeners).then(refresh)
  return () => {
    disposed = true
    stopStatuses()
    for (const listener of listeners) void listener.then((stop) => stop()).catch(() => {})
  }
}
