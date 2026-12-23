import { SvelteMap, SvelteSet } from 'svelte/reactivity'
import { backend } from '$lib/api/backend'
import { getHostConnection } from '$lib/api/hostConnection.svelte'
import { chatHostKey } from '$lib/features/chat/identity'
import { createHostFeed, type Host, type HostFeed, type RefreshReason } from '$lib/features/machines/hostFeed.svelte'
import type { ActiveTerminalItem, ActiveWorkSnapshot, CompletedTerminalItem } from '$lib/types/backend'
import { logClientError } from '$lib/utils/client-error'
import { hostOf } from '$lib/utils/location'
import { projectActiveChats, type ActiveChat } from './projection'

const snapshots = new SvelteMap<Host, ActiveWorkSnapshot>()
const finished = new SvelteMap<Host, CompletedTerminalItem[]>()
const available = new SvelteSet<Host>()
const allFinished = $derived([...finished.values()].flat())
const activeWork = $derived.by(() => {
  const chatsByHostKey = projectActiveChats([...snapshots.values()].flatMap(({ chats }) => chats))
  const terminals: ActiveTerminalItem[] = []
  for (const [host, snapshot] of snapshots) {
    const done = finished.get(host)
    if (!done?.length) {
      terminals.push(...snapshot.terminals)
      continue
    }
    // A process can exit between the active-work snapshot and the completed-runs read.
    const doneIds = new Set(done.map(({ runId }) => runId))
    for (const run of snapshot.terminals) {
      if (!doneIds.has(run.runId)) terminals.push(run)
    }
  }
  return { chats: [...chatsByHostKey.values()], chatsByHostKey, terminals }
})

let feed: HostFeed | undefined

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

/** Finished runs not closed yet, newest first per host. */
export function getFinishedTerminals(host: Host): readonly CompletedTerminalItem[] {
  return finished.get(host) ?? []
}

export function getAllFinishedTerminals(): readonly CompletedTerminalItem[] {
  return allFinished
}

/** Exits and closes both announce an active-work change. Losing this list must not hide live work. */
async function readFinished(host: Host, snapshot: ActiveWorkSnapshot): Promise<void> {
  try {
    const runs = await backend.pty.listCompleted(host)
    // A newer snapshot brings its own read; this reply may already be stale.
    if (snapshots.get(host) === snapshot) finished.set(host, runs)
  } catch (error) {
    logClientError('finished terminals refresh failed', { host, error })
  }
}

export function refreshActiveWork(folderPath?: string): Promise<void> {
  return refreshActiveWorkForHost(hostOf(folderPath))
}

export function refreshActiveWorkForHost(host: Host, reason?: RefreshReason): Promise<void> {
  return feed?.refresh(host, reason) ?? Promise.resolve()
}

export function markActiveWorkDisconnected(host?: Host): void {
  feed?.disconnect(host)
}

/** Observe each authority independently; only its successful read is evidence of absence. */
export function initActiveWorkState(onSnapshot: (server: Host, snapshot: ActiveWorkSnapshot) => void) {
  feed?.dispose()
  feed = createHostFeed({
    label: 'Active work',
    source: backend.activeWork,
    publish(server, snapshot) {
      snapshots.set(server, snapshot)
      available.add(server)
      void readFinished(server, snapshot)
      try {
        onSnapshot(server, snapshot)
      } catch (error) {
        logClientError('active work reconciliation failed', { server, error })
      }
    },
    unavailable: (server) => available.delete(server),
    // Forget discovery rows, not retained views or dismissals.
    forget: (server) => {
      snapshots.delete(server)
      finished.delete(server)
    }
  })
  return feed
}
