import { modelName } from '$lib/features/chat/format'
import { splitLocation } from '$lib/utils/location'
import { splitTokens } from '$lib/utils/queryTokens'
import { calendarBoundaries, needsAttention, type SessionItem } from './items'

export type SessionStatusFilter = 'pinned' | 'needs' | 'working' | 'done'
export type SessionWhenFilter = 'today' | 'week' | 'month'

/** Same-field values OR together, fields AND. */
export interface SessionQuery {
  statuses: SessionStatusFilter[]
  hosts: string[]
  paths: string[]
  models: string[]
  whens: SessionWhenFilter[]
  texts: string[]
}

export type SessionSort = 'updated:desc' | 'updated:asc' | 'messages:desc'
export const DEFAULT_SESSION_SORT: SessionSort = 'updated:desc'

export function parseSessionQuery(raw: string): SessionQuery {
  const query: SessionQuery = { statuses: [], hosts: [], paths: [], models: [], whens: [], texts: [] }
  for (const token of splitTokens(raw.toLowerCase())) {
    const colon = token.indexOf(':')
    const field = colon < 0 ? '' : token.slice(0, colon)
    const value = token.slice(colon + 1)
    if (field === 'is' && (value === 'pinned' || value === 'needs' || value === 'working' || value === 'done'))
      query.statuses.push(value)
    else if (field === 'when' && (value === 'today' || value === 'week' || value === 'month')) query.whens.push(value)
    else if (field === 'host' && value) query.hosts.push(value)
    else if (field === 'path' && value) query.paths.push(value)
    else if (field === 'model' && value) query.models.push(value)
    else query.texts.push(token)
  }
  return query
}

export function machineKey(name: string): string {
  return name.toLowerCase().replace(/\s+/g, '')
}

/** The `model:` value for a model: its display name, lowercased, without whitespace so it stays one token. */
export function modelKey(model: string): string {
  return modelName(model).toLowerCase().replace(/\s+/g, '')
}

function matchesStatus(item: SessionItem, status: SessionStatusFilter): boolean {
  if (status === 'needs') return needsAttention(item)
  if (status === 'working') return item.tone === 'working'
  return item[status]
}

export function matchesSessionItem(item: SessionItem, query: SessionQuery, nowMs = Date.now()): boolean {
  const { statuses, hosts, paths, models, whens, texts } = query
  if (statuses.length && !statuses.some((status) => matchesStatus(item, status))) return false
  if (hosts.length && !hosts.some((host) => machineKey(item.machine).includes(host))) return false
  if (models.length && (!item.model || !models.includes(modelKey(item.model)))) return false
  if (whens.length) {
    const { startOfToday: today, startOfWeek: week, startOfMonth: month } = calendarBoundaries(nowMs)
    if (!whens.some((when) => item.updatedMs >= { today, week, month }[when])) return false
  }
  const { path } = splitLocation(item.folderPath)
  if (paths.length && !paths.some((needle) => path.toLowerCase().includes(needle))) return false
  if (!texts.length) return true
  const hay = [item.title, item.lastMessage?.text, item.sessionId, item.model, path, item.machine]
    .join('\n')
    .toLowerCase()
  return texts.every((needle) => hay.includes(needle))
}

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
