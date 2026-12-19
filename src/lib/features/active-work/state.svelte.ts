import { SvelteMap, SvelteSet } from 'svelte/reactivity'
import { backend } from '$lib/api/backend'
import { getHostConnection } from '$lib/api/hostConnection.svelte'
import type { Unsubscribe } from '$lib/api/transport'
import { chatHostKey } from '$lib/features/chat/identity'
import { platform } from '$lib/platform'
import type { ActiveTerminalItem, ActiveWorkSnapshot } from '$lib/types/backend'
import { logClientError } from '$lib/utils/client-error'
import { serverOf } from '$lib/utils/paths'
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
  return (connection === null || connection === 'connected') && available.has(serverOf(folderPath))
}

export function getActiveWork() {
  return activeWork
}

export function getActiveChat(folderPath: string, sessionId: string): ActiveChat | undefined {
  return activeWork.chatsByHostKey.get(chatHostKey(folderPath, sessionId))
}

export function getActiveChats(): ActiveChat[] {
  return activeWork.chats
}

export function getLocalWorkingChatCount(): number | null {
  if (!available.has(null)) return null
  return activeWork.chats.filter(
    ({ folderPath, summary }) => serverOf(folderPath) === null && summary.tone === 'working'
  ).length
}

export function getActiveTerminals(): ActiveTerminalItem[] {
  return activeWork.terminals
}

export function refreshActiveWork(folderPath?: string): Promise<void> {
  return feed?.refresh(serverOf(folderPath)) ?? Promise.resolve()
}

export function markActiveWorkDisconnected(): void {
  feed?.invalidate(null)
}

/** The last successful read of the folder's host; a new object on every refresh. */
export function getActiveWorkSnapshot(folderPath: string): ActiveWorkSnapshot | undefined {
  return snapshots.get(serverOf(folderPath))
}

/** Observe each authority independently; only its successful read is evidence of absence. */
export function initActiveWorkState(onSnapshot: (server: Host, snapshot: ActiveWorkSnapshot) => void) {
  feed?.dispose()
  const reads = new Map<Host, HostRead>()
  const cleanups: Unsubscribe[] = []
  const current = { refresh, invalidate, dispose }
  feed = current
  const isCurrent = () => feed === current
  let inventoryRevision = 0
  const kicked = new Set<string>()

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
        let snapshot: ActiveWorkSnapshot | null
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
        if (snapshot === null) {
          available.delete(server)
          continue
        }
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

  async function refreshServers(): Promise<void> {
    const revision = ++inventoryRevision
    try {
      const servers = new Set(await backend.activeWork.servers())
      if (!isCurrent() || revision !== inventoryRevision) return
      for (const server of reads.keys()) {
        if (server === null || servers.has(server)) continue
        invalidate(server)
        // Removing a pairing removes its discovery rows, not its retained views or dismissals.
        snapshots.delete(server)
        reads.delete(server)
      }
      for (const server of servers) {
        request(server)
        // Connect a paired host once so its projects show live work before one of its folders is opened.
        if (kicked.has(server)) continue
        kicked.add(server)
        void platform.native?.remotes.reconnect(server).then(
          () => request(server),
          () => {}
        )
      }
    } catch (error) {
      if (isCurrent() && revision === inventoryRevision) logClientError('active work server list failed', { error })
    }
  }

  function watch(
    label: string,
    subscribe: () => Promise<Unsubscribe>,
    resync: (initial: boolean) => void
  ): Promise<void> {
    let delay = 1_000
    let retry: ReturnType<typeof setTimeout> | undefined
    let unsubscribe: Unsubscribe | undefined
    cleanups.push(() => {
      clearTimeout(retry)
      unsubscribe?.()
    })
    async function connect(initial: boolean): Promise<void> {
      try {
        const stop = await subscribe()
        if (!isCurrent()) {
          stop()
          return
        }
        unsubscribe = stop
      } catch (error) {
        if (!isCurrent()) return
        logClientError(`active work ${label} listener failed`, { error })
        retry = setTimeout(() => void connect(false), delay)
        delay = Math.min(delay * 2, 30_000)
      }
      if (isCurrent()) resync(initial)
    }
    return connect(true)
  }

  const native = platform.native
  const changes = watch(
    'change',
    () =>
      backend.activeWork.onChanged((server, connected) => {
        if (!isCurrent()) return
        if (connected === false) invalidate(server)
        else request(server)
      }),
    (initial) => {
      request(null)
      if (native && !initial) void refreshServers()
    }
  )
  if (native) {
    const settings = watch(
      'settings',
      () =>
        backend.settings.onChanged(({ layer }) => {
          if (isCurrent() && layer === 'global') void refreshServers()
        }),
      (initial) => {
        if (!initial) void refreshServers()
      }
    )
    void Promise.all([changes, settings]).then(() => {
      if (isCurrent()) void refreshServers()
    })
  }
  return current
}
