import { IDLE_CHAT_SUMMARY, type ActiveChat, type ActiveChatSummary } from '$lib/features/active-work/projection'
import { formatClock } from '$lib/features/chat/format'
import { chatHostKey, meaningfulChatTitle } from '$lib/features/chat/identity'
import type { ChatRow } from '$lib/types/backend'
import { hostOf } from '$lib/utils/location'

export interface InboxItem extends ChatRow {
  key: string
  title: string
  folder: string
  remote: boolean
  summary: ActiveChatSummary
  machine: string
  updatedMs: number
  offline: boolean
  selected: boolean
}

export function buildInboxItems(
  rows: readonly ChatRow[],
  active: readonly ActiveChat[],
  view: {
    folderLabel(folderPath: string): string
    machineName(host: string | null): string
    isMachineConnected(host: string | null): boolean
    isChatSelected(folderPath: string, sessionId: string): boolean
  }
): InboxItem[] {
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
      folder: view.folderLabel(folderPath),
      remote: host !== null,
      summary: chat?.summary ?? IDLE_CHAT_SUMMARY,
      machine: view.machineName(host),
      updatedAt,
      updatedMs: parseTimestamp(updatedAt),
      offline: !view.isMachineConnected(host),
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

export function isUnread(item: InboxItem): boolean {
  return item.unseenRunId !== null && !item.selected
}

export function needsAttention(item: InboxItem): boolean {
  return item.summary.tone === 'waiting' || isUnread(item)
}

export function sectionOf(item: InboxItem): Section {
  if (item.done) return 'done'
  if (item.pinned) return 'pinned'
  if (needsAttention(item)) return 'needs'
  return item.summary.tone === 'working' ? 'working' : 'chats'
}

export type InboxSort = 'updated:desc' | 'updated:asc' | 'messages:desc'
export const DEFAULT_INBOX_SORT: InboxSort = 'updated:desc'

export function sortInboxItems(items: readonly InboxItem[], sort: InboxSort): InboxItem[] {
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
export function groupInbox(items: readonly InboxItem[], sort: InboxSort): { section: Section; rows: InboxItem[] }[] {
  const grouped = Map.groupBy(items, sectionOf)
  return (Object.keys(sections) as Section[]).flatMap((section) => {
    const group = grouped.get(section)
    if (!group) return []
    const rows = sortInboxItems(group, sort)
    // Questions and reviews come before chats that are only unseen.
    if (section === 'needs') {
      rows.sort((a, b) => Number(b.summary.tone === 'waiting') - Number(a.summary.tone === 'waiting'))
    }
    return [{ section, rows }]
  })
}

/** What a chat can do right now; the inbox row and the command palette share it. */
export function chatActions({
  done,
  tone,
  offline
}: {
  done: boolean
  tone: ActiveChatSummary['tone']
  offline: boolean
}) {
  const busy = tone !== 'idle'
  return {
    canFinish: !offline && !done && !busy,
    canStop: !offline && !done && busy,
    // Moving stops a working chat first, so it needs no idle chat.
    canMove: !offline,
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

// Shared: `toLocaleDateString` builds a new formatter per call, and every row reformats on each refresh.
const WEEKDAY = new Intl.DateTimeFormat('en-US', { weekday: 'short' })
const MONTH_DAY = new Intl.DateTimeFormat('en-US', { month: 'short', day: 'numeric' })
const MONTH_YEAR = new Intl.DateTimeFormat('en-US', { month: 'short', year: 'numeric' })

/** Row timestamps: a relative age, a clock or date, the same with weekday times for results, or the full tooltip form. */
export function formatRowTime(
  iso: string | null,
  nowMs: number,
  mode: 'age' | 'clock' | 'result' | 'tooltip'
): string | null {
  const ms = parseTimestamp(iso)
  if (!iso || ms <= 0) return null
  const { startOfToday, startOfYesterday, startOfWeek } = calendarBoundaries(nowMs)
  if (ms >= startOfToday) {
    if (mode === 'age') {
      const minutes = Math.floor((nowMs - ms) / 60_000)
      return minutes < 1 ? 'now' : minutes < 60 ? `${minutes}m` : `${Math.floor(minutes / 60)}h`
    }
    return mode === 'tooltip' ? `Today ${formatClock(iso)}` : formatClock(iso)
  }
  if (mode === 'tooltip' && ms >= startOfYesterday) return `Yesterday ${formatClock(iso)}`

  const date = new Date(ms)
  if (ms >= startOfWeek) {
    const weekday = WEEKDAY.format(date)
    return mode === 'result' || mode === 'tooltip' ? `${weekday} ${formatClock(iso)}` : weekday
  }
  return date.getFullYear() === new Date(nowMs).getFullYear() ? MONTH_DAY.format(date) : MONTH_YEAR.format(date)
}
