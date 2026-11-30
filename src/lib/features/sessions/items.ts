// Unified session rows for indexed history, host activity and retained work.

import type { StatusTone } from '$lib/components/ui/status-dot'
import { activeTerminalView, type ActiveChat } from '$lib/features/active-work/projection'
import { formatClock, formatCount } from '$lib/features/chat/format'
import { chatHostKey, meaningfulChatTitle, type OpenChatItem } from '$lib/features/chat/identity'
import { terminalItemKey } from '$lib/features/terminal/identity'
import type { ActiveTerminalItem, IndexedSession } from '$lib/types/backend'
import { normalizeAbsolutePath } from '$lib/utils/paths'
import type { ChatSessionTarget, OpenItem, OpenTerminalItem, SessionTarget, TerminalDescriptor } from './openItem'

export interface ActiveStatusDisplay {
  tone: StatusTone
  label: string
  detail: string | null
}

export type SessionItemKind = SessionTarget['kind']

export interface SessionItem {
  key: string
  target: SessionTarget
  sourceLabel: string
  title: string
  activeChat: ActiveChat | null
  indexed: IndexedSession | null
  isActive: boolean
  isArchived: boolean
  tone: StatusTone
  activeStatus: ActiveStatusDisplay | null
  model: string | null
  messageCount: number | null
  lastMessage: { role: 'user' | 'agent'; text: string } | null
  updatedAt: string | null
  updatedMs: number
}

export interface SessionWork {
  activeChats: readonly ActiveChat[]
  activeTerminals: readonly ActiveTerminalItem[]
  openItems: readonly OpenItem[]
}

interface BuildSessionItemsInput extends SessionWork {
  folderPath: string
  indexed: readonly IndexedSession[]
}

export const EMPTY_INDEX: readonly IndexedSession[] = []
const EMPTY_WORK: SessionWork = { activeChats: [], activeTerminals: [], openItems: [] }
const indexLookups = new WeakMap<readonly IndexedSession[], Map<string, IndexedSession>>()

export function findIndexedSession(indexed: readonly IndexedSession[], sessionId: string): IndexedSession | null {
  let lookup = indexLookups.get(indexed)
  if (!lookup) {
    lookup = new Map(indexed.map((session) => [session.sessionId, session]))
    indexLookups.set(indexed, lookup)
  }
  return lookup.get(sessionId) ?? null
}

export function indexSessionWork({ activeChats, activeTerminals, openItems }: SessionWork) {
  const folderOf = ({ folderPath }: { folderPath: string }) => normalizeAbsolutePath(folderPath)
  const chats = Map.groupBy(activeChats, folderOf)
  const terminals = Map.groupBy(activeTerminals, folderOf)
  const retained = Map.groupBy(openItems, folderOf)
  return {
    liveFolders: new Set([...chats.keys(), ...terminals.keys()]),
    openFolders: new Set(retained.keys()),
    forFolder(folder: string): SessionWork {
      return {
        activeChats: chats.get(folder) ?? EMPTY_WORK.activeChats,
        activeTerminals: terminals.get(folder) ?? EMPTY_WORK.activeTerminals,
        openItems: retained.get(folder) ?? EMPTY_WORK.openItems
      }
    }
  }
}

/** Keep row identity and avoid rebuilding histories when an unrelated folder's index changes. */
export function createSessionItemProjection() {
  const cached = new Map<string, { input: BuildSessionItemsInput; rows: SessionItem[] }>()
  return {
    get(folderPath: string, work: SessionWork, indexed: readonly IndexedSession[]): SessionItem[] {
      const previous = cached.get(folderPath)
      if (
        previous &&
        previous.input.activeChats === work.activeChats &&
        previous.input.activeTerminals === work.activeTerminals &&
        previous.input.openItems === work.openItems &&
        previous.input.indexed === indexed
      )
        return previous.rows
      const input = { folderPath, ...work, indexed }
      const rows = buildSessionItems(input)
      cached.set(folderPath, { input, rows })
      return rows
    },
    retain(folders: ReadonlySet<string>) {
      for (const key of cached.keys()) if (!folders.has(key)) cached.delete(key)
    }
  }
}

interface CalendarBoundaries {
  startOfToday: number
  startOfYesterday: number
  startOfWeek: number
  startOfMonth: number
}

function parseTimestamp(iso: string | null | undefined): number {
  if (!iso) return 0
  const ms = Date.parse(iso)
  return Number.isFinite(ms) ? ms : 0
}

function describeChatStatus(chat: ActiveChat | null): ActiveStatusDisplay | null {
  const summary = chat?.summary
  if (summary?.tone === 'waiting') {
    return { tone: 'waiting', label: 'Needs you', detail: summary.waitingDetail ?? 'waiting for input' }
  }
  if (summary?.tone === 'working') {
    const parts: string[] = []
    if (summary.activeCommands > 0) parts.push(formatCount(summary.activeCommands, 'background job'))
    if (summary.activeChildren > 0) parts.push(formatCount(summary.activeChildren, 'subagent'))
    return { tone: 'working', label: 'Working', detail: parts.length > 0 ? parts.join(' · ') : null }
  }
  return null
}

function pickTitle(
  liveTitle: string | undefined,
  retainedTitle: string | undefined,
  indexedTitle: string | null
): string {
  return (
    meaningfulChatTitle(liveTitle) ??
    meaningfulChatTitle(retainedTitle) ??
    meaningfulChatTitle(indexedTitle) ??
    (indexedTitle?.trim() || retainedTitle?.trim() || liveTitle?.trim() || 'Untitled Chat')
  )
}

function sessionRow(
  target: SessionTarget,
  key: string,
  title: string,
  sourceLabel: string,
  activeStatus: ActiveStatusDisplay | null,
  activeChat: ActiveChat | null = null,
  indexed: IndexedSession | null = null
): SessionItem {
  const tone = activeStatus?.tone ?? 'idle'
  const updatedAt = indexed?.updatedAt ?? null
  return {
    key,
    target,
    title,
    sourceLabel,
    activeStatus,
    activeChat,
    indexed,
    tone,
    updatedAt,
    isActive: tone !== 'idle',
    isArchived: Boolean(indexed?.archived),
    model: indexed?.model ?? null,
    messageCount: indexed?.messageCount ?? null,
    lastMessage: indexed?.lastMessage ?? null,
    updatedMs: parseTimestamp(updatedAt)
  }
}

function buildChatItem(
  target: ChatSessionTarget,
  activeChat: ActiveChat | null,
  indexed: IndexedSession | null
): SessionItem {
  const { folderPath, sessionId } = target
  const liveTitle = indexed === null && activeChat ? activeChat.title || 'New Chat' : activeChat?.title
  const title =
    sessionId === null ? target.title || 'New Chat' : pickTitle(liveTitle, target.title, indexed?.title ?? null)
  const key = target.key === undefined ? chatHostKey(folderPath, target.sessionId) : target.key
  const destination = target.key === undefined ? { ...target, title } : target
  return sessionRow(destination, key, title, 'axo', describeChatStatus(activeChat), activeChat, indexed)
}

export function describeTerminalStatus({
  status,
  exitCode
}: Pick<TerminalDescriptor, 'status' | 'exitCode'>): Omit<ActiveStatusDisplay, 'detail'> {
  switch (status) {
    case 'running':
      return { tone: 'working', label: 'Running' }
    case 'failed':
      return { tone: 'danger', label: 'Failed to start' }
    case 'unknown':
      return { tone: 'waiting', label: 'Status unknown' }
    case 'exited':
      return {
        tone: exitCode !== null && exitCode !== 0 ? 'danger' : 'idle',
        label: exitCode === null ? 'Exited' : `Exited (${exitCode})`
      }
  }
}

function buildTerminalItem(terminal: TerminalDescriptor, list: 'history' | 'open'): SessionItem {
  const source = terminal.terminalKind === 'task' ? 'Task' : 'Terminal'
  const status =
    list === 'open'
      ? { ...describeTerminalStatus(terminal), detail: terminal.preset ?? source }
      : terminal.status === 'running'
        ? { ...describeTerminalStatus(terminal), detail: terminal.preset ? `${source} · ${terminal.preset}` : source }
        : null
  return sessionRow(
    terminal,
    terminal.key ?? terminalItemKey(terminal.folderPath, terminal.runId),
    terminal.label || source,
    source,
    status
  )
}

function buildLiveChatItem(chat: ActiveChat, retained?: OpenChatItem): SessionItem {
  const { folderPath, sessionId } = chat
  const target = retained ?? { kind: 'chat', folderPath: normalizeAbsolutePath(folderPath), sessionId }
  return buildChatItem(target, chat, null)
}

function buildLiveTerminalItem(terminal: ActiveTerminalItem, retained?: OpenTerminalItem): SessionItem {
  return buildTerminalItem(retained ?? activeTerminalView(terminal), 'history')
}

/** Project inputs already scoped to one routed folder. Retained items only enrich matching history rows. */
export function buildSessionItems({
  folderPath,
  activeChats,
  activeTerminals,
  openItems,
  indexed
}: BuildSessionItemsInput): SessionItem[] {
  const chatsBySession = new Map(activeChats.map((chat) => [chat.sessionId, chat]))
  const retainedChats = new Map<string, OpenChatItem>()
  const retainedTerminals = new Map<string, OpenTerminalItem>()
  for (const item of openItems) {
    if (item.kind === 'terminal') retainedTerminals.set(item.key, item)
    else if (item.sessionId !== null) retainedChats.set(item.sessionId, item)
  }

  const items = indexed.map((session) => {
    const { sessionId } = session
    const target = retainedChats.get(sessionId) ?? { kind: 'chat', folderPath, sessionId }
    const activeChat = chatsBySession.get(sessionId) ?? null
    chatsBySession.delete(sessionId)
    return buildChatItem(target, activeChat, session)
  })
  for (const chat of chatsBySession.values()) {
    items.push(buildLiveChatItem(chat, retainedChats.get(chat.sessionId)))
  }
  for (const term of activeTerminals) {
    const retained = retainedTerminals.get(terminalItemKey(folderPath, term.runId))
    items.push(buildLiveTerminalItem(term, retained))
  }
  return items
}

/** Build a row from the client's retained items, including drafts and exited terminal runs. */
export function buildOpenSessionItem(
  openItem: OpenItem,
  activeChat: ActiveChat | null = null,
  indexed: IndexedSession | null = null
): SessionItem {
  return openItem.kind === 'terminal'
    ? buildTerminalItem(openItem, 'open')
    : buildChatItem(openItem, activeChat, indexed)
}

export function openListStatus(item: SessionItem, nowMs: number): ActiveStatusDisplay {
  const draft = item.target.kind === 'chat' && item.target.sessionId === null
  return (
    item.activeStatus ?? {
      tone: 'idle',
      label: draft ? 'New chat' : (formatRowTime(item.updatedAt, nowMs) ?? 'Idle'),
      detail: null
    }
  )
}

/** A history row is open if this client retained it or its host still reports it. */
export function isSessionOpen({ target, activeChat }: SessionItem): boolean {
  return target.key !== undefined || target.kind === 'terminal' || activeChat !== null
}

export function isSessionSelected({ target, key }: SessionItem, selected: OpenItem | undefined): boolean {
  if (selected === undefined) return false
  if (target.key !== undefined || target.kind === 'terminal') return key === selected.key
  return (
    selected.kind === 'chat' && selected.sessionId === target.sessionId && selected.folderPath === target.folderPath
  )
}

export function calendarBoundaries(nowMs: number): CalendarBoundaries {
  const d = new Date(nowMs)
  const y = d.getFullYear()
  const m = d.getMonth()
  const day = d.getDate()
  return {
    startOfToday: new Date(y, m, day).getTime(),
    startOfYesterday: new Date(y, m, day - 1).getTime(),
    startOfWeek: new Date(y, m, day - 6).getTime(),
    startOfMonth: new Date(y, m, day - 29).getTime()
  }
}

/** Compact right-edge timestamp for a session row (clock time today, day/date otherwise). */
export function formatRowTime(iso: string | null, nowMs = Date.now()): string | null {
  return formatTimestamp(iso, nowMs, false)
}

/** Compact date+time string for search results and hover peek footers. */
export function formatSessionTimestamp(iso: string | null, nowMs = Date.now()): string | null {
  return formatTimestamp(iso, nowMs, true)
}

function formatTimestamp(iso: string | null, nowMs: number, includeTime: boolean): string | null {
  const ms = parseTimestamp(iso)
  if (!iso || ms <= 0) return null
  const { startOfToday, startOfYesterday, startOfWeek } = calendarBoundaries(nowMs)
  if (ms >= startOfToday) return includeTime ? `Today ${formatClock(iso)}` : formatClock(iso)
  if (ms >= startOfYesterday) return includeTime ? `Yesterday ${formatClock(iso)}` : 'Yesterday'

  const date = new Date(ms)
  if (ms >= startOfWeek) {
    const weekday = date.toLocaleDateString('en-US', { weekday: 'short' })
    return includeTime ? `${weekday} ${formatClock(iso)}` : weekday
  }
  return date.getFullYear() === new Date(nowMs).getFullYear()
    ? date.toLocaleDateString('en-US', { month: 'short', day: 'numeric' })
    : date.toLocaleDateString('en-US', { month: 'short', year: 'numeric' })
}
