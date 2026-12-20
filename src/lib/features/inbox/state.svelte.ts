import { SvelteMap } from 'svelte/reactivity'
import { backend } from '$lib/api/backend'
import { chatHostKey } from '$lib/features/chat/identity'
import {
  chatsHomeLabel,
  getMachines,
  isMachineConnected,
  machineInventory,
  machineName
} from '$lib/features/machines/state.svelte'
import type { ChatRow } from '$lib/types/backend'
import { logClientError } from '$lib/utils/client-error'
import { hostOf } from '$lib/utils/location'
import { folderName } from '$lib/utils/paths'

type Host = string | null
type Read = { revision: number; queued: boolean; pending?: Promise<void> }

const lists = new SvelteMap<Host, ChatRow[]>()
const rows = $derived([...lists.values()].flat())
const byKey = $derived(new Map(rows.map((row) => [chatHostKey(row.folderPath, row.sessionId), row])))
let feed: { refresh(host?: Host): Promise<void>; dispose(): void } | null = null

export function getChatRows(): readonly ChatRow[] {
  return rows
}

export function getChatRow(folderPath: string, sessionId: string): ChatRow | undefined {
  return byKey.get(chatHostKey(folderPath, sessionId))
}

export function isHostListed(host: Host): boolean {
  return lists.has(host)
}

/** Compact row and picker label: the machine, then `Home` or the folder name. */
export function locationLabel(folderPath: string): string {
  const host = hostOf(folderPath)
  const label = chatsHomeLabel(host) === folderPath ? 'Home' : folderName(folderPath)
  return host ? `${machineName(host)} · ${label}` : label
}

export function recentFolders(host: Host, limit = 8): string[] {
  const home = chatsHomeLabel(host)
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
    const online = new Set([...known].filter(isMachineConnected))
    for (const [host, read] of reads) {
      if (!known.has(host)) {
        reads.delete(host)
        lists.delete(host)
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
