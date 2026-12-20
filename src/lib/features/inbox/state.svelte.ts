import { SvelteMap } from 'svelte/reactivity'
import { backend } from '$lib/api/backend'
import { chatHostKey } from '$lib/features/chat/identity'
import { createHostFeed, type Host, type HostFeed, type RefreshReason } from '$lib/features/machines/hostFeed.svelte'
import { chatsHomeLabel, machineName } from '$lib/features/machines/state.svelte'
import type { ChatRow } from '$lib/types/backend'
import { hostOf } from '$lib/utils/location'
import { folderName } from '$lib/utils/paths'

const lists = new SvelteMap<Host, ChatRow[]>()
const rows = $derived([...lists.values()].flat())
const byKey = $derived(new Map(rows.map((row) => [chatHostKey(row.folderPath, row.sessionId), row])))
let feed: HostFeed | undefined

export function getChatRows(): readonly ChatRow[] {
  return rows
}

export function getChatRow(folderPath: string, sessionId: string): ChatRow | undefined {
  return byKey.get(chatHostKey(folderPath, sessionId))
}

export function isHostListed(host: Host): boolean {
  return lists.has(host)
}

export function folderLabel(folderPath: string): string {
  return chatsHomeLabel(hostOf(folderPath)) === folderPath ? 'Home' : folderName(folderPath)
}

export function locationLabel(folderPath: string): string {
  const host = hostOf(folderPath)
  const label = folderLabel(folderPath)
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

export function refreshChatLists(host: Host, reason?: RefreshReason): Promise<void> {
  return feed?.refresh(host, reason) ?? Promise.resolve()
}

export function markChatListsDisconnected(host?: Host): void {
  feed?.disconnect(host)
}

export function initChatLists(): { dispose(): void } {
  feed?.dispose()
  feed = createHostFeed({
    label: 'Chat list',
    source: backend.chats,
    publish: (host, { chats }) => lists.set(host, chats),
    forget: (host) => lists.delete(host)
  })
  return feed
}
