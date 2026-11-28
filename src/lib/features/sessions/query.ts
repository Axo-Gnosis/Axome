// Filter DSL and sort helpers for the Sessions sidebar.
//
// Free text matches a session's title, last message, id, agent/presets, model,
// and git branch. Operators match exact values:
//   is:active|open|unread|archived
//   agent:ID       `axo`, harness id (e.g. `claude_code`, `codex`, `omp`), or `shell`
//   model:NAME     model display name lowercased without spaces
//   when:today|week|month
//
// Archived sessions are hidden unless `is:archived` is present in the query.
// Same-kind tokens combine with OR; cross-kind tokens AND together.
// Menus toggle tokens via $lib/utils/queryTokens.

import { modelName } from '$lib/features/chat/format'
import { splitTokens } from '$lib/utils/queryTokens'
import { calendarBoundaries, type SessionItem } from './items'

export type SessionStatusFilter = 'active' | 'open' | 'unread' | 'archived'
export type SessionWhenFilter = 'today' | 'week' | 'month'

/** A parsed search: same-kind values OR together, kinds AND. */
export interface SessionQuery {
  statuses: SessionStatusFilter[]
  agents: string[]
  models: string[]
  whens: SessionWhenFilter[]
  texts: string[]
}

export type SessionSort = 'updated:desc' | 'updated:asc' | 'messages:desc'

export function parseSessionQuery(raw: string): SessionQuery {
  const query: SessionQuery = { statuses: [], agents: [], models: [], whens: [], texts: [] }
  for (const tok of splitTokens(raw.toLowerCase())) {
    if (tok.startsWith('is:')) {
      const value = tok.slice(3)
      if (value === 'active' || value === 'open' || value === 'unread' || value === 'archived') {
        query.statuses.push(value)
        continue
      }
    }
    if (tok.startsWith('agent:') && tok.length > 6) {
      query.agents.push(tok.slice(6))
      continue
    }
    if (tok.startsWith('model:') && tok.length > 6) {
      query.models.push(tok.slice(6))
      continue
    }
    if (tok.startsWith('when:')) {
      const value = tok.slice(5)
      if (value === 'today' || value === 'week' || value === 'month') {
        query.whens.push(value)
        continue
      }
    }
    query.texts.push(tok)
  }
  return query
}

/** The `model:` value for a model: its display name, lowercased, without whitespace so it stays one token. */
export function modelKey(model: string): string {
  return modelName(model).toLowerCase().replace(/\s+/g, '')
}

function matchesStatus(item: SessionItem, status: SessionStatusFilter): boolean {
  if (status === 'active') return item.isActive
  if (status === 'open') return item.isOpen
  if (status === 'unread') return item.tone === 'unread'
  return item.isArchived
}

function matchesWhen(item: SessionItem, when: SessionWhenFilter, nowMs: number): boolean {
  const effectiveMs = item.updatedMs > 0 ? item.updatedMs : item.isActive || item.indexed === null ? nowMs : 0
  if (effectiveMs <= 0) return false
  const { startOfToday, startOfWeek, startOfMonth } = calendarBoundaries(nowMs)
  if (when === 'today') return effectiveMs >= startOfToday
  if (when === 'week') return effectiveMs >= startOfWeek
  return effectiveMs >= startOfMonth
}

function searchText(item: SessionItem): string {
  return [
    item.title,
    item.lastMessage?.text ?? '',
    item.sessionId ?? '',
    item.sourceLabel,
    item.agentId,
    ...item.presets.map((preset) => preset ?? ''),
    item.model ?? '',
    item.gitBranch ?? ''
  ]
    .join('\n')
    .toLowerCase()
}

export function matchesSessionItem(item: SessionItem, query: SessionQuery, nowMs = Date.now()): boolean {
  const { statuses, agents, models, whens, texts } = query
  const includeArchived = statuses.includes('archived')
  if (item.isArchived && !includeArchived) return false
  if (statuses.length > 0 && !statuses.some((status) => matchesStatus(item, status))) return false
  if (agents.length > 0 && !agents.includes(item.agentId)) return false
  if (models.length > 0 && (item.model === null || !models.includes(modelKey(item.model)))) return false
  if (whens.length > 0 && !whens.some((when) => matchesWhen(item, when, nowMs))) return false
  if (texts.length === 0) return true
  const hay = searchText(item)
  return texts.every((needle) => hay.includes(needle))
}

export function sortSessionItems(items: ReadonlyArray<SessionItem>, sort: SessionSort): SessionItem[] {
  const list = [...items]
  if (sort === 'updated:desc') {
    return list.sort((a, b) => {
      const aUnindexed = a.indexed === null
      const bUnindexed = b.indexed === null
      if (aUnindexed !== bUnindexed) return aUnindexed ? -1 : 1
      return b.updatedMs - a.updatedMs
    })
  }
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

export interface HighlightSegment {
  text: string
  match: boolean
}

/** Split `text` into plain and matched spans for case-insensitive highlighting. */
export function highlightSegments(text: string, needles: ReadonlyArray<string>): HighlightSegment[] {
  if (!text || needles.length === 0) return text ? [{ text, match: false }] : []
  const lower = text.toLowerCase()
  const ranges: [number, number][] = []

  for (const rawNeedle of needles) {
    const needle = rawNeedle.toLowerCase()
    if (!needle) continue
    let from = 0
    while (from < lower.length) {
      const idx = lower.indexOf(needle, from)
      if (idx < 0) break
      ranges.push([idx, idx + needle.length])
      from = idx + needle.length
    }
  }

  if (ranges.length === 0) return [{ text, match: false }]
  ranges.sort((a, b) => a[0] - b[0] || b[1] - a[1])

  const merged: [number, number][] = []
  for (const [start, end] of ranges) {
    const prev = merged.at(-1)
    if (prev && start <= prev[1]) {
      if (end > prev[1]) prev[1] = end
    } else {
      merged.push([start, end])
    }
  }

  const out: HighlightSegment[] = []
  let cursor = 0
  for (const [start, end] of merged) {
    if (start > cursor) out.push({ text: text.slice(cursor, start), match: false })
    out.push({ text: text.slice(start, end), match: true })
    cursor = end
  }
  if (cursor < text.length) out.push({ text: text.slice(cursor), match: false })
  return out
}
