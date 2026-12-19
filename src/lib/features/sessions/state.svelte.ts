import { SvelteMap } from 'svelte/reactivity'
import { backend } from '$lib/api/backend'
import { getHostConnection } from '$lib/api/hostConnection.svelte'
import { chatHostKey } from '$lib/features/chat/identity'
import { getMachines, machineInventory } from '$lib/features/machines/state.svelte'
import type { ChatRow } from '$lib/types/backend'
import { logClientError } from '$lib/utils/client-error'

type Host = string | null
type Read = { revision: number; queued: boolean; pending?: Promise<void> }

const lists = new SvelteMap<Host, ChatRow[]>()
const homes = new SvelteMap<Host, string>()
const rows = $derived([...lists.values()].flat())
const byKey = $derived(new Map(rows.map((row) => [chatHostKey(row.folderPath, row.sessionId), row])))
let feed: { refresh(host?: Host): Promise<void>; dispose(): void } | null = null

export function getChatRows(): readonly ChatRow[] {
  return rows
}

export function getChatRow(folderPath: string, sessionId: string): ChatRow | undefined {
  return byKey.get(chatHostKey(folderPath, sessionId))
}

export function isConnected(host: Host): boolean {
  return (
    (getHostConnection() ?? 'connected') === 'connected' &&
    (host === null || getMachines().some(({ id, state }) => id === host && state === 'connected'))
  )
}

export function isHostListed(host: Host): boolean {
  return lists.has(host)
}

export function getChatsHome(host: Host): string | null {
  return homes.get(host) ?? null
}

export function recentFolders(host: Host, limit = 8): string[] {
  const home = getChatsHome(host)
  const recent = new Set<string>()
  // The service already lists chats newest first.
  for (const { folderPath } of lists.get(host) ?? []) {
    if (recent.size >= limit) break
    if (folderPath !== home) recent.add(folderPath)
  }
  return [...recent]
}

export function refreshChatLists(host?: Host): Promise<void> {
  return feed?.refresh(host) ?? Promise.resolve()
}

export function initChatLists(): { dispose(): void } {
  feed?.dispose()
  const current = { refresh, dispose }
  feed = current
  const reads = new Map<Host, Read>()
  let connected = new Set<Host>()
  let stopWatching: (() => void) | undefined
  let unsubscribe: (() => void) | undefined

  function dispose() {
    if (feed !== current) return
    feed = null
    unsubscribe?.()
    stopWatching?.()
    reads.clear()
    lists.clear()
    homes.clear()
  }

  async function refresh(host?: Host): Promise<void> {
    if (feed !== current) return
    if (host === undefined) {
      await Promise.all([null, ...(machineInventory() ?? []).map(({ id }) => id)].map(refresh))
      return
    }
    let read = reads.get(host)
    if (!read) {
      read = { revision: 0, queued: false }
      reads.set(host, read)
    }
    read.queued = true
    return (read.pending ??= Promise.resolve().then(() => drain(host, read)))
  }

  async function drain(host: Host, read: Read) {
    try {
      while (reads.get(host) === read && read.queued) {
        read.queued = false
        const revision = read.revision
        const valid = () => reads.get(host) === read && revision === read.revision
        try {
          const { chats } = await backend.chats.list(host)
          if (!valid()) continue
          lists.set(host, chats)
          if (!homes.has(host)) {
            const home = await backend.chats.home(host)
            if (valid()) homes.set(host, home)
          }
        } catch (error) {
          if (valid()) logClientError('Chat list refresh failed', { host, error })
        }
      }
    } finally {
      read.pending = undefined
    }
  }

  function syncMachines() {
    const machines = getMachines()
    const known = new Set<Host>([null, ...machines.map(({ id }) => id)])
    const online = new Set<Host>()
    if ((getHostConnection() ?? 'connected') === 'connected') {
      online.add(null)
      for (const machine of machines) if (machine.state === 'connected') online.add(machine.id)
    }
    for (const [host, read] of reads) {
      if (!known.has(host)) {
        reads.delete(host)
        lists.delete(host)
        homes.delete(host)
      } else if (connected.has(host) && !online.has(host)) {
        // An offline host keeps its last good list, but not replies from the previous connection.
        read.revision++
        read.queued = false
      }
    }
    for (const host of known) {
      if (!reads.has(host) || (online.has(host) && !connected.has(host))) void refresh(host)
    }
    connected = online
  }

  // Subscribe before taking the first snapshot so a fast index sweep cannot be missed.
  void backend.chats
    .onChanged((host) => void refresh(host))
    .then((stop) => {
      if (feed === current) unsubscribe = stop
      else stop()
    })
    .catch((error) => logClientError('Chat change listener failed', { error }))
    .finally(() => {
      if (feed === current)
        stopWatching = $effect.root(() => {
          $effect(syncMachines)
        })
    })
  return current
}
