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

export interface BuildSessionItemsInput {
  folderPath: string
  activeChats: readonly ActiveChat[]
  activeTerminals: readonly ActiveTerminalItem[]
  openItems: readonly OpenItem[]
  indexed: readonly IndexedSession[]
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

function buildTerminalItem(terminal: TerminalDescriptor, list: 'history' | 'open'): SessionItem {
  const source = terminal.terminalKind === 'task' ? 'Task' : 'Terminal'
  const exitCode = terminal.exitCode
  let status: ActiveStatusDisplay | null = null
  if (list === 'open') {
    const detail = terminal.preset ?? source
    status = terminal.live
      ? { tone: 'working', label: 'Running', detail }
      : exitCode !== null && exitCode !== 0
        ? { tone: 'danger', label: `Exited (${exitCode})`, detail }
        : { tone: 'idle', label: 'Exited', detail }
  } else if (terminal.live) {
    status = { tone: 'working', label: 'Running', detail: terminal.preset ? `${source} · ${terminal.preset}` : source }
  }
  return sessionRow(
    terminal,
    terminal.key ?? terminalItemKey(terminal.folderPath, terminal.runId),
    terminal.label || source,
    source,
    status
  )
}

export function buildLiveChatItem(chat: ActiveChat, retained?: OpenChatItem): SessionItem {
  const { folderPath, sessionId } = chat
  const target = retained ?? { kind: 'chat', folderPath: normalizeAbsolutePath(folderPath), sessionId }
  return buildChatItem(target, chat, null)
}

export function buildLiveTerminalItem(terminal: ActiveTerminalItem, retained?: OpenTerminalItem): SessionItem {
  return buildTerminalItem(retained ?? activeTerminalView(terminal), 'history')
}

/** History membership comes from the folder index and host activity; retained items only enrich matching rows. */
export function buildSessionItems({
  folderPath,
  activeChats,
  activeTerminals,
  openItems,
  indexed
}: BuildSessionItemsInput): SessionItem[] {
  const folder = normalizeAbsolutePath(folderPath)
  const folderChats = activeChats.filter((chat) => normalizeAbsolutePath(chat.folderPath) === folder)
  const chatsBySession = new Map(folderChats.map((chat) => [chat.sessionId, chat]))
  const retainedChats = new Map<string, OpenChatItem>()
  const retainedTerminals = new Map<string, OpenTerminalItem>()
  for (const item of openItems) {
    if (item.folderPath !== folder) continue
    if (item.kind === 'terminal') retainedTerminals.set(item.key, item)
    else if (item.sessionId !== null) retainedChats.set(item.sessionId, item)
  }

  const chatTarget = (sessionId: string): ChatSessionTarget =>
    retainedChats.get(sessionId) ?? { kind: 'chat', folderPath: folder, sessionId }
  const items = indexed.map((session) =>
    buildChatItem(chatTarget(session.sessionId), chatsBySession.get(session.sessionId) ?? null, session)
  )
  const indexedIds = new Set(indexed.map(({ sessionId }) => sessionId))
  for (const chat of folderChats) {
    if (!indexedIds.has(chat.sessionId)) items.push(buildLiveChatItem(chat, retainedChats.get(chat.sessionId)))
  }
  for (const term of activeTerminals) {
    if (normalizeAbsolutePath(term.folderPath) !== folder) continue
    const retained = retainedTerminals.get(terminalItemKey(folder, term.runId))
    items.push(buildLiveTerminalItem(term, retained))
  }
  return items
}

export interface BuildOpenSessionItemContext {
  chatsByHostKey: ReadonlyMap<string, ActiveChat>
  indexedByHostKey: ReadonlyMap<string, IndexedSession>
}

/** Build a row from the client's retained items, including drafts and exited terminal runs. */
export function buildOpenSessionItem(openItem: OpenItem, ctx: BuildOpenSessionItemContext): SessionItem {
  if (openItem.kind === 'terminal') return buildTerminalItem(openItem, 'open')
  const { folderPath, sessionId } = openItem
  const hostKey = sessionId === null ? null : chatHostKey(folderPath, sessionId)
  return buildChatItem(
    openItem,
    hostKey ? (ctx.chatsByHostKey.get(hostKey) ?? null) : null,
    hostKey ? (ctx.indexedByHostKey.get(hostKey) ?? null) : null
  )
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
