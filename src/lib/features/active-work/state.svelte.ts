import { SvelteMap, SvelteSet } from 'svelte/reactivity'
import { backend } from '$lib/api/backend'
import { getHostConnection } from '$lib/api/hostConnection.svelte'
import type { Unsubscribe } from '$lib/api/transport'
import { chatHostKey } from '$lib/features/chat/identity'
import { machineInventory } from '$lib/features/machines/state.svelte'
import type { ActiveTerminalItem, ActiveWorkSnapshot } from '$lib/types/backend'
import { logClientError } from '$lib/utils/client-error'
import { hostOf } from '$lib/utils/location'
import { projectActiveChats, type ActiveChat } from './projection'

type Host = string | null
type HostRead = { revision: number; queued: boolean; pending?: Promise<void> }

const snapshots = new SvelteMap<Host, ActiveWorkSnapshot>()
const available = new SvelteSet<Host>()
const activeWork = $derived.by(() => {
  const work = [...snapshots.values()]
  const chatsByHostKey = projectActiveChats(work.flatMap(({ chats }) => chats))
  return { chats: [...chatsByHostKey.values()], chatsByHostKey, terminals: work.flatMap(({ terminals }) => terminals) }
})

let feed: { refresh(server: Host): Promise<void>; invalidate(server: Host): void; dispose(): void } | null = null

export function canObserveActiveWork(folderPath: string): boolean {
  const connection = getHostConnection()
  return (connection === null || connection === 'connected') && available.has(hostOf(folderPath))
}

export function getActiveChat(folderPath: string, sessionId: string): ActiveChat | undefined {
  return activeWork.chatsByHostKey.get(chatHostKey(folderPath, sessionId))
}

export function getActiveChats(): ActiveChat[] {
  return activeWork.chats
}

export function getLocalWorkingChatCount(): number | null {
  if (!available.has(null)) return null
  return activeWork.chats.filter(({ folderPath, summary }) => hostOf(folderPath) === null && summary.tone === 'working')
    .length
}

export function getActiveTerminals(): ActiveTerminalItem[] {
  return activeWork.terminals
}

export function refreshActiveWork(folderPath?: string): Promise<void> {
  return feed?.refresh(hostOf(folderPath)) ?? Promise.resolve()
}

export function markActiveWorkDisconnected(): void {
  feed?.invalidate(null)
}

/** The last successful read of the folder's host; a new object on every refresh. */
export function getActiveWorkSnapshot(folderPath: string): ActiveWorkSnapshot | undefined {
  return snapshots.get(hostOf(folderPath))
}

/** Observe each authority independently; only its successful read is evidence of absence. */
export function initActiveWorkState(onSnapshot: (server: Host, snapshot: ActiveWorkSnapshot) => void) {
  feed?.dispose()
  const reads = new Map<Host, HostRead>()
  const cleanups: Unsubscribe[] = []
  const current = { refresh, invalidate, dispose }
  feed = current
  const isCurrent = () => feed === current

  function dispose(): void {
    if (!isCurrent()) return
    feed = null
    snapshots.clear()
    available.clear()
    for (const cleanup of cleanups) cleanup()
  }

  function invalidate(server: Host): void {
    available.delete(server)
    const read = reads.get(server)
    if (read) {
      read.revision++
      read.queued = false
    }
  }

  function refresh(server: Host): Promise<void> {
    if (!isCurrent()) return Promise.resolve()
    let read = reads.get(server)
    if (!read) {
      read = { revision: 0, queued: false }
      reads.set(server, read)
    }
    read.queued = true
    return (read.pending ??= Promise.resolve().then(() => drain(server, read)))
  }

  async function drain(server: Host, read: HostRead): Promise<void> {
    try {
      while (isCurrent() && read.queued) {
        read.queued = false
        const revision = read.revision
        let snapshot: ActiveWorkSnapshot
        try {
          snapshot = await backend.activeWork.list(server)
        } catch (error) {
          if (!isCurrent() || revision !== read.revision) continue
          available.delete(server)
          if (!read.queued) throw error
          reportReadFailure(server, error)
          continue
        }
        if (!isCurrent() || revision !== read.revision) continue
        snapshots.set(server, snapshot)
        available.add(server)
        try {
          onSnapshot(server, snapshot)
        } catch (error) {
          logClientError('active work reconciliation failed', { server, error })
        }
      }
    } finally {
      read.pending = undefined
    }
  }

  function reportReadFailure(server: Host, error: unknown): void {
    if (isCurrent()) logClientError('active work refresh failed', { server, error })
  }

  function request(server: Host): void {
    void refresh(server).catch((error) => reportReadFailure(server, error))
  }

  function syncMachines(): void {
    const machines = machineInventory()
    if (!machines) return
    const ids = new Set(machines.map(({ id }) => id))
    for (const server of reads.keys()) {
      if (server === null || ids.has(server)) continue
      invalidate(server)
      // Removing a pairing removes its discovery rows, not retained views or dismissals.
      snapshots.delete(server)
      reads.delete(server)
    }
    // Reading active work is itself a routed request, so also dials idle machines.
    for (const id of ids) request(id)
  }

  // Subscribe before taking the first snapshot so a change between them cannot be missed.
  void Promise.all([
    backend.activeWork.onChanged((server) => {
      if (isCurrent()) request(server)
    }),
    backend.machines.onStatus(({ host, status }) => {
      if (!isCurrent()) return
      if (status.state === 'connected') request(host)
      else invalidate(host)
    })
  ])
    .then((stops) => {
      if (!isCurrent()) {
        for (const stop of stops) stop()
        return
      }
      cleanups.push(...stops)
      request(null)
      cleanups.push(
        $effect.root(() => {
          $effect(syncMachines)
        })
      )
    })
    .catch((error) => {
      if (isCurrent()) logClientError('active work listener failed', { error })
    })
  return current
}
