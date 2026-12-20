import type { ActiveChat } from '$lib/features/active-work/projection'
import { formatClock } from '$lib/features/chat/format'
import { chatHostKey, meaningfulChatTitle } from '$lib/features/chat/identity'
import type { ChatRow } from '$lib/types/backend'
import { hostOf } from '$lib/utils/location'

export interface SessionItem extends ChatRow {
  key: string
  title: string
  location: string
  machine: string
  updatedMs: number
  tone: ActiveChat['summary']['tone']
  offline: boolean
  selected: boolean
}

export function buildSessionItems(
  rows: readonly ChatRow[],
  active: readonly ActiveChat[],
  view: {
    locationLabel(folderPath: string): string
    machineName(host: string | null): string
    isConnected(host: string | null): boolean
    isChatSelected(folderPath: string, sessionId: string): boolean
  }
): SessionItem[] {
  const live = new Map(active.map((chat) => [chatHostKey(chat.folderPath, chat.sessionId), chat]))
  // Only journals make rows: live sessions can also be unwritten drafts.
  return rows.map((row) => {
    const { folderPath, sessionId } = row
    const host = hostOf(folderPath)
    const key = chatHostKey(folderPath, sessionId)
    const chat = live.get(key)
    const updatedAt = row.updatedAt ?? (chat ? new Date(chat.updatedAt).toISOString() : null)
    return {
      ...row,
      key,
      title: meaningfulChatTitle(chat?.title) ?? (row.title?.trim() || 'Untitled Chat'),
      icon: chat ? chat.icon : row.icon,
      location: view.locationLabel(folderPath),
      machine: view.machineName(host),
      updatedAt,
      updatedMs: parseTimestamp(updatedAt),
      tone: chat?.summary.tone ?? 'idle',
      offline: !view.isConnected(host),
      selected: view.isChatSelected(folderPath, sessionId)
    }
  })
}

export const sections = {
  pinned: 'Pinned',
  needs: 'Needs You',
  chats: 'Chats',
  working: 'Working',
  done: 'Done'
} as const
export type Section = keyof typeof sections

export function needsAttention(item: SessionItem): boolean {
  return item.tone === 'waiting' || (item.unseen && !item.selected)
}

export function sectionOf(item: SessionItem): Section {
  if (item.done) return 'done'
  if (item.pinned) return 'pinned'
  if (needsAttention(item)) return 'needs'
  return item.tone === 'working' ? 'working' : 'chats'
}

export type SessionSort = 'updated:desc' | 'updated:asc' | 'messages:desc'
export const DEFAULT_SESSION_SORT: SessionSort = 'updated:desc'

export function sortSessionItems(items: readonly SessionItem[], sort: SessionSort): SessionItem[] {
  const list = [...items]
  if (sort === 'updated:desc') return list.sort((a, b) => b.updatedMs - a.updatedMs)
  if (sort === 'updated:asc') {
    return list.sort((a, b) => {
      if (a.updatedMs <= 0 && b.updatedMs <= 0) return 0
      if (a.updatedMs <= 0) return 1
      if (b.updatedMs <= 0) return -1
      return a.updatedMs - b.updatedMs
    })
  }
  // Stable sort keeps newest first among equal message counts; unknown counts sink.
  return list.sort((a, b) => (b.messageCount ?? -1) - (a.messageCount ?? -1) || b.updatedMs - a.updatedMs)
}

/** The non-empty inbox sections in display order, each sorted. Offline rows keep their section. */
export function groupInbox(
  items: readonly SessionItem[],
  sort: SessionSort
): { section: Section; rows: SessionItem[] }[] {
  const grouped = Map.groupBy(items, sectionOf)
  return (Object.keys(sections) as Section[]).flatMap((section) => {
    const group = grouped.get(section)
    if (!group) return []
    const rows = sortSessionItems(group, sort)
    // Questions and reviews come before chats that are only unseen.
    if (section === 'needs') rows.sort((a, b) => Number(b.tone === 'waiting') - Number(a.tone === 'waiting'))
    return [{ section, rows }]
  })
}

/** What a chat can do right now; the inbox row and the command palette share it. */
export function chatActions({ done, tone, offline }: Pick<SessionItem, 'done' | 'tone' | 'offline'>) {
  const busy = tone !== 'idle'
  return {
    canFinish: !offline && !done && !busy,
    canStop: !offline && !done && busy,
    canCopy: !offline && !busy,
    canReopen: !offline && done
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
