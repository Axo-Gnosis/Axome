import { untrack } from 'svelte'
import { SvelteMap } from 'svelte/reactivity'
import { backend } from '$lib/api/backend'
import type {
  ChatBoardEvent,
  ChatBoardMessage,
  ChatBoardParticipant,
  ChatBoardRecipientStatus
} from '$lib/types/backend'
import { getErrorMessage } from '$lib/utils/client-error'

function treeKey(folderPath: string, rootSessionId: string): string {
  return `${folderPath}\0${rootSessionId}`
}

function receiptKey(messageId: string, sessionId: string): string {
  return `${messageId}\0${sessionId}`
}

export class BoardStore {
  rootSessionId: string
  folderPath: string
  readOnly = $state(false)
  loaded = $state(false)
  error = $state<string | null>(null)
  readonly participants = new SvelteMap<string, ChatBoardParticipant>()
  messages = $state.raw<ChatBoardMessage[]>([])
  /** Keyed by `${messageId}\0${sessionId}` so receipt updates stay O(1) without array churn. */
  readonly receipts = new SvelteMap<string, ChatBoardRecipientStatus>()
  hasMore = $state(false)
  loadingOlder = $state(false)
  lastReadSeq = $state(0)

  constructor(folderPath: string, rootSessionId: string) {
    this.folderPath = folderPath
    this.rootSessionId = rootSessionId
  }
}

type Entry = {
  key: string
  store: BoardStore
  refs: number
  detach: (() => void) | null
}

const entries = new SvelteMap<string, Entry>()

function seedReceipts(store: BoardStore, message: ChatBoardMessage): void {
  for (const recipient of message.recipients) {
    const key = receiptKey(message.id, recipient.sessionId)
    if (!store.receipts.has(key)) store.receipts.set(key, recipient.status)
  }
}

function mergeMessages(list: readonly ChatBoardMessage[], incoming: readonly ChatBoardMessage[]): ChatBoardMessage[] {
  if (!incoming.length) return list.slice()
  if (incoming.length === 1 && list.length > 0 && incoming[0].seq > list[list.length - 1].seq) {
    if (!list.some((item) => item.id === incoming[0].id)) return [...list, incoming[0]]
  }
  const byId = new Map<string, ChatBoardMessage>()
  const bySeq = new Map<number, ChatBoardMessage>()
  for (const item of list) {
    byId.set(item.id, item)
    bySeq.set(item.seq, item)
  }
  for (const item of incoming) {
    const existingById = byId.get(item.id)
    if (existingById && existingById.seq !== item.seq) bySeq.delete(existingById.seq)
    const existingBySeq = bySeq.get(item.seq)
    if (existingBySeq && existingBySeq.id !== item.id) byId.delete(existingBySeq.id)
    byId.set(item.id, item)
    bySeq.set(item.seq, item)
  }
  return [...bySeq.values()].sort((a, b) => a.seq - b.seq)
}

export function applyBoardEvent(store: BoardStore, event: ChatBoardEvent): void {
  switch (event.type) {
    case 'snapshot': {
      const { snapshot } = event
      store.rootSessionId = snapshot.rootSessionId
      store.readOnly = snapshot.readOnly
      store.loaded = true
      store.error = null

      store.participants.clear()
      for (const participant of snapshot.participants) {
        store.participants.set(participant.sessionId, participant)
      }

      store.receipts.clear()
      store.hasMore = snapshot.hasMore

      const sorted = mergeMessages([], snapshot.messages)
      store.messages = sorted
      for (const message of sorted) {
        seedReceipts(store, message)
      }
      break
    }
    case 'participant': {
      store.participants.set(event.participant.sessionId, event.participant)
      break
    }
    case 'message': {
      const { message } = event
      store.messages = mergeMessages(store.messages, [message])
      seedReceipts(store, message)
      break
    }
    case 'receipt': {
      store.receipts.set(receiptKey(event.messageId, event.sessionId), event.status)
      break
    }
    case 'closed': {
      store.error = event.message || (event.missing ? 'The axo session no longer exists.' : null)
      break
    }
    case 'reconnecting': {
      break
    }
  }
}

export function getReceiptStatus(
  store: BoardStore,
  messageId: string,
  sessionId: string,
  fallback: ChatBoardRecipientStatus
): ChatBoardRecipientStatus {
  return store.receipts.get(receiptKey(messageId, sessionId)) ?? fallback
}

export function boardUnreadCount(store: BoardStore): number {
  if (!store.messages.length) return 0
  let count = 0
  for (const message of store.messages) {
    if (message.seq > store.lastReadSeq) count++
  }
  return count
}

export function markBoardRead(store: BoardStore): void {
  untrack(() => {
    const latest = store.messages.at(-1)?.seq ?? 0
    if (latest > store.lastReadSeq) store.lastReadSeq = latest
  })
}

export function getBoardStore(folderPath: string, rootSessionId: string): BoardStore | undefined {
  return entries.get(treeKey(folderPath, rootSessionId))?.store
}

function attachEntry(entry: Entry): void {
  entry.detach?.()
  entry.detach = backend.chat.attachBoard(entry.store.folderPath, entry.store.rootSessionId, (event) => {
    applyBoardEvent(entry.store, event)
  })
}

/**
 * Keeps the root session's board stream open while any view shows it; returns the release.
 * Safe to call from an effect: reads and writes to `entries` are untracked so the caller's effect
 * only re-runs when its own arguments change.
 */
export function retainBoard(folderPath: string, rootSessionId: string): () => void {
  const entry = untrack(() => {
    const key = treeKey(folderPath, rootSessionId)
    let existing = entries.get(key)
    if (!existing) {
      existing = {
        key,
        store: new BoardStore(folderPath, rootSessionId),
        refs: 0,
        detach: null
      }
      entries.set(key, existing)
    }
    existing.refs++
    if (existing.refs === 1) attachEntry(existing)
    return existing
  })

  let released = false
  return () => {
    if (released) return
    released = true
    untrack(() => {
      entry.refs--
      if (entry.refs > 0) return
      entry.detach?.()
      entry.detach = null
      if (entries.get(entry.key) === entry) entries.delete(entry.key)
    })
  }
}

export async function loadOlderBoard(folderPath: string, rootSessionId: string, limit = 50): Promise<void> {
  const entry = entries.get(treeKey(folderPath, rootSessionId))
  if (!entry) return
  const { store } = entry
  if (store.loadingOlder) return

  const beforeSeq = store.messages.length ? store.messages[0].seq : null
  store.loadingOlder = true
  try {
    const page = await backend.chat.boardHistory(store.folderPath, store.rootSessionId, beforeSeq, limit)
    store.messages = mergeMessages(store.messages, page.messages)
    for (const message of page.messages) {
      seedReceipts(store, message)
    }
    store.hasMore = page.hasMore
  } catch (error) {
    store.error = getErrorMessage(error)
  } finally {
    store.loadingOlder = false
  }
}
