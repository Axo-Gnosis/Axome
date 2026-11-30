import { backend } from '$lib/api/backend'
import { getHostConnection } from '$lib/api/hostConnection.svelte'
import { chatHostKey } from '$lib/features/chat/identity'
import type { ActiveTerminalItem, ActiveWorkSnapshot } from '$lib/types/backend'
import { logClientError } from '$lib/utils/client-error'
import { isUnreachableFolder, projectActiveChats, retainUnreachableWork, type ActiveChat } from './projection'

const EMPTY_ACTIVE_WORK: ActiveWorkSnapshot = { chats: [], terminals: [], unreachable: [] }

let observedWork = $state.raw<ActiveWorkSnapshot | null>(null)
const activeWork = $derived.by(() => {
  const { chats, terminals, unreachable } = observedWork ?? EMPTY_ACTIVE_WORK
  const chatsByHostKey = projectActiveChats(chats)
  return { chats: [...chatsByHostKey.values()], chatsByHostKey, terminals, unreachable }
})

let feed: { onSnapshot?: (snapshot: ActiveWorkSnapshot) => void; dispose(): void } | null = null
let refreshInFlight: Promise<void> | null = null
let refreshQueued = false

export function canObserveActiveWork(folderPath: string): boolean {
  const connection = getHostConnection()
  return (
    (connection === null || connection === 'connected') &&
    observedWork !== null &&
    !isUnreachableFolder(folderPath, observedWork.unreachable)
  )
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

export function getActiveTerminals(): ActiveTerminalItem[] {
  return getActiveWork().terminals
}

export function refreshActiveWork(): Promise<void> {
  if (!feed) return Promise.resolve()
  refreshQueued = true
  return (refreshInFlight ??= Promise.resolve().then(drainRefreshes))
}

async function drainRefreshes(): Promise<void> {
  try {
    while (feed && refreshQueued) {
      const current = feed
      refreshQueued = false

      let snapshot: ActiveWorkSnapshot
      try {
        snapshot = await backend.activeWork.list()
      } catch (error) {
        // A newer refresh still gets its read, even if the preceding one failed.
        if (feed === current && !refreshQueued) throw error
        continue
      }

      if (feed !== current) continue
      observedWork = retainUnreachableWork(snapshot, observedWork)
      try {
        current.onSnapshot?.(snapshot)
      } catch (error) {
        logClientError('active work snapshot callback failed', { error })
      }
    }
  } finally {
    refreshInFlight = null
  }
}

/** Delivers each commit synchronously; `ready` only signals completion of the initial refresh. */
export function initActiveWorkState(onSnapshot?: (snapshot: ActiveWorkSnapshot) => void) {
  feed?.dispose()
  let unsubscribe: (() => void) | undefined
  const current = { onSnapshot, dispose }
  feed = current

  function dispose(): void {
    if (feed !== current) return
    feed = null
    refreshQueued = false
    observedWork = null
    unsubscribe?.()
  }

  const ready = (async () => {
    try {
      const stop = await backend.activeWork.onChanged(() => {
        if (feed === current) void refreshActiveWork().catch(() => {})
      })
      if (feed !== current) {
        stop()
        return
      }
      unsubscribe = stop
      await refreshActiveWork()
    } catch (error) {
      dispose()
      throw error
    }
  })()

  return { ready, dispose }
}
