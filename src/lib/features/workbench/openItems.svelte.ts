import { projectActiveChats } from '$lib/features/active-work/projection'
import {
  chatHostKey,
  meaningfulChatTitle,
  newChatItemId,
  type ChatItemId,
  type OpenChatItem
} from '$lib/features/chat/identity'
import { getSavedProjects } from '$lib/features/projects/state.svelte'
import type { ActiveWorkSnapshot } from '$lib/types/backend'
import { serverOf } from '$lib/utils/paths'
import { commitActivation } from './activation.svelte'
import type { MainSurface } from './model'
import { loadOpenItems, saveOpenItems } from './persistence'

let items = $state.raw<readonly OpenChatItem[]>([])
let selection = $state<string | null>(null)
let selectionRevision = $state(0)
let hydrated = false

const freshInstall = { kind: 'fresh-install' } as const
const pickProject = { kind: 'pick-project' } as const
const selectedItem = $derived(items.find(({ key }) => key === selection))
const surface = $derived<MainSurface>(
  selectedItem ?? (selection === 'pick-project' || getSavedProjects().length > 0 ? pickProject : freshInstall)
)

export function hydrateOpenItems(): void {
  if (hydrated) return
  items = loadOpenItems()
  hydrated = true
}

export function getOpenItems(): readonly OpenChatItem[] {
  return items
}

export function getOpenItem(key: string): OpenChatItem | undefined {
  return items.find((item) => item.key === key)
}

export function getSelectedItem(): OpenChatItem | undefined {
  return selectedItem
}

/** The picker hides the project without releasing its focus claim. */
export function getVisibleProjectFolder(): string | null {
  return selectedItem?.folderPath ?? null
}

export function getMainSurface(): MainSurface {
  return surface
}

export function getSelectionRevision(): number {
  return selectionRevision
}

function commitSelection(key: string | null, reactivate = false): void {
  const previous = selection
  selection = key
  selectionRevision += 1
  commitActivation(previous, key, reactivate)
}

export function selectOpenItem(key: string | null): void {
  if (key !== null && key !== 'pick-project' && !getOpenItem(key)) return
  commitSelection(key, key !== null)
}

/** Match a session in its normalized, host-qualified folder. */
export function getOpenChatForSession(folderPath: string, sessionId: string): OpenChatItem | undefined {
  return items.find((item) => item.folderPath === folderPath && item.sessionId === sessionId)
}

function persist(): void {
  saveOpenItems(getOpenItems)
}

function hostKey(item: OpenChatItem): string | null {
  return item.sessionId === null ? null : chatHostKey(item.folderPath, item.sessionId)
}

function newChat(folderPath: string, sessionId: string | null, title?: string): OpenChatItem {
  return {
    kind: 'chat',
    key: newChatItemId(),
    folderPath,
    sessionId,
    title: title ?? (sessionId === null ? 'New Chat' : 'Untitled Chat')
  }
}

function replaceItem(previous: OpenChatItem | undefined, next: OpenChatItem): void {
  items = previous ? items.map((item) => (item === previous ? next : item)) : [...items, next]
}

export function retainChat(
  folderPath: string,
  sessionId: string | null,
  { title, isChild, reuseDraft }: { title?: string; isChild?: boolean; reuseDraft: boolean }
): OpenChatItem {
  hydrateOpenItems()
  const previous =
    sessionId !== null
      ? getOpenChatForSession(folderPath, sessionId)
      : reuseDraft
        ? items.find((item) => item.folderPath === folderPath && item.sessionId === null)
        : undefined
  const item = previous ?? newChat(folderPath, sessionId, meaningfulChatTitle(title))
  const nextTitle = meaningfulChatTitle(item.title) ?? meaningfulChatTitle(title) ?? item.title
  const child = item.isChild || (isChild && sessionId !== null) || undefined
  const next = item.title === nextTitle && item.isChild === child ? item : { ...item, title: nextTitle, isChild: child }
  if (next !== previous) {
    replaceItem(previous, next)
    if (next.sessionId !== null) persist()
  }
  return next
}

export function updateChatItem(
  itemId: ChatItemId,
  patch: { title?: string | null; icon?: string | null; isChild?: true }
): void {
  const item = getOpenItem(itemId)
  if (!item) return
  const title = meaningfulChatTitle(patch.title) ?? item.title
  const icon = patch.icon === undefined ? item.icon : (patch.icon ?? undefined)
  const isChild = patch.isChild ?? item.isChild
  if (item.title === title && item.icon === icon && item.isChild === isChild) return
  replaceItem(item, { ...item, title, icon, isChild })
  if (item.sessionId !== null) persist()
}

/** Keep the draft ID and position when discovery raced the bind. */
export function bindChatSession(itemId: ChatItemId, sessionId: string | null): ChatItemId | undefined {
  const item = getOpenItem(itemId)
  if (!item || item.sessionId === sessionId) return
  const duplicate = sessionId === null ? undefined : getOpenChatForSession(item.folderPath, sessionId)
  const title = meaningfulChatTitle(item.title) ?? meaningfulChatTitle(duplicate?.title) ?? item.title
  const next = {
    ...item,
    sessionId,
    title,
    icon: item.icon ?? duplicate?.icon,
    isChild: item.isChild ?? duplicate?.isChild
  }
  items = items.flatMap((entry) => (entry === duplicate ? [] : [entry === item ? next : entry]))
  if (duplicate && selection === duplicate.key) commitSelection(itemId)
  persist()
  return duplicate?.key
}

/** Host snapshots can rename and re-icon retained chats, but never add one that another client started. */
export function reconcile(server: string | null, snapshot: ActiveWorkSnapshot): void {
  hydrateOpenItems()
  const chats = projectActiveChats(snapshot.chats)
  const next = items.map((item) => {
    if (serverOf(item.folderPath) !== server) return item
    const key = hostKey(item)
    if (key === null) return item
    const chat = chats.get(key)
    if (!chat) return item
    const title = meaningfulChatTitle(chat.title) ?? item.title
    const icon = chat.icon ?? undefined
    return title !== item.title || icon !== item.icon ? { ...item, title, icon } : item
  })

  if (next.some((item, index) => item !== items[index])) {
    items = next
    persist()
  }
}

/** Remove a batch together and return at most one surviving neighbor to activate. */
export function removeOpenItems(matches: (item: OpenChatItem) => boolean): {
  removed: OpenChatItem[]
  selectedRemoved: boolean
  neighborKey: string | undefined
} {
  const index = items.findIndex((item) => item.key === selection)
  const removed: OpenChatItem[] = []
  const remaining: OpenChatItem[] = []
  let nextIndex = 0
  let selectedRemoved = false
  for (const [i, item] of items.entries()) {
    if (!matches(item)) {
      remaining.push(item)
      if (i < index) nextIndex += 1
      continue
    }
    removed.push(item)
    if (i === index) selectedRemoved = true
  }
  if (removed.length > 0) items = remaining
  if (selectedRemoved) commitSelection(null)
  if (removed.some((item) => item.sessionId !== null)) persist()
  const neighborKey = selectedRemoved ? remaining[Math.min(nextIndex, remaining.length - 1)]?.key : undefined
  return { removed, selectedRemoved, neighborKey }
}
