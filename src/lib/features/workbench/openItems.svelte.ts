import { projectActiveChats } from '$lib/features/active-work/projection'
import {
  chatHostKey,
  meaningfulChatTitle,
  newChatItemId,
  type ChatItemId,
  type OpenChatItem
} from '$lib/features/chat/identity'
import * as chats from '$lib/features/chat/registry'
import type { ActiveWorkSnapshot } from '$lib/types/backend'
import { hostOf } from '$lib/utils/location'
import { commitActivation } from './activation.svelte'

const MAX_VIEWS = 8
// Most recently selected first. A seeded chat also starts without a session, but never owns the draft.
let items = $state.raw<readonly OpenChatItem[]>([])
let seedNumber = 0
let draftKey = $state<ChatItemId | null>(null)
let selection = $state<ChatItemId | null>(null)
let selectionRevision = $state(0)
let composerFocusSeq = 0
let composerFocusRequest = $state.raw<{ key: ChatItemId; seq: number } | null>(null)

export function getOpenItems(): readonly OpenChatItem[] {
  return items
}

function getOpenItem(key: string): OpenChatItem | undefined {
  return items.find((item) => item.key === key)
}

export function getSelectedItem(): OpenChatItem | undefined {
  return selection ? getOpenItem(selection) : undefined
}

export function isChatSelected(folderPath: string, sessionId: string): boolean {
  const item = getSelectedItem()
  return item?.folderPath === folderPath && (item.sessionId === sessionId || item.rootSessionId === sessionId)
}

export function getDraft(): OpenChatItem | undefined {
  if (!draftKey || chats.getController(draftKey)?.hasJournal) return undefined
  return getOpenItem(draftKey)
}

// Session creation precedes delivery. Only a first turn makes the chat recoverable from history.
type SeedItem = OpenChatItem & { seedLabel: string }

function isRecoverableSeed(item: OpenChatItem): item is SeedItem {
  return !!item.seedLabel && !chats.getController(item.key)?.hasJournal
}

export function getRecoverableSeeds(): SeedItem[] {
  return items.filter(isRecoverableSeed)
}

export function getRecoverableSeed(key: ChatItemId): SeedItem | undefined {
  const item = getOpenItem(key)
  return item && isRecoverableSeed(item) ? item : undefined
}

export function getSelectionRevision(): number {
  return selectionRevision
}

export function requestComposerFocus(key: ChatItemId): void {
  composerFocusRequest = { key, seq: ++composerFocusSeq }
}

export function getComposerFocusRequest(): { key: ChatItemId; seq: number } | null {
  return composerFocusRequest
}

export function clearComposerFocusRequest(seq: number): void {
  if (composerFocusRequest?.seq === seq) composerFocusRequest = null
}

function commitSelection(key: ChatItemId | null): void {
  const previous = selection
  selection = key
  selectionRevision++
  if (composerFocusRequest && composerFocusRequest.key !== key) composerFocusRequest = null
  commitActivation(previous, key, key !== null)
}

export function selectOpenItem(key: ChatItemId): void {
  const current = getOpenItem(key)
  if (!current) return
  if (items[0] !== current) items = [current, ...items.filter((item) => item !== current)]
  commitSelection(key)
  // Releasing a view drops its unsent work, so the cache stays past the cap rather than evict one that has any.
  while (items.length > MAX_VIEWS) {
    const oldest = items.findLast((item) => item !== current && canEvict(item))
    if (!oldest) break
    removeOpenItems((item) => item === oldest)
  }
}

function canEvict(item: OpenChatItem): boolean {
  const controller = chats.getController(item.key)
  if ((draftKey === item.key || item.seedLabel) && !controller?.hasJournal) return false
  return !controller?.hasUnsentWork
}

export function getOpenChatForSession(folderPath: string, sessionId: string): OpenChatItem | undefined {
  return items.find((item) => item.folderPath === folderPath && item.sessionId === sessionId)
}

export function retainDraft(folderPath: string): OpenChatItem {
  const draft = getDraft() ?? retainChat(folderPath, null)
  draftKey = draft.key
  return draft
}

export function retainSeed(folderPath: string, label: string): OpenChatItem {
  return retainChat(folderPath, null, { seedLabel: `#${++seedNumber} ${label}` })
}

export function retainChat(
  folderPath: string,
  sessionId: string | null,
  options: { title?: string; isChild?: true; rootSessionId?: string; seedLabel?: string } = {}
): OpenChatItem {
  const previous = sessionId === null ? undefined : getOpenChatForSession(folderPath, sessionId)
  if (previous) {
    updateChatItem(previous.key, { ...options, title: meaningfulChatTitle(previous.title) ?? options.title })
    return getOpenItem(previous.key)!
  }
  const item: OpenChatItem = {
    kind: 'chat',
    key: newChatItemId(),
    folderPath,
    sessionId,
    title: meaningfulChatTitle(options.title) ?? (sessionId === null ? 'New Chat' : 'Untitled Chat'),
    seedLabel: options.seedLabel,
    isChild: options.isChild,
    rootSessionId: options.rootSessionId
  }
  items = [item, ...items]
  return item
}

export function updateChatItem(
  itemId: ChatItemId,
  patch: { title?: string | null; icon?: string | null; isChild?: true; rootSessionId?: string }
): void {
  const item = getOpenItem(itemId)
  if (!item) return
  const title = meaningfulChatTitle(patch.title) ?? item.title
  const icon = patch.icon === undefined ? item.icon : (patch.icon ?? undefined)
  const isChild = patch.isChild ?? item.isChild
  const rootSessionId = patch.rootSessionId ?? item.rootSessionId
  if (item.title === title && item.icon === icon && item.isChild === isChild && item.rootSessionId === rootSessionId)
    return
  items = items.map((entry) => (entry === item ? { ...item, title, icon, isChild, rootSessionId } : entry))
}

/** Keep the draft ID when discovery raced the bind. */
export function bindChatSession(itemId: ChatItemId, sessionId: string): void {
  const item = getOpenItem(itemId)
  if (!item || item.sessionId === sessionId) return
  const duplicate = getOpenChatForSession(item.folderPath, sessionId)
  const title = meaningfulChatTitle(item.title) ?? meaningfulChatTitle(duplicate?.title) ?? item.title
  const next = { ...item, sessionId, title, icon: item.icon ?? duplicate?.icon }
  items = items.map((entry) => (entry === item ? next : entry))
  if (duplicate && canEvict(duplicate)) {
    if (selection === duplicate.key) selectOpenItem(itemId)
    removeOpenItems((entry) => entry === duplicate)
  }
}

/** Host snapshots can rename and re-icon retained chats, but never add one that another client started. */
export function reconcile(host: string | null, snapshot: ActiveWorkSnapshot): void {
  const active = projectActiveChats(snapshot.chats)
  for (const item of items) {
    if (hostOf(item.folderPath) !== host || !item.sessionId) continue
    const chat = active.get(chatHostKey(item.folderPath, item.sessionId))
    if (chat) updateChatItem(item.key, chat)
  }
}

/** Detach local views only. The host keeps their work running. */
export function removeOpenItems(matches: (item: OpenChatItem) => boolean): boolean {
  const removed = items.filter(matches)
  if (!removed.length) return false
  const selectedRemoved = removed.some((item) => item.key === selection)
  items = items.filter((item) => !removed.includes(item))
  if (selectedRemoved) commitSelection(null)
  const focusKey = composerFocusRequest?.key
  if (focusKey && removed.some((item) => item.key === focusKey)) composerFocusRequest = null
  if (removed.some((item) => item.key === draftKey)) draftKey = null
  for (const { key } of removed) chats.releaseEntry(key)
  return selectedRemoved
}
