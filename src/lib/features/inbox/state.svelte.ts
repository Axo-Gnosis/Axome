import { SvelteMap } from 'svelte/reactivity'
import { backend } from '$lib/api/backend'
import { chatHostKey } from '$lib/features/chat/identity'
import {
  createHostFeed,
  nextFeedVersion,
  type Host,
  type HostFeed,
  type RefreshReason
} from '$lib/features/machines/hostFeed.svelte'
import { chatsHomeLabel, isSpaceFolder } from '$lib/features/machines/state.svelte'
import type { ChatRow } from '$lib/types/backend'
import { folderName } from '$lib/utils/paths'

const lists = new SvelteMap<Host, ChatRow[]>()
const versions = new SvelteMap<Host, number>()
const rows = $derived([...lists.values()].flat())
const byKey = $derived(new Map(rows.map((row) => [chatHostKey(row.folderPath, row.sessionId), row])))
let feed: HostFeed | undefined

export function getChatRows(): readonly ChatRow[] {
  return rows
}

export function getChatListVersion(host: Host): number {
  return versions.get(host) ?? 0
}

export function getChatRow(folderPath: string, sessionId: string): ChatRow | undefined {
  return byKey.get(chatHostKey(folderPath, sessionId))
}

export function isHostListed(host: Host): boolean {
  return lists.has(host)
}

export function folderLabel(folderPath: string): string {
  return isSpaceFolder(folderPath) ? 'Space' : folderName(folderPath)
}

export function recentFolders(host: Host, limit = 8): string[] {
  const space = chatsHomeLabel(host)
  const recent = new Set<string>()
  // The service already lists chats newest first.
  for (const { folderPath, folderExists } of lists.get(host) ?? []) {
    if (recent.size >= limit) break
    if (folderExists && folderPath !== space) recent.add(folderPath)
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
    publish: (host, { chats }) => {
      lists.set(host, chats)
      versions.set(host, nextFeedVersion())
    },
    forget: (host) => {
      lists.delete(host)
      versions.delete(host)
    }
  })
  return feed
}
