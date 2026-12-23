import { modelName } from '$lib/features/chat/format'
import { hostOf, splitLocation } from '$lib/utils/location'
import { splitTokens } from '$lib/utils/queryTokens'
import { calendarBoundaries, needsAttention, type InboxItem } from './items'
import type { ProjectGroup } from './projectGroups'

/** The `is:` facets. */
export const STATUS_FILTERS = ['needs', 'working', 'done'] as const
export type InboxStatusFilter = (typeof STATUS_FILTERS)[number]
export type InboxWhenFilter = 'today' | 'week' | 'month'

/** Same-field values OR together, fields AND. */
export interface InboxQuery {
  statuses: InboxStatusFilter[]
  hosts: string[]
  paths: string[]
  models: string[]
  whens: InboxWhenFilter[]
  texts: string[]
}

export function parseInboxQuery(raw: string): InboxQuery {
  const query: InboxQuery = { statuses: [], hosts: [], paths: [], models: [], whens: [], texts: [] }
  for (const token of splitTokens(raw.toLowerCase())) {
    const colon = token.indexOf(':')
    const field = colon < 0 ? '' : token.slice(0, colon)
    const value = token.slice(colon + 1)
    if (field === 'is' && isStatusFilter(value)) query.statuses.push(value)
    else if (field === 'when' && (value === 'today' || value === 'week' || value === 'month')) query.whens.push(value)
    else if (field === 'host' && value) query.hosts.push(value)
    else if (field === 'path' && value) query.paths.push(value)
    else if (field === 'model' && value) query.models.push(value)
    else query.texts.push(token)
  }
  return query
}

function isStatusFilter(value: string): value is InboxStatusFilter {
  return (STATUS_FILTERS as readonly string[]).includes(value)
}

export function machineKey(name: string): string {
  return name.toLowerCase().replace(/\s+/g, '')
}

/** The `model:` value for a model: its display name, lowercased, without whitespace so it stays one token. */
export function modelKey(model: string): string {
  return modelName(model).toLowerCase().replace(/\s+/g, '')
}

function matchesStatus(item: InboxItem, status: InboxStatusFilter): boolean {
  if (status === 'needs') return needsAttention(item)
  if (status === 'working') return item.summary.tone === 'working'
  return item.done
}

export function matchesInboxItem(item: InboxItem, query: InboxQuery, nowMs = Date.now()): boolean {
  const { statuses, hosts, paths, models, whens, texts } = query
  if (statuses.length && !statuses.some((status) => matchesStatus(item, status))) return false
  if (hosts.length && !hosts.some((host) => machineKey(item.machine).includes(host))) return false
  if (models.length && (!item.model || !models.includes(modelKey(item.model)))) return false
  if (whens.length) {
    const { startOfToday: today, startOfWeek: week, startOfMonth: month } = calendarBoundaries(nowMs)
    if (!whens.some((when) => item.updatedMs >= { today, week, month }[when])) return false
  }
  const { path } = splitLocation(item.folderPath)
  if (
    paths.length &&
    !paths.some((needle) => path.toLowerCase().includes(needle) || (item.isSpace && needle === 'space'))
  ) {
    return false
  }
  if (!texts.length) return true
  const hay = [item.title, item.lastMessage?.text, item.sessionId, item.model, path, item.folder, item.machine]
    .join('\n')
    .toLowerCase()
  return texts.every((needle) => hay.includes(needle))
}

/** Matches a project row in search when no chat-only filters (`is:`, `model:`, `when:`) are active. */
export function matchesProjectGroup(
  project: ProjectGroup,
  query: InboxQuery,
  machineName: (host: string | null) => string
): boolean {
  if (query.statuses.length || query.models.length || query.whens.length) return false
  const machines = project.folderPaths.map((p) => machineName(hostOf(p)))
  if (query.hosts.length && !query.hosts.some((h) => machines.some((m) => machineKey(m).includes(h)))) return false
  const lowerPath = project.path.toLowerCase()
  if (
    query.paths.length &&
    !query.paths.some((needle) => lowerPath.includes(needle) || (project.isSpace && needle === 'space'))
  ) {
    return false
  }
  if (!query.texts.length) return true
  const hay = [project.name, project.path, ...machines].join('\n').toLowerCase()
  return query.texts.every((needle) => hay.includes(needle))
}

/** Query string placed in the search bar by a project's "Show Done Chats" menu item. */
export function formatProjectDoneQuery(project: Pick<ProjectGroup, 'isSpace' | 'path'>): string {
  if (project.isSpace) return 'is:done path:Space'
  return /\s/.test(project.path) ? `is:done path:"${project.path}"` : `is:done path:${project.path}`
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
