// Chat selection and folder claims are serialized together. Switching views never stops live work.
import { backend } from '$lib/api/backend'
import { outcomeUnknown } from '$lib/api/client.protocol'
import { hasContent } from '$lib/features/chat/parts/parts'
import { relocateDraftParts } from '$lib/features/chat/elements/prompt-input/attachments'
import * as chats from '$lib/features/chat/registry'
import { confirmAsync } from '$lib/features/confirm/service.svelte'
import { isMachineConnected, isSpaceFolder, machineInventory, machineName } from '$lib/features/machines/state.svelte'
import { notify } from '$lib/features/notifications/state.svelte'
import type { ChatPart } from '$lib/types/backend'
import { getErrorMessage, isFolderMissing, isHostUnavailable, logClientError } from '$lib/utils/client-error'
import { hostOf, splitLocation } from '$lib/utils/location'
import { normalizeAbsolutePath } from '$lib/utils/paths'
import { focusFolder, type FocusOptions } from './focus.svelte'
import type { ChatItemId, OpenChatItem } from '$lib/features/chat/identity'
import {
  bindChatSession,
  getDraft,
  getOpenItems,
  getRecoverableSeed,
  getSelectedItem,
  getSelectionRevision,
  removeOpenItems,
  requestComposerFocus,
  retainChat,
  retainDraft,
  retainSeed,
  selectOpenItem,
  updateChatItem
} from './openItems.svelte'
import { forgetLastChat, loadLastChat } from './persistence'
import { closeChatTabs, getPaneLayout, restoreRightPanes, setPaneLayout } from './rightPane.svelte'

export function getSelectedChatEntry(): chats.ChatRegistryEntry | null {
  const item = getSelectedItem()
  return item ? (chats.getEntry(item.key) ?? null) : null
}

function ensureChatItem(item: OpenChatItem): chats.ChatRegistryEntry {
  const id = item.key
  return chats.ensureEntry(item, {
    onSessionId: (sessionId) => bindChatSession(id, sessionId),
    onInfo: (title, icon) => updateChatItem(id, { title, icon }),
    onChild: () => updateChatItem(id, { isChild: true }),
    onMissing: () => {
      // The service retires an unsent draft's session; start a new one in place so its text and folder survive.
      const controller = chats.getController(id)
      if (getDraft()?.key === id || getRecoverableSeed(id)) {
        void controller?.recreateSession()
        return
      }
      if (controller?.hasUnsentWork) return
      const folderPath = controller?.folderPath
      const sessionId = controller?.sessionId
      if (folderPath && sessionId) {
        forgetLastChat(
          (chat) => chat.folderPath === folderPath && (chat.sessionId === sessionId || chat.rootSessionId === sessionId)
        )
        closeChatTabs(folderPath, sessionId)
      }
      void closeChatViews((entry) => entry.key === id).then((selected) => {
        if (selected) notify.info('Chat not found', 'The previous axo session no longer exists.')
      })
    }
  })
}

function selectChatItem(item: OpenChatItem): ChatItemId {
  ensureChatItem(item)
  selectOpenItem(item.key)
  if (getPaneLayout(item.folderPath) === 'tabs') setPaneLayout('split', item.folderPath)
  return item.key
}

export function openChat(
  target: { folderPath: string; sessionId: string; title?: string; isChild?: true; rootSessionId?: string },
  errorTitle?: string
): Promise<ChatItemId | null> {
  return focusFolder(target.folderPath, (path) => selectChatItem(retainChat(path, target.sessionId, target)), {
    errorTitle,
    // The chat's journal outlives its folder: it opens read-only, with nothing to claim.
    unclaimed: isFolderMissing
  })
}

export function openSeededChat(folderPath: string, parts: ChatPart[], label = 'Plan'): Promise<ChatItemId | null> {
  // Accept before claiming the folder: even a refused claim must leave the saved plan recoverable.
  const item = retainSeed(normalizeAbsolutePath(folderPath), label)
  ensureChatItem(item).controller.offerSeed(parts)
  return recoverSeed(item.key)
}

export function recoverSeed(id: ChatItemId): Promise<ChatItemId | null> {
  const item = getRecoverableSeed(id)
  if (!item) return Promise.resolve(null)
  return focusFolder(
    item.folderPath,
    () => {
      selectChatItem(item)
      const controller = chats.getController(id)!
      // A new surface attaches on mount, but a previously failed attachment needs an explicit retry.
      if (controller.connection === 'closed') void controller.attach().catch(() => {})
      requestComposerFocus(item.key)
      return id
    },
    { when: () => !!getRecoverableSeed(id) }
  )
}

/** Close the matching chat views; when the selected one closes, fall back to a new chat. Resolves whether it did. */
export async function closeChatViews(
  matches: (item: OpenChatItem) => boolean,
  options?: { fallback?: boolean }
): Promise<boolean> {
  if (!removeOpenItems(matches)) return false
  if (options?.fallback !== false) await newChat()
  return true
}

function unavailable(host: string | null): boolean {
  // An inventory that has not loaded yet says nothing about reachability.
  return host !== null && machineInventory() !== null && !isMachineConnected(host)
}

function lostRoute(error: unknown, host: string | null): boolean {
  // Peer loss rejects pending RPCs before a hostUnavailable response can arrive. A refusal
  // is still a refusal even if that peer also disconnected before we handled it.
  return isHostUnavailable(error, host) || (outcomeUnknown(error) && unavailable(host))
}

async function recordProjectOpened(path: string): Promise<void> {
  if (isSpaceFolder(path)) return
  try {
    await backend.projects.opened(path)
  } catch (error) {
    logClientError('project open not recorded', { path, error })
  }
}

/** Start a new chat in Space (or keep an existing draft). */
export async function newChat(): Promise<ChatItemId | null> {
  const draft = getDraft()
  const host = hostOf(draft?.folderPath)
  const revision = getSelectionRevision()
  const when = () => getSelectionRevision() === revision && getDraft()?.key === draft?.key
  try {
    if (draft && !unavailable(host)) {
      let offline = false
      const id = await focusWithDraft(draft.folderPath, selectedId, {
        resolve: true,
        when,
        onError: (error) => (offline = lostRoute(error, host))
      })
      if (!offline || !when()) return id
    }
    return await focusWithDraft(null, selectedId, { resolve: true, when })
  } catch (error) {
    notify.error('Could not start chat', getErrorMessage(error))
    return null
  }
}

const BACKGROUND_MODE_PREFIX = '/axome:background '
const BACKGROUND_MODE_RE = /^\/axome:background(?:\s|$)/

/** Open a Space chat pre-seeded with the hidden custom-background creator mode. */
export async function startBackgroundCreatorChat(): Promise<ChatItemId | null> {
  const seed: ChatPart[] = [{ type: 'text', text: BACKGROUND_MODE_PREFIX }]
  const draft = getDraft()
  const controller = draft ? chats.getController(draft.key) : undefined
  try {
    const space = await backend.chats.home(null)
    const existing = getOpenItems().find((item) => {
      if (item.folderPath !== space) return false
      const itemController = chats.getController(item.key)
      if (itemController?.hasJournal) return false
      const first = itemController?.draft[0]
      return first?.type === 'text' && BACKGROUND_MODE_RE.test(first.text)
    })
    if (existing) {
      return await focusFolder(
        space,
        () => {
          const id = selectChatItem(existing)
          const existingController = chats.getController(id)
          if (existingController?.connection === 'closed') void existingController.attach().catch(() => {})
          requestComposerFocus(id)
          return id
        },
        { resolve: true }
      )
    }
    if (!draft || !controller?.hasUnsentWork) {
      return await focusWithDraft(space, selectedId, {
        resolve: true,
        seed,
        offlineHome: false,
        recordProject: false
      })
    }
    return await focusFolder(
      space,
      (path) => {
        const id = selectChatItem(retainSeed(path, 'Background'))
        chats.getController(id)!.draft = seed
        requestComposerFocus(id)
        return id
      },
      { resolve: true }
    )
  } catch (error) {
    notify.error('Could not start background chat', getErrorMessage(error))
    return null
  }
}

function selectedId(): ChatItemId {
  return getSelectedItem()!.key
}

export type DraftOrigin = { key: ChatItemId; revision: number }

/** Open a project folder on its empty new-chat stage; only clicking a chat opens a saved chat. */
export function openFolder(
  folderPath: string,
  options?: { seed?: ChatPart[]; origin?: DraftOrigin }
): Promise<ChatItemId | null> {
  const origin = options?.origin
  return focusWithDraft(folderPath, selectedId, {
    resolve: true,
    seed: options?.seed,
    when: () =>
      !origin ||
      (getSelectionRevision() === origin.revision &&
        getSelectedItem()?.key === origin.key &&
        getDraft()?.key === origin.key)
  })
}

type SplitOptions = FocusOptions & { prepare?: (path: string) => Promise<boolean>; expandTabs?: boolean }

/** Open a tab in a folder, keeping a chat in that folder and optionally expanding tabs to fill the workspace. */
export async function openInFolder<T>(
  folderPath: string,
  open: (folderPath: string) => T | Promise<T>,
  options?: SplitOptions
): Promise<T | null> {
  const { expandTabs, ...rest } = options ?? {}
  return focusWithDraft(
    folderPath,
    async (path) => {
      const result = await open(path)
      if (expandTabs) setPaneLayout('tabs', path)
      return result
    },
    { ...rest, split: true }
  )
}

function confirmMove(host: string | null, path: string, incompatible: string[], offlineHome: boolean) {
  const reason = offlineHome ? `${machineName(host)} is unavailable. Move the draft to local Space?\n\n` : ''
  const removal = incompatible.length
    ? `Moving to ${machineName(hostOf(path))}:${splitLocation(path).path} removes these references:\n${incompatible.join('\n')}`
    : ''
  return confirmAsync({
    title: 'Move Draft',
    message: reason + removal,
    confirmLabel: incompatible.length ? 'Remove and Move' : 'Move to Space'
  })
}

/** Fence sends through Space lookup, queueing and claim. Only the queue commits a prepared move. */
async function focusWithDraft<T>(
  folderPath: string | null,
  open: (folderPath: string) => T | Promise<T>,
  options: SplitOptions & { split?: boolean; seed?: ChatPart[]; offlineHome?: boolean; recordProject?: boolean }
): Promise<T | null> {
  const initial = getDraft()
  const held = initial && chats.getController(initial.key)
  let release = held?.holdDraftMove()

  async function prepare(path: string) {
    const revision = getSelectionRevision()
    const current = () => revision === getSelectionRevision() && (options.when?.() ?? true)
    const keep = options.split && getSelectedItem()?.folderPath === path
    const draft = getDraft()
    const controller = draft && chats.getController(draft.key)
    if (!keep && draft?.key === initial?.key && controller !== held) return null
    const valid = () =>
      current() && getDraft()?.key === draft?.key && (!draft || chats.getController(draft.key) === controller)
    if (keep || !draft || draft.folderPath === path) {
      if (options.prepare && !(await options.prepare(path))) return null
      return keep ? current : () => valid() && selectDraft(path, [], options.seed)
    }
    if (!controller) return null
    if (controller !== held) {
      // A preceding focus installed another draft while this request waited.
      release?.()
      release = controller.holdDraftMove()
    }
    const host = hostOf(draft.folderPath)
    const offlineHome = options.offlineHome ?? folderPath === null
    const preview = () => relocateDraftParts(controller.draft, draft.folderPath, path)
    const { incompatible } = preview()
    // Keep later text edits but never remove a reference that wasn't in the prompt.
    const approved = (latest = preview().incompatible) =>
      valid() && latest.length === incompatible.length && latest.every((name, i) => name === incompatible[i])
    try {
      controller.assertMovableDraft()
      if (incompatible.length || offlineHome) {
        if (!(await confirmMove(host, path, incompatible, offlineHome)) || !approved()) return null
      }
      if (options.prepare && (!(await options.prepare(path)) || !approved())) return null
      if (!offlineHome && !unavailable(host)) {
        try {
          await controller.closeDraft(approved)
        } catch (error) {
          if (!lostRoute(error, host)) throw error
        }
      }
      controller.assertMovableDraft()
    } catch (error) {
      notify.error('Could not move draft', getErrorMessage(error))
      return null
    }

    return () => {
      const { parts, incompatible } = preview()
      if (!approved(incompatible)) return false
      removeOpenItems((item) => item.key === draft.key)
      return selectDraft(path, parts, options.seed)
    }
  }

  try {
    return await focusFolder(
      folderPath ?? (await backend.chats.home(null)),
      (path) => {
        if (options.recordProject ?? folderPath !== null) recordProjectOpened(path)
        return open(path)
      },
      { ...options, prepare }
    )
  } finally {
    release?.()
  }
}

function selectDraft(path: string, parts: ChatPart[], seed: ChatPart[] = []): boolean {
  const id = selectChatItem(retainDraft(path))
  const controller = chats.getController(id)!
  if (parts.length || seed.length) {
    controller.draft = hasContent(controller.draft) ? [...controller.draft, ...parts, ...seed] : [...parts, ...seed]
  }
  if (controller.connection === 'closed') void controller.attach().catch(() => {})
  requestComposerFocus(id)
  return true
}

async function restoreLastChat(): Promise<void> {
  const saved = loadLastChat()
  if (!saved || !(await openChat({ ...saved, isChild: saved.rootSessionId ? true : undefined }))) await newChat()
}

export async function restoreWorkbench(): Promise<void> {
  restoreRightPanes()
  await restoreLastChat()
}
