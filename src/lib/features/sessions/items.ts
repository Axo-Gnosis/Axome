// Unified session rows for indexed history, host activity and retained work.

import type { StatusTone } from '$lib/components/ui/status-dot'
import { describeTerminal, type ActiveChat } from '$lib/features/active-work/projection'
import { formatClock, formatCount } from '$lib/features/chat/format'
import { chatHostKey, meaningfulChatTitle, type OpenChatItem } from '$lib/features/chat/identity'
import { describeTerminalStatus } from '$lib/features/terminal/behaviors'
import { terminalItemKey, type TerminalDescriptor } from '$lib/features/terminal/identity'
import type { ActiveTerminalItem, CompletedTerminalItem, IndexedSession } from '$lib/types/backend'
import { normalizeAbsolutePath } from '$lib/utils/paths'
import type { ChatSessionTarget, OpenItem } from './openItem'

type SessionTarget = ChatSessionTarget | TerminalDescriptor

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
  /** A chat's icon name candidates; null for terminals and chats without one. */
  icon: string | null
  activeChat: ActiveChat | null
  indexed: IndexedSession | null
  isActive: boolean
  isArchived: boolean
  isPinned: boolean
  tone: StatusTone
  activeStatus: ActiveStatusDisplay | null
  model: string | null
  messageCount: number | null
  lastMessage: { role: 'user' | 'agent'; text: string } | null
  updatedAt: string | null
  updatedMs: number
  terminalStartedAt: number | null
  /** Set only on finished runs, which are listed under their expanded project. */
  completed: CompletedTerminalItem | null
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
  const updatedAt = indexed?.updatedAt ?? (activeChat ? new Date(activeChat.updatedAt).toISOString() : null)
  return {
    key,
    target,
    title,
    icon: null,
    sourceLabel,
    activeStatus,
    activeChat,
    indexed,
    tone,
    updatedAt,
    isActive: tone !== 'idle',
    isArchived: Boolean(indexed?.archived),
    isPinned: Boolean(indexed?.pinned),
    model: indexed?.model ?? null,
    messageCount: indexed?.messageCount ?? null,
    lastMessage: indexed?.lastMessage ?? null,
    updatedMs: parseTimestamp(updatedAt),
    terminalStartedAt: null,
    completed: null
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
  // The most authoritative source present wins outright, so a cleared icon is not revived by a stale copy.
  const icon = activeChat
    ? activeChat.icon
    : indexed
      ? indexed.icon
      : ((target.key === undefined ? null : target.icon) ?? null)
  return { ...sessionRow(destination, key, title, 'axo', describeChatStatus(activeChat), activeChat, indexed), icon }
}

function buildTerminalItem(terminal: ActiveTerminalItem | CompletedTerminalItem): SessionItem {
  const target = describeTerminal(terminal)
  const source = target.terminalKind === 'task' ? 'Task' : 'Terminal'
  const completed = 'finishedAt' in terminal ? terminal : null
  const status = describeTerminalStatus({
    status: completed ? 'exited' : 'running',
    exitCode: completed?.exitCode ?? null
  })
  return {
    ...sessionRow(target, terminalItemKey(target.folderPath, target.runId), target.label, source, {
      ...status,
      detail: source
    }),
    isActive: !completed,
    terminalStartedAt: 'startedAt' in terminal ? terminal.startedAt : null,
    completed
  }
}

function buildLiveChatItem(chat: ActiveChat, retained?: OpenChatItem): SessionItem {
  const { folderPath, sessionId } = chat
  const target = retained ?? { kind: 'chat', folderPath: normalizeAbsolutePath(folderPath), sessionId }
  return buildChatItem(target, chat, null)
}

/** Project inputs already scoped to one routed folder. Retained non-draft chats survive unindexed states. */
export function buildSessionItems({
  folderPath,
  activeChats,
  activeTerminals,
  openItems,
  indexed
}: BuildSessionItemsInput): SessionItem[] {
  const chatsBySession = new Map(activeChats.map((chat) => [chat.sessionId, chat]))
  const retainedChats = new Map<string, OpenChatItem>()
  for (const item of openItems) if (item.sessionId !== null) retainedChats.set(item.sessionId, item)

  const items = indexed.map((session) => {
    const { sessionId } = session
    const target = retainedChats.get(sessionId) ?? { kind: 'chat', folderPath, sessionId }
    retainedChats.delete(sessionId)
    const activeChat = chatsBySession.get(sessionId) ?? null
    chatsBySession.delete(sessionId)
    return buildChatItem(target, activeChat, session)
  })
  for (const chat of chatsBySession.values()) {
    const retained = retainedChats.get(chat.sessionId)
    retainedChats.delete(chat.sessionId)
    items.push(buildLiveChatItem(chat, retained))
  }
  for (const openItem of retainedChats.values()) {
    items.push(buildChatItem(openItem, null, null))
  }
  for (const terminal of activeTerminals) items.push(buildTerminalItem(terminal))
  return items
}

function liveChatRank(item: SessionItem): number {
  if (item.tone === 'waiting') return 0
  if (item.tone === 'working') return 1
  if (item.target.kind === 'chat' && item.target.sessionId === null) return 2
  return 3
}

/**
 * An expanded project: drafts, open chats and running terminals, then finished runs, then past chats.
 * Pinned chats live only in Pinned; an archived chat is listed only while it is open.
 */
export function projectSessionBands(
  items: readonly SessionItem[],
  completed: readonly CompletedTerminalItem[],
  openItems: readonly OpenChatItem[]
) {
  const live: SessionItem[] = openItems
    .filter((item) => item.sessionId === null)
    .map((draft) => buildChatItem(draft, null, null))
  const past: SessionItem[] = []
  for (const item of items) {
    if (item.isPinned) continue
    if (isSessionOpen(item)) live.push(item)
    else if (!item.isArchived) past.push(item)
  }
  const isTerminal = (item: SessionItem) => Number(item.target.kind === 'terminal')
  return {
    live: live.sort(
      (a, b) => isTerminal(a) - isTerminal(b) || liveChatRank(a) - liveChatRank(b) || b.updatedMs - a.updatedMs
    ),
    finished: completed.map(buildTerminalItem),
    past: past.sort((a, b) => b.updatedMs - a.updatedMs)
  }
}

/** Collapsed-row counts and most urgent chat tone of a project's live band. Stale hosts count nothing. */
export function projectLiveCounts(
  live: readonly SessionItem[],
  fresh: boolean
): { chats: number; terminals: number; tone: StatusTone } {
  const chats = fresh ? live.filter((item) => item.target.kind === 'chat') : []
  const has = (tone: StatusTone) => chats.some((item) => item.tone === tone)
  return {
    chats: chats.length,
    terminals: fresh ? live.length - chats.length : 0,
    tone: has('waiting') ? 'waiting' : has('working') ? 'working' : 'idle'
  }
}

/** A row's live status, or an idle one for lists that always show a status line. */
export function statusOrIdle(item: SessionItem, nowMs: number): ActiveStatusDisplay {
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
export function isSessionOpen({ target, activeChat, completed }: SessionItem): boolean {
  return target.kind === 'terminal' ? !completed : target.key !== undefined || activeChat !== null
}

export function isSessionSelected({ target, key }: SessionItem, selected: OpenItem | undefined): boolean {
  if (selected === undefined || target.kind === 'terminal') return false
  if (target.key !== undefined) return key === selected.key
  return selected.sessionId === target.sessionId && selected.folderPath === target.folderPath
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

/** "<1m", "3m", "2h14m", "3d": run age at the navigator's minute resolution. */
export function formatElapsed(ms: number): string {
  const minutes = Math.floor(Math.max(0, ms) / 60_000)
  if (minutes < 1) return '<1m'
  if (minutes < 60) return `${minutes}m`
  if (minutes < 24 * 60) return `${Math.floor(minutes / 60)}h${String(minutes % 60).padStart(2, '0')}m`
  return `${Math.floor(minutes / 1440)}d`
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
