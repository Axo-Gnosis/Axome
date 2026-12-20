// Chat selection and folder claims are serialized together. Switching views never stops live work.
import { backend } from '$lib/api/backend'
import * as chats from '$lib/features/chat/registry'
import { notify } from '$lib/features/notifications/state.svelte'
import type { ChatPart } from '$lib/types/backend'
import { showCopyChatDialog } from '$lib/features/sessions/copy.svelte'
import { getErrorMessage, isFolderMissing } from '$lib/utils/client-error'
import { splitLocation } from '$lib/utils/location'
import { focusFolder } from './focus.svelte'
import type { ChatItemId, OpenChatItem } from '$lib/features/chat/identity'
import {
  bindChatSession,
  getDraft,
  getSelectedFolder,
  getSelectedItem,
  removeOpenItems,
  retainChat,
  retainDraft,
  selectOpenItem,
  updateChatItem
} from './openItems.svelte'
import { forgetLastChat, loadLastChat } from './persistence'
import { restoreRightPanes } from './rightPane.svelte'

export function getSelectedChatEntry(): chats.ChatRegistryEntry | null {
  const item = getSelectedItem()
  return item ? (chats.getEntry(item.key) ?? null) : null
}

function selectChatItem(item: OpenChatItem): ChatItemId {
  const id = item.key
  chats.ensureEntry(item, {
    onSessionId: (sessionId) => bindChatSession(id, sessionId),
    onInfo: (title, icon) => updateChatItem(id, { title, icon }),
    onChild: () => updateChatItem(id, { isChild: true }),
    // Unlike onMissing the view stays: the chat still exists, only its folder is gone.
    onFolderMissing: () => {
      const controller = chats.getController(id)
      if (controller?.sessionId)
        offerChatElsewhere({ folderPath: controller.folderPath, sessionId: controller.sessionId })
    },
    onMissing: () => {
      // The service retires an unsent draft's session; start a new one in place so its text and folder survive.
      if (getDraft()?.key === id) {
        void chats.getController(id)?.recreateSession()
        return
      }
      const controller = chats.getController(id)
      const folderPath = controller?.folderPath
      const sessionId = controller?.sessionId
      if (sessionId) {
        forgetLastChat(
          (chat) => chat.folderPath === folderPath && (chat.sessionId === sessionId || chat.rootSessionId === sessionId)
        )
      }
      void closeChatViews((entry) => entry.key === id).then((selected) => {
        if (selected) notify.info('Chat not found', 'The previous axo session no longer exists.')
      })
    }
  })
  selectOpenItem(id)
  return id
}

/** The chat's journal outlives its folder: offer to copy it somewhere that exists. */
export function offerChatElsewhere(source: { folderPath: string; sessionId: string }): void {
  const { folderPath, sessionId } = source
  forgetLastChat((chat) => chat.folderPath === folderPath && chat.sessionId === sessionId)
  notify.warning('Chat folder is gone', `${splitLocation(folderPath).path} no longer exists.`, {
    actions: [
      { label: 'Continue elsewhere', run: () => showCopyChatDialog(source, 'continue') },
      { label: 'Fork elsewhere', run: () => showCopyChatDialog(source, 'fork') }
    ]
  })
}

export function openChat(
  target: { folderPath: string; sessionId: string; title?: string; isChild?: true; rootSessionId?: string },
  errorTitle?: string
): Promise<ChatItemId | null> {
  return focusFolder(target.folderPath, (path) => selectChatItem(retainChat(path, target.sessionId, target)), {
    errorTitle,
    onError: (error) => {
      if (!isFolderMissing(error)) return false
      offerChatElsewhere(target)
      return true
    }
  })
}

export function openSeededChat(folderPath: string, parts: ChatPart[]): Promise<ChatItemId | null> {
  return focusFolder(folderPath, (path) => {
    const id = selectChatItem(retainChat(path, null))
    chats.getController(id)!.offerSeed(parts)
    return id
  })
}

/** Close the matching chat views; when the selected one closes, fall back to a new chat. Resolves whether it did. */
export async function closeChatViews(matches: (item: OpenChatItem) => boolean): Promise<boolean> {
  if (!removeOpenItems(matches)) return false
  await newChat()
  return true
}

export async function newChat(): Promise<ChatItemId | null> {
  try {
    return await openDraftAt(getDraft()?.folderPath ?? (await backend.chats.home(null)))
  } catch (error) {
    notify.error('Could not start chat', getErrorMessage(error))
    return null
  }
}

/** Close only the unwritten session, after the destination has been claimed but before publishing focus. */
async function prepareDraft(path: string): Promise<boolean> {
  const draft = getDraft()
  if (!draft || draft.folderPath === path) return true
  try {
    await chats.getController(draft.key)?.closeDraft()
    return true
  } catch (error) {
    notify.error('Could not move draft', getErrorMessage(error))
    return false
  }
}

function selectDraft(path: string, seed: ChatPart[] = []): ChatItemId {
  const draft = getDraft()
  const parts = draft && chats.getController(draft.key)?.draft
  if (draft && draft.folderPath !== path) removeOpenItems((item) => item.key === draft.key)
  const id = selectChatItem(retainDraft(path))
  if (parts?.length || seed.length) chats.getController(id)!.draft = [...(parts ?? []), ...seed]
  return id
}

// Fence the old composer before queuing focus, including folder resolution and claim.
async function focusWithDraft<T>(...args: Parameters<typeof focusFolder<T>>): Promise<T | null> {
  const draft = getDraft()
  const release = draft && draft.folderPath !== args[0] ? chats.getController(draft.key)?.holdDraftMove() : undefined
  try {
    return await focusFolder(...args)
  } finally {
    release?.()
  }
}

export function openDraftAt(folderPath: string, seed?: ChatPart[]): Promise<ChatItemId | null> {
  return focusWithDraft(folderPath, (path) => selectDraft(path, seed), { resolve: true, prepare: prepareDraft })
}

/** Keep the current chat when opening a split in its folder. */
export function openInFolder<T>(
  folderPath: string,
  open: (folderPath: string) => T | Promise<T>,
  options?: Parameters<typeof focusFolder<T>>[2]
): Promise<T | null> {
  return focusWithDraft(
    folderPath,
    (path) => {
      if (getSelectedFolder() !== path) selectDraft(path)
      return open(path)
    },
    {
      ...options,
      prepare: async (path) => {
        if (options?.prepare && !(await options.prepare(path))) return false
        return getSelectedFolder() === path || prepareDraft(path)
      }
    }
  )
}

export async function restoreWorkbench(): Promise<void> {
  restoreRightPanes()
  const saved = loadLastChat()
  if (!saved || !(await openChat({ ...saved, isChild: saved.rootSessionId ? true : undefined }))) await newChat()
}
