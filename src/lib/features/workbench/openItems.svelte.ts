import { activeTerminalView, projectActiveChats } from '$lib/features/active-work/projection'
import {
  chatHostKey,
  meaningfulChatTitle,
  newChatItemId,
  type ChatItemId,
  type OpenChatItem
} from '$lib/features/chat/identity'
import { getSavedProjects } from '$lib/features/projects/state.svelte'
import type { OpenItem, OpenTerminalItem, TerminalDescriptor } from '$lib/features/sessions/openItem'
import type { TerminalViewPatch } from '$lib/features/terminal/behaviors'
import { terminalItemKey } from '$lib/features/terminal/identity'
import type { ActiveWorkSnapshot } from '$lib/types/backend'
import { normalizeAbsolutePath, serverOf } from '$lib/utils/paths'
import { commitActivation } from './activation.svelte'
import type { MainSurface } from './model'
import { loadOpenItems, saveOpenItems } from './persistence'

let items = $state.raw<readonly OpenItem[]>([])
let selection = $state<string | null>(null)
let selectionRevision = $state(0)
let hydrated = false
const dismissed = new Map<string, string>()
const launching = new Set<string>()
const locallyExited = new Set<string>()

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

export function getOpenItems(): readonly OpenItem[] {
  return items
}

export function getOpenItem(key: string): OpenItem | undefined {
  return items.find((item) => item.key === key)
}

export function getSelectedItem(): OpenItem | undefined {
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
  if (key !== null && key !== 'pick-project') {
    const item = getOpenItem(key)
    if (!item) return
    const scope = hostKey(item)
    if (scope !== null) dismissed.delete(scope)
  }
  commitSelection(key, key !== null)
}

/** Match a session in its normalized, host-qualified folder. */
export function getOpenChatForSession(folderPath: string, sessionId: string): OpenChatItem | undefined {
  return items.find(
    (item): item is OpenChatItem =>
      item.kind === 'chat' && item.folderPath === folderPath && item.sessionId === sessionId
  )
}

function persist(): void {
  saveOpenItems(getOpenItems)
}

function hostKey(item: OpenItem): string | null {
  if (item.kind === 'terminal') return item.key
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

function replaceItem(previous: OpenItem | undefined, next: OpenItem): void {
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
        ? items.find(
            (item): item is OpenChatItem =>
              item.kind === 'chat' && item.folderPath === folderPath && item.sessionId === null
          )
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

export function updateChatItem(itemId: ChatItemId, patch: { title?: string | null; isChild?: true }): void {
  const item = getOpenItem(itemId)
  if (item?.kind !== 'chat') return
  const title = meaningfulChatTitle(patch.title) ?? item.title
  const isChild = patch.isChild ?? item.isChild
  if (item.title === title && item.isChild === isChild) return
  replaceItem(item, { ...item, title, isChild })
  if (item.sessionId !== null) persist()
}

/** Keep the draft ID and position when discovery raced the bind. */
export function bindChatSession(itemId: ChatItemId, sessionId: string | null): ChatItemId | undefined {
  const item = getOpenItem(itemId)
  if (item?.kind !== 'chat' || item.sessionId === sessionId) return
  const oldKey = hostKey(item)
  if (oldKey !== null) dismissed.set(oldKey, item.folderPath)
  if (sessionId !== null) dismissed.delete(chatHostKey(item.folderPath, sessionId))
  const duplicate = sessionId === null ? undefined : getOpenChatForSession(item.folderPath, sessionId)
  const title = meaningfulChatTitle(item.title) ?? meaningfulChatTitle(duplicate?.title) ?? item.title
  const next = { ...item, sessionId, title, isChild: item.isChild ?? duplicate?.isChild }
  items = items.flatMap((entry) => (entry === duplicate ? [] : [entry === item ? next : entry]))
  if (duplicate && selection === duplicate.key) commitSelection(itemId)
  persist()
  return duplicate?.key
}

export type TerminalOpenInput = Pick<TerminalDescriptor, 'runId' | 'folderPath' | 'terminalKind' | 'label'> &
  Partial<Pick<TerminalDescriptor, 'preset' | 'taskId' | 'status' | 'exitCode'>>

export function retainTerminal(folderPath: string, input: TerminalOpenInput): OpenTerminalItem {
  hydrateOpenItems()
  const key = terminalItemKey(folderPath, input.runId)
  const existing = getOpenItem(key)
  if (existing?.kind === 'terminal') return existing
  const item: OpenTerminalItem = {
    ...input,
    kind: 'terminal',
    key,
    folderPath,
    preset: input.preset ?? null,
    taskId: input.taskId ?? null,
    status: input.status ?? 'running',
    exitCode: input.exitCode ?? null
  }
  replaceItem(undefined, item)
  return item
}

export function updateTerminalItem(folderPath: string, runId: string, patch: TerminalViewPatch): void {
  const key = terminalItemKey(folderPath, runId)
  const item = getOpenItem(key)
  if (item?.kind !== 'terminal') return
  if ('label' in patch) {
    if (item.label !== patch.label) replaceItem(item, { ...item, label: patch.label })
    return
  }
  const { status } = patch
  if (status === 'exited') locallyExited.add(key)
  else if (status === 'running') locallyExited.delete(key)
  const exitCode = status === 'exited' ? (patch.exitCode ?? item.exitCode) : null
  if (item.status !== status || item.exitCode !== exitCode) {
    replaceItem(item, { ...item, status, exitCode })
  }
}

/** Protect an optimistic start from a listing taken before the host registered the run. */
export function beginTerminalLaunch(folderPath: string, runId: string): () => void {
  const key = terminalItemKey(folderPath, runId)
  const item = getOpenItem(key)
  launching.add(key)
  locallyExited.delete(key)
  if (item?.kind === 'terminal' && item.status !== 'running') {
    replaceItem(item, { ...item, status: 'running', exitCode: null })
  }
  return () => launching.delete(key)
}

/** Apply one successful host listing; an unreachable authority says nothing about absence. */
export function reconcile(server: string | null, snapshot: ActiveWorkSnapshot): void {
  hydrateOpenItems()
  const responds = (folderPath: string) => serverOf(folderPath) === server
  const terminals = new Map(
    snapshot.terminals.map((row) => [terminalItemKey(row.folderPath, row.runId), activeTerminalView(row)])
  )
  const chats = projectActiveChats(snapshot.chats)
  for (const [key, folderPath] of dismissed) {
    if (responds(folderPath) && !terminals.has(key) && !chats.has(key)) dismissed.delete(key)
  }

  let chatChanged = false
  const seen = new Set<string>()
  const next = items.map((item): OpenItem => {
    if (!responds(item.folderPath)) return item
    const key = hostKey(item)
    if (key === null) return item
    seen.add(key)
    if (item.kind === 'chat') {
      const title = meaningfulChatTitle(chats.get(key)?.title)
      if (!title || title === item.title) return item
      chatChanged = true
      return { ...item, title }
    }

    const terminal = terminals.get(key)
    if (!terminal) {
      locallyExited.delete(key)
      return item.status === 'running' && !launching.has(key) ? { ...item, status: 'unknown' } : item
    }
    if (locallyExited.has(key) || item.status === 'failed') return item
    const preset = terminal.preset ?? item.preset
    const taskId = terminal.taskId ?? item.taskId
    if (item.status === 'running' && preset === item.preset && taskId === item.taskId) return item
    return { ...item, preset, taskId, status: 'running', exitCode: null }
  })

  for (const [key, terminal] of terminals) {
    if (seen.has(key) || dismissed.has(key)) continue
    next.push({ ...terminal, key, folderPath: normalizeAbsolutePath(terminal.folderPath) })
  }
  for (const [key, chat] of chats) {
    if (chat.summary.tone === 'idle' || seen.has(key) || dismissed.has(key)) continue
    next.push(newChat(normalizeAbsolutePath(chat.folderPath), chat.sessionId, meaningfulChatTitle(chat.title)))
    chatChanged = true
  }

  if (next.length !== items.length || next.some((item, index) => item !== items[index])) items = next
  if (chatChanged) persist()
}

/** Remove a batch together and return at most one surviving neighbor to activate. */
export function removeOpenItems(matches: (item: OpenItem) => boolean): {
  removed: OpenItem[]
  selectedRemoved: boolean
  neighborKey: string | undefined
} {
  const index = items.findIndex((item) => item.key === selection)
  const removed: OpenItem[] = []
  const remaining: OpenItem[] = []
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
    const key = hostKey(item)
    if (key !== null && (item.kind === 'chat' || item.status !== 'failed')) dismissed.set(key, item.folderPath)
    locallyExited.delete(item.key)
    launching.delete(item.key)
  }
  if (removed.length > 0) items = remaining
  if (selectedRemoved) commitSelection(null)
  if (removed.some((item) => item.kind === 'chat' && item.sessionId !== null)) persist()
  const neighborKey = selectedRemoved ? remaining[Math.min(nextIndex, remaining.length - 1)]?.key : undefined
  return { removed, selectedRemoved, neighborKey }
}
