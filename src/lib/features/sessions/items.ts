// Unified session item model for the Sessions sidebar.
//
// Merges open workbench tabs (chat, CLI harness, shell), indexed session
// history, and live axo summaries into one deduplicated list. Kept pure and
// free of Svelte runes so bucketing, status formatting, and query matching can
// be unit tested directly.

import type { StatusTone } from '$lib/components/ui/status-dot'
import { formatClock, formatCount } from '$lib/features/chat/format'
import { resolveChatTone } from '$lib/features/chat/summary'
import type { HarnessIconSource } from '$lib/features/sessions/harnesses/catalog'
import {
  isProcessLive,
  type ChatTab,
  type SessionStatus,
  type SessionTab,
  type ShellTab
} from '$lib/features/workbench/model'
import type { ChatLiveSummary, IndexedSession } from '$lib/types/backend'
import { timeAgo } from '$lib/utils/date'

export type SessionItemKind = 'axo' | 'harness' | 'shell'
export type TimeBucket = 'today' | 'yesterday' | 'thisWeek' | 'older'

export interface ActiveStatusDisplay {
  tone: StatusTone
  label: string
  detail: string | null
}

export interface SessionBrandLookup {
  label: string
  icon: HarnessIconSource | null
}

export interface SessionItem {
  key: string
  kind: SessionItemKind
  /** Filter token id for `agent:<id>`: `axo`, harness id, or `shell`. */
  agentId: string
  /** Display name of the source (`axo`, harness label, or `Terminal`). */
  sourceLabel: string
  icon: HarnessIconSource | null
  title: string
  tab: ChatTab | SessionTab | ShellTab | null
  indexed: IndexedSession | null
  isOpen: boolean
  isActiveTab: boolean
  /** True when the item belongs in the top `Active` section. */
  isActive: boolean
  /** True when hidden from the default timeline by user archive state. */
  isArchived: boolean
  tone: StatusTone
  activeStatus: ActiveStatusDisplay | null
  harnessId: string | null
  presets: (string | null)[]
  sessionId: string | null
  model: string | null
  gitBranch: string | null
  messageCount: number | null
  lastMessage: { role: 'user' | 'agent'; text: string } | null
  updatedAt: string | null
  updatedMs: number
}

export interface BuildSessionItemsInput {
  folderPath: string
  tabs: ReadonlyArray<ChatTab | SessionTab | ShellTab>
  activeTabId: string | null
  indexed: ReadonlyArray<IndexedSession>
  getLiveSummary: (sessionId: string) => ChatLiveSummary | undefined
  resolveBrand: (harnessId: string) => SessionBrandLookup
  nowMs?: number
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

function processTone(status: SessionStatus): StatusTone {
  if (status === 'failed') return 'danger'
  if (status === 'starting') return 'waiting'
  if (status === 'running') return 'working'
  return 'idle'
}

function describeWaitingDetail(summary: ChatLiveSummary | undefined): string {
  const questions = summary?.pendingQuestions ?? 0
  const reviews = summary?.pendingReviews ?? 0
  if (questions > 0 && reviews > 0) return 'question and review waiting'
  if (questions === 1) return 'a question is waiting'
  if (questions > 1) return `${questions} questions waiting`
  if (reviews === 1) return 'a review is waiting'
  if (reviews > 1) return `${reviews} reviews waiting`
  return 'waiting for input'
}

function describeActiveStatus(
  input: {
    kind: SessionItemKind
    tone: StatusTone
    tab: ChatTab | SessionTab | ShellTab | null
    liveSummary: ChatLiveSummary | undefined
    sourceLabel: string
    unreadAt: number | null
    updatedMs: number
  },
  nowMs: number
): ActiveStatusDisplay | null {
  if (input.tone === 'idle') return null

  if (input.kind === 'axo') {
    if (input.tone === 'waiting') {
      return { tone: 'waiting', label: 'Needs you', detail: describeWaitingDetail(input.liveSummary) }
    }
    if (input.tone === 'working') {
      const parts: string[] = []
      const commands = input.liveSummary?.activeCommands ?? 0
      const children = input.liveSummary?.activeChildren ?? 0
      if (commands > 0) parts.push(formatCount(commands, 'background job'))
      if (children > 0) parts.push(formatCount(children, 'subagent'))
      return { tone: 'working', label: 'Working', detail: parts.length > 0 ? parts.join(' · ') : null }
    }
    if (input.tone === 'danger') {
      return { tone: 'danger', label: 'Failed', detail: 'axo' }
    }
    if (input.tone === 'unread') {
      const ts = input.unreadAt ?? (input.updatedMs > 0 ? input.updatedMs : null)
      const age = ts !== null ? timeAgo(ts, nowMs) : ''
      return { tone: 'unread', label: 'Done', detail: age ? `unread · ${age}` : 'unread' }
    }
  }

  const preset = input.tab?.kind === 'session' || input.tab?.kind === 'shell' ? input.tab.preset : null
  const detail = preset ? `${input.sourceLabel} · ${preset}` : input.sourceLabel
  if (input.tone === 'danger') return { tone: 'danger', label: 'Failed', detail }
  if (input.tab && input.tab.kind !== 'chat' && input.tab.status === 'starting') {
    return { tone: 'waiting', label: 'Starting', detail }
  }
  return { tone: 'working', label: 'Running', detail }
}

function pickTitle(tabTitle: string | null, indexedTitle: string | null, fallback: string): string {
  const live = tabTitle?.trim() || null
  const saved = indexedTitle?.trim() || null
  if (live && live !== 'New Chat' && live !== 'Untitled Chat' && live !== 'Untitled Session') {
    return live
  }
  return saved ?? live ?? fallback
}

export function buildSessionItems(input: BuildSessionItemsInput): SessionItem[] {
  const { folderPath, tabs, activeTabId, indexed, getLiveSummary, resolveBrand } = input
  const nowMs = input.nowMs ?? Date.now()
  const folderTabs = tabs.filter((tab) => tab.folderPath === folderPath)

  const chatTabsById = new Map<string, ChatTab>()
  const cliTabsByKey = new Map<string, SessionTab>()
  const matchedTabIds = new Set<string>()

  for (const tab of folderTabs) {
    if (tab.kind === 'chat' && tab.sessionId) {
      chatTabsById.set(tab.sessionId, tab)
    } else if (tab.kind === 'session' && tab.sessionId) {
      cliTabsByKey.set(`${tab.harnessId}:${tab.sessionId}`, tab)
    }
  }

  function makeItem(spec: {
    key: string
    kind: SessionItemKind
    agentId: string
    sourceLabel: string
    icon: HarnessIconSource | null
    title: string
    tab: ChatTab | SessionTab | ShellTab | null
    indexed: IndexedSession | null
    tone: StatusTone
    harnessId?: string | null
    presets?: (string | null)[]
    sessionId?: string | null
    liveSummary?: ChatLiveSummary
    unreadAt?: number | null
  }): SessionItem {
    const updatedAt = spec.indexed?.updatedAt ?? null
    const updatedMs = parseTimestamp(updatedAt)
    return {
      key: spec.key,
      kind: spec.kind,
      agentId: spec.agentId,
      sourceLabel: spec.sourceLabel,
      icon: spec.icon,
      title: spec.title,
      tab: spec.tab,
      indexed: spec.indexed,
      isOpen: spec.tab !== null,
      isActiveTab: spec.tab !== null && spec.tab.id === activeTabId,
      isActive: spec.tone !== 'idle',
      isArchived: Boolean(spec.indexed?.archived),
      tone: spec.tone,
      activeStatus: describeActiveStatus(
        {
          kind: spec.kind,
          tone: spec.tone,
          tab: spec.tab,
          liveSummary: spec.liveSummary,
          sourceLabel: spec.sourceLabel,
          unreadAt: spec.unreadAt ?? null,
          updatedMs
        },
        nowMs
      ),
      harnessId: spec.harnessId ?? null,
      presets: spec.presets ?? [],
      sessionId: spec.sessionId ?? spec.indexed?.sessionId ?? null,
      model: spec.indexed?.model ?? null,
      gitBranch: spec.indexed?.gitBranch ?? null,
      messageCount: spec.indexed?.messageCount ?? null,
      lastMessage: spec.indexed?.lastMessage ?? null,
      updatedAt,
      updatedMs
    }
  }

  const items: SessionItem[] = []

  // 1. Every indexed session (merged with its open tab if present).
  for (const session of indexed) {
    if (session.source.kind === 'axo') {
      const tab = chatTabsById.get(session.sessionId) ?? null
      if (tab) matchedTabIds.add(tab.id)
      const liveSummary = getLiveSummary(session.sessionId)
      items.push(
        makeItem({
          key: `axo:${session.sessionId}`,
          kind: 'axo',
          agentId: 'axo',
          sourceLabel: 'axo',
          icon: null,
          title: pickTitle(tab?.title ?? null, session.title, 'Untitled Chat'),
          tab,
          indexed: session,
          tone: resolveChatTone(tab, liveSummary),
          liveSummary,
          unreadAt: tab?.unreadAt ?? null
        })
      )
    } else {
      const harnessId = session.source.harnessId
      const tab = cliTabsByKey.get(`${harnessId}:${session.sessionId}`) ?? null
      if (tab) matchedTabIds.add(tab.id)
      const brand = resolveBrand(harnessId)
      items.push(
        makeItem({
          key: `harness:${harnessId}:${session.sessionId}`,
          kind: 'harness',
          agentId: harnessId.toLowerCase(),
          sourceLabel: brand.label,
          icon: brand.icon,
          title: pickTitle(tab?.title ?? null, session.title, 'Untitled Session'),
          tab,
          indexed: session,
          tone: tab ? processTone(tab.status) : 'idle',
          harnessId,
          presets: session.source.presets
        })
      )
    }
  }

  // 2. Open tabs not yet represented in the session index.
  for (const tab of folderTabs) {
    if (matchedTabIds.has(tab.id)) continue

    if (tab.kind === 'chat') {
      const liveSummary = tab.sessionId ? getLiveSummary(tab.sessionId) : undefined
      items.push(
        makeItem({
          key: `tab:${tab.id}`,
          kind: 'axo',
          agentId: 'axo',
          sourceLabel: 'axo',
          icon: null,
          title: tab.title || 'New Chat',
          tab,
          indexed: null,
          tone: resolveChatTone(tab, liveSummary),
          sessionId: tab.sessionId,
          liveSummary,
          unreadAt: tab.unreadAt
        })
      )
    } else if (tab.kind === 'session') {
      const live = isProcessLive(tab.status) || tab.status === 'failed'
      // Exited unindexed CLI tabs stay out once closed/exited unless still open and dormant/live.
      if (!live && tab.status === 'exited') continue
      const brand = resolveBrand(tab.harnessId)
      items.push(
        makeItem({
          key: `tab:${tab.id}`,
          kind: 'harness',
          agentId: tab.harnessId.toLowerCase(),
          sourceLabel: brand.label,
          icon: brand.icon,
          title: tab.title || brand.label,
          tab,
          indexed: null,
          tone: processTone(tab.status),
          harnessId: tab.harnessId,
          presets: [tab.preset],
          sessionId: tab.sessionId
        })
      )
    } else if (tab.kind === 'shell') {
      // Running/starting/failed shells live in Active; exited shells belong to the tab strip.
      if (!isProcessLive(tab.status) && tab.status !== 'failed') continue
      items.push(
        makeItem({
          key: `tab:${tab.id}`,
          kind: 'shell',
          agentId: 'shell',
          sourceLabel: 'Terminal',
          icon: null,
          title: tab.title || 'Terminal',
          tab,
          indexed: null,
          tone: processTone(tab.status)
        })
      )
    }
  }

  return items
}

export interface TimelineBuckets {
  active: SessionItem[]
  today: SessionItem[]
  yesterday: SessionItem[]
  thisWeek: SessionItem[]
  older: SessionItem[]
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

function classifyTimestamp(ms: number, bounds: CalendarBoundaries): TimeBucket {
  if (ms <= 0) return 'older'
  if (ms >= bounds.startOfToday) return 'today'
  if (ms >= bounds.startOfYesterday) return 'yesterday'
  if (ms >= bounds.startOfWeek) return 'thisWeek'
  return 'older'
}

export function bucketTimelineItems(items: ReadonlyArray<SessionItem>, nowMs = Date.now()): TimelineBuckets {
  const active: SessionItem[] = []
  const timeline: SessionItem[] = []

  for (const item of items) {
    if (item.isActive) active.push(item)
    else if (!item.isArchived) timeline.push(item)
  }

  // Live work (working/waiting/danger) before finished-and-unread; open tabs before detached background chats.
  active.sort((a, b) => {
    const aUnread = a.tone === 'unread' ? 1 : 0
    const bUnread = b.tone === 'unread' ? 1 : 0
    if (aUnread !== bUnread) return aUnread - bUnread
    const aOpen = a.isOpen ? 0 : 1
    const bOpen = b.isOpen ? 0 : 1
    if (aOpen !== bOpen) return aOpen - bOpen
    return b.updatedMs - a.updatedMs
  })

  // Open unindexed tabs (new chats, dormant CLIs, open idle subagents) sit at the top of Today; rest newest-first.
  timeline.sort((a, b) => {
    const aUnindexed = a.indexed === null
    const bUnindexed = b.indexed === null
    if (aUnindexed !== bUnindexed) return aUnindexed ? -1 : 1
    return b.updatedMs - a.updatedMs
  })

  const bounds = calendarBoundaries(nowMs)
  const today: SessionItem[] = []
  const yesterday: SessionItem[] = []
  const thisWeek: SessionItem[] = []
  const older: SessionItem[] = []

  for (const item of timeline) {
    const bucket = item.indexed === null ? 'today' : classifyTimestamp(item.updatedMs, bounds)
    if (bucket === 'today') today.push(item)
    else if (bucket === 'yesterday') yesterday.push(item)
    else if (bucket === 'thisWeek') thisWeek.push(item)
    else older.push(item)
  }

  return { active, today, yesterday, thisWeek, older }
}

/** Compact right-edge timestamp for a timeline row. */
export function formatRowTime(iso: string | null, bucket: TimeBucket, nowMs = Date.now()): string | null {
  const ms = parseTimestamp(iso)
  if (!iso || ms <= 0) return null
  if (bucket === 'today' || bucket === 'yesterday') return formatClock(iso)
  const date = new Date(ms)
  if (bucket === 'thisWeek') {
    return date.toLocaleDateString('en-US', { weekday: 'short' })
  }
  const sameYear = date.getFullYear() === new Date(nowMs).getFullYear()
  return sameYear
    ? date.toLocaleDateString('en-US', { month: 'short', day: 'numeric' })
    : date.toLocaleDateString('en-US', { month: 'short', year: 'numeric' })
}

/** Compact date+time string for search results and hover peek footers. */
export function formatSessionTimestamp(iso: string | null, nowMs = Date.now()): string | null {
  const ms = parseTimestamp(iso)
  if (!iso || ms <= 0) return null
  const bucket = classifyTimestamp(ms, calendarBoundaries(nowMs))
  if (bucket === 'today') return `Today ${formatClock(iso)}`
  if (bucket === 'yesterday') return `Yesterday ${formatClock(iso)}`
  const date = new Date(ms)
  if (bucket === 'thisWeek') {
    return `${date.toLocaleDateString('en-US', { weekday: 'short' })} ${formatClock(iso)}`
  }
  const sameYear = date.getFullYear() === new Date(nowMs).getFullYear()
  return sameYear
    ? date.toLocaleDateString('en-US', { month: 'short', day: 'numeric' })
    : date.toLocaleDateString('en-US', { month: 'short', day: 'numeric', year: 'numeric' })
}
