import { SvelteMap, SvelteSet } from 'svelte/reactivity'
import { backend } from '$lib/api/backend'
import { getHostConnection } from '$lib/api/hostConnection.svelte'
import { chatHostKey } from '$lib/features/chat/identity'
import { createHostFeed, type Host, type HostFeed, type RefreshReason } from '$lib/features/machines/hostFeed.svelte'
import type { ActiveTerminalItem, ActiveWorkSnapshot } from '$lib/types/backend'
import { logClientError } from '$lib/utils/client-error'
import { hostOf } from '$lib/utils/location'
import { projectActiveChats, type ActiveChat } from './projection'

const snapshots = new SvelteMap<Host, ActiveWorkSnapshot>()
const available = new SvelteSet<Host>()
const activeWork = $derived.by(() => {
  const work = [...snapshots.values()]
  const chatsByHostKey = projectActiveChats(work.flatMap(({ chats }) => chats))
  return { chats: [...chatsByHostKey.values()], chatsByHostKey, terminals: work.flatMap(({ terminals }) => terminals) }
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

export function refreshActiveWork(folderPath?: string): Promise<void> {
  return refreshActiveWorkForHost(hostOf(folderPath))
}

export function refreshActiveWorkForHost(host: Host, reason?: RefreshReason): Promise<void> {
  return feed?.refresh(host, reason) ?? Promise.resolve()
}

export function markActiveWorkDisconnected(host?: Host): void {
  feed?.disconnect(host)
}

/** The last successful read of the folder's host; a new object on every refresh. */
export function getActiveWorkSnapshot(folderPath: string): ActiveWorkSnapshot | undefined {
  return snapshots.get(hostOf(folderPath))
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
      try {
        onSnapshot(server, snapshot)
      } catch (error) {
        logClientError('active work reconciliation failed', { server, error })
      }
    },
    unavailable: (server) => available.delete(server),
    // Forget discovery rows, not retained views or dismissals.
    forget: (server) => snapshots.delete(server)
  })
  return feed
}
