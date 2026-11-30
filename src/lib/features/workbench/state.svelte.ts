// Open-work selection. Switching views never stops live work.
import * as chats from '$lib/features/chat/registry'
import { setActiveProject } from '$lib/features/workbench/focus.svelte'
import type { ChatItemId, OpenChatItem } from '$lib/features/workbench/model'
import {
  bindChatSession,
  getOpenItem,
  getOpenItems,
  getSelectedItem,
  hydrateOpenItems,
  retainChat,
  retainTerminal,
  selectOpenItem,
  updateChatItem,
  type TerminalOpenInput
} from '$lib/features/workbench/openItems.svelte'
import { loadLastActiveProject } from '$lib/features/workbench/persistence'
import { restoreRightPanes } from '$lib/features/workbench/rightPane.svelte'

export { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'

/** Chat selection is published only after its entry exists. Reading never creates one. */
export function getSelectedChatEntry(): chats.ChatRegistryEntry | null {
  const item = getSelectedItem()
  return item?.kind === 'chat' ? (chats.getEntry(item.key) ?? null) : null
}

function selectFolderChat(folderPath: string, preferRetained = false): void {
  const retained = preferRetained
    ? getOpenItems().find((item) => item.kind === 'chat' && item.folderPath === folderPath)
    : undefined
  if (retained?.kind === 'chat') selectChatItem(retained)
  else selectChatView(folderPath, null)
}

/** Resolve and focus a folder before opening its chat and any requested destination. */
export function openFolder(
  path: string,
  afterOpen?: (folderPath: string) => void | Promise<void>
): Promise<string | null> {
  return setActiveProject(
    path,
    async (folderPath) => {
      selectFolderChat(folderPath)
      await afterOpen?.(folderPath)
      return folderPath
    },
    { resolve: true }
  )
}

/** Open a destination in a known project; keep its current main view if already focused. */
export function openInProject<T>(folderPath: string, open: (folderPath: string) => T | Promise<T>): Promise<T | null> {
  return setActiveProject(folderPath, (path, changed) => {
    if (changed || !getSelectedItem()) selectFolderChat(path)
    return open(path)
  })
}

export async function restoreWorkbench(): Promise<void> {
  hydrateOpenItems()
  await restoreRightPanes()
  const saved = loadLastActiveProject()
  if (saved) {
    await setActiveProject(saved, (path) => selectFolderChat(path, true), { resolve: true })
  }
}

/** Select a chat within an already claimed project. */
export function selectChatView(
  folderPath: string,
  sessionId: string | null,
  options?: { title?: string; seed?: chats.ChatSeed; isChild?: true }
): ChatItemId {
  const item = retainChat(folderPath, sessionId, {
    title: options?.title,
    isChild: options?.isChild,
    reuseDraft: options?.seed === undefined
  })
  return selectChatItem(item, options?.seed)
}

function selectChatItem(item: OpenChatItem, seed?: chats.ChatSeed): ChatItemId {
  const id = item.key
  chats.ensureEntry(
    item,
    {
      onSessionId: (sessionId) => {
        const duplicate = bindChatSession(id, sessionId)
        if (duplicate) chats.releaseEntry(duplicate)
      },
      onTitle: (title) => updateChatItem(id, { title }),
      onChild: () => updateChatItem(id, { isChild: true })
    },
    seed
  )
  selectOpenItem(id)
  return id
}

export async function activateOpenItem(key: string, when = () => true): Promise<boolean> {
  const item = getOpenItem(key)
  if (!item) return false
  return (
    (await setActiveProject(
      item.folderPath,
      () => {
        const current = getOpenItem(key)
        if (!current) return false
        if (current.kind === 'chat') selectChatItem(current)
        else selectOpenItem(current.key)
        return true
      },
      { prepare: () => when() && getOpenItem(key) !== undefined }
    )) === true
  )
}

export function openTerminalView(
  item: TerminalOpenInput,
  options?: { prepare?: (folderPath: string) => Promise<boolean>; onOpen?: (folderPath: string) => void }
): Promise<string | null> {
  return setActiveProject(
    item.folderPath,
    (path) => {
      const { key } = retainTerminal(path, item)
      selectOpenItem(key)
      // Publish the row before launch can report output or an immediate failure.
      options?.onOpen?.(path)
      return key
    },
    { prepare: options?.prepare }
  )
}
