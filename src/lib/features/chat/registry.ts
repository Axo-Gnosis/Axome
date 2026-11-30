import type { ChatPart } from '$lib/types/backend'
import { ChatController, type ChatCallbacks } from './controller.svelte'
import type { ChatItemId, OpenChatItem } from './identity'
import { ChatViewState } from './viewState.svelte'

export interface ChatRegistryEntry {
  controller: ChatController
  view: ChatViewState
}

export type ChatSeed = { kind: 'draft' | 'send'; parts: ChatPart[] }

const entries = new Map<ChatItemId, ChatRegistryEntry>()

export function ensureEntry(item: OpenChatItem, callbacks: ChatCallbacks, seed?: ChatSeed): ChatRegistryEntry {
  let entry = entries.get(item.key)
  if (!entry) {
    const { folderPath, sessionId } = item
    const controller = new ChatController(
      item.isChild && sessionId !== null
        ? { kind: 'observe-existing', folderPath, sessionId }
        : { kind: 'create-or-recover', folderPath, sessionId },
      callbacks
    )
    if (seed?.kind === 'draft') controller.draft = seed.parts
    entry = { controller, view: new ChatViewState() }
    entries.set(item.key, entry)
  } else if (item.isChild) {
    entry.controller.observeAsChild()
  }
  if (seed?.kind === 'send') entry.controller.offerSeed(seed.parts)
  return entry
}

export function getEntry(id: ChatItemId): ChatRegistryEntry | undefined {
  return entries.get(id)
}

export function getController(id: ChatItemId): ChatController | undefined {
  return getEntry(id)?.controller
}

export function releaseEntry(id: ChatItemId): void {
  getController(id)?.release()
  entries.delete(id)
}

export function releaseAllEntries(): void {
  for (const { controller } of entries.values()) controller.release()
  entries.clear()
}
