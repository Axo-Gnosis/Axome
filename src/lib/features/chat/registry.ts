import { SvelteMap } from 'svelte/reactivity'
import { ChatController, type ChatCallbacks } from './controller.svelte'
import type { ChatItemId, OpenChatItem } from './identity'
import { ChatViewState } from './viewState.svelte'

export interface ChatRegistryEntry {
  controller: ChatController
  view: ChatViewState
}

const entries = new SvelteMap<ChatItemId, ChatRegistryEntry>()

/**
 * Must be called outside any Svelte component effect or `$derived`: `ChatController` owns
 * class-field `$derived`s (`turns`, `#stream`, etc.), which become permanently `derived_inert`
 * if captured by a transient component effect that later unmounts.
 */
export function ensureEntry(item: OpenChatItem, callbacks?: ChatCallbacks): ChatRegistryEntry {
  let entry = entries.get(item.key)
  if (!entry) {
    const { folderPath, sessionId } = item
    const controller = new ChatController(
      item.isChild && sessionId !== null
        ? { kind: 'observe-existing', folderPath, sessionId }
        : { kind: 'attach-or-create', folderPath, sessionId },
      callbacks
    )
    entry = { controller, view: new ChatViewState() }
    entries.set(item.key, entry)
  } else if (item.isChild) {
    entry.controller.observeAsChild()
  }
  return entry
}

export function getEntry(id: ChatItemId): ChatRegistryEntry | undefined {
  return entries.get(id)
}

export function getController(id: ChatItemId): ChatController | undefined {
  return getEntry(id)?.controller
}

export interface ChatWorkSnapshot {
  controller: ChatController | undefined
  kinds: string[]
  state: string | undefined
}

/** Window-local consent only. Never persist this snapshot: it contains the full private input. */
export function snapshotWork(id: ChatItemId): ChatWorkSnapshot {
  const controller = getController(id)
  const work = controller?.unsentWork
  return { controller, kinds: Object.keys(work ?? {}), state: JSON.stringify(work) }
}

export function workUnchanged(id: ChatItemId, expected: ChatWorkSnapshot): boolean {
  const controller = getController(id)
  return controller === expected.controller && JSON.stringify(controller?.unsentWork) === expected.state
}

export function releaseEntry(id: ChatItemId): void {
  getController(id)?.release()
  entries.delete(id)
}

export function releaseAllEntries(): void {
  for (const { controller } of entries.values()) controller.release()
  entries.clear()
}
