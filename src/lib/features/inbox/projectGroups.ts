import type { ActiveTerminalItem, CompletedTerminalItem, ProjectRow } from '$lib/types/backend'
import { hostOf, splitLocation } from '$lib/utils/location'
import { folderName } from '$lib/utils/paths'
import { DEFAULT_INBOX_SORT, isUnread, parseTimestamp, sortInboxItems, type InboxItem, type InboxSort } from './items'
import { describeRow } from './presentation'

export const PROJECT_SECTIONS = {
  pinned: 'Pinned',
  active: 'Active',
  recent: 'Recent'
} as const
export type ProjectSection = 'space' | keyof typeof PROJECT_SECTIONS
export type TerminalBadgeState = 'running' | 'failed' | null
export type ProjectAttentionTone = 'waiting' | 'danger' | 'bright' | null

export interface ProjectGroup {
  /** 'space' for Space, else the exact raw folder path shared across machines. */
  key: string
  section: ProjectSection
  isSpace: boolean
  name: string
  /** Exact raw path on disk (for Space, the primary host's path). */
  path: string
  /** Every known host-qualified location key in this group, local first. */
  folderPaths: string[]
  /** Preferred location key to open or start a new chat in. */
  primaryFolderPath: string
  pinned: boolean
  /** Open (non-Done) chats in this project, sorted. */
  chats: InboxItem[]
  doneCount: number
  terminalCount: number
  terminalState: TerminalBadgeState
  hasOpenTabs: boolean
  offline: boolean
  /** True when the focused folder belongs to this project group. */
  focused: boolean
  attentionTone: ProjectAttentionTone
  lastActivityMs: number
}

function pickPrimary(
  folderPaths: readonly string[],
  focusedFolderPath: string | null,
  isConnected: (host: string | null) => boolean
): string {
  if (focusedFolderPath && folderPaths.includes(focusedFolderPath)) return focusedFolderPath
  const localConnected = folderPaths.find((path) => hostOf(path) === null && isConnected(null))
  if (localConnected) return localConnected
  const connected = folderPaths.find((path) => isConnected(hostOf(path)))
  return connected ?? folderPaths[0]
}

function chatUrgency(item: InboxItem): number {
  const { kind } = describeRow(item)
  if (kind === 'question' || kind === 'review') return 3
  if (kind === 'reply' || kind === 'updated') return 2
  if (kind === 'failed' || kind === 'interrupted') return isUnread(item) ? 2 : 1
  return 0
}

/** Order chats inside a project: urgent ones float to top under the default sort, then newest first. */
export function sortProjectChats(items: readonly InboxItem[], sort: InboxSort): InboxItem[] {
  const sorted = sortInboxItems(items, sort)
  if (sort !== DEFAULT_INBOX_SORT) return sorted
  return sorted.sort((a, b) => chatUrgency(b) - chatUrgency(a))
}

function projectAttention(chats: readonly InboxItem[]): ProjectAttentionTone {
  let hasFailed = false
  let hasUnread = false
  for (const chat of chats) {
    switch (describeRow(chat).kind) {
      case 'question':
      case 'review':
        return 'waiting'
      case 'failed':
      case 'interrupted':
        hasFailed = true
        break
      case 'reply':
      case 'updated':
        hasUnread = true
        break
    }
  }
  if (hasFailed) return 'danger'
  if (hasUnread) return 'bright'
  return null
}

/**
 * Merges folders across machines by literal path (and merges all Space folders into one Space group).
 * Assigns every non-Space project to Pinned, Active (has open chats, terminals, or open tabs), or Recent.
 */
export function buildProjectGroups({
  chats,
  projectRows,
  terminals,
  finishedTerminals,
  openTabFolders,
  localSpacePath,
  focusedFolderPath,
  sort,
  view
}: {
  chats: readonly InboxItem[]
  projectRows: readonly ProjectRow[]
  terminals: readonly ActiveTerminalItem[]
  finishedTerminals: readonly CompletedTerminalItem[]
  openTabFolders: readonly string[]
  localSpacePath: string | null
  focusedFolderPath: string | null
  sort: InboxSort
  view: {
    isSpace(folderPath: string): boolean
    isMachineConnected(host: string | null): boolean
    preferChatExists?(host: string | null): boolean
  }
}): {
  space: ProjectGroup | null
  sections: { section: keyof typeof PROJECT_SECTIONS; projects: ProjectGroup[] }[]
  all: ProjectGroup[]
} {
  interface Bucket {
    key: string
    isSpace: boolean
    folders: Set<string>
    folderExists: Map<string, boolean>
    folderDismissedMs: Map<string, number>
    folderActivityMs: Map<string, number>
    pinned: boolean
    chats: InboxItem[]
    doneCount: number
    runningTerminals: number
    failedTerminals: number
    hasOpenTabs: boolean
  }

  const buckets = new Map<string, Bucket>()
  const ensure = (folderPath: string): Bucket => {
    const space = view.isSpace(folderPath)
    const key = space ? 'space' : splitLocation(folderPath).path
    let bucket = buckets.get(key)
    if (!bucket) {
      bucket = {
        key,
        isSpace: space,
        folders: new Set(),
        folderExists: new Map(),
        folderDismissedMs: new Map(),
        folderActivityMs: new Map(),
        pinned: false,
        chats: [],
        doneCount: 0,
        runningTerminals: 0,
        failedTerminals: 0,
        hasOpenTabs: false
      }
      buckets.set(key, bucket)
    }
    bucket.folders.add(folderPath)
    return bucket
  }

  const noteActivity = (bucket: Bucket, folderPath: string, ms: number) => {
    bucket.folderActivityMs.set(folderPath, Math.max(bucket.folderActivityMs.get(folderPath) ?? 0, ms))
  }

  if (localSpacePath) ensure(localSpacePath)
  if (focusedFolderPath) ensure(focusedFolderPath)

  for (const row of projectRows) {
    const bucket = ensure(row.folderPath)
    if (row.pinned && !bucket.isSpace) bucket.pinned = true
    bucket.folderExists.set(row.folderPath, row.exists)
    if (row.dismissedAt) {
      bucket.folderDismissedMs.set(row.folderPath, parseTimestamp(row.dismissedAt))
    }
    noteActivity(bucket, row.folderPath, parseTimestamp(row.openedAt))
  }

  for (const chat of chats) {
    const bucket = ensure(chat.folderPath)
    if (!bucket.folderExists.has(chat.folderPath) || view.preferChatExists?.(hostOf(chat.folderPath))) {
      bucket.folderExists.set(chat.folderPath, chat.folderExists)
    }
    noteActivity(bucket, chat.folderPath, chat.updatedMs)
    if (chat.done) bucket.doneCount += 1
    else bucket.chats.push(chat)
  }

  for (const run of terminals) {
    ensure(run.folderPath).runningTerminals += 1
  }

  for (const run of finishedTerminals) {
    if (run.exitCode !== null && run.exitCode !== 0) {
      ensure(run.folderPath).failedTerminals += 1
    }
  }

  for (const folderPath of openTabFolders) {
    ensure(folderPath).hasOpenTabs = true
  }

  const groups: ProjectGroup[] = []
  for (const bucket of buckets.values()) {
    const openChats = sortProjectChats(bucket.chats, sort)
    const terminalCount = bucket.runningTerminals + bucket.failedTerminals
    const terminalState: TerminalBadgeState =
      bucket.failedTerminals > 0 ? 'failed' : bucket.runningTerminals > 0 ? 'running' : null
    const hasActivity = openChats.length > 0 || terminalCount > 0 || bucket.hasOpenTabs
    const section: ProjectSection = bucket.isSpace
      ? 'space'
      : bucket.pinned
        ? 'pinned'
        : hasActivity
          ? 'active'
          : 'recent'

    const folderVisibleInRecent = (path: string): boolean => {
      if (bucket.folderExists.get(path) === false) return false
      const dismissedMs = bucket.folderDismissedMs.get(path) ?? 0
      if (dismissedMs > 0 && (bucket.folderActivityMs.get(path) ?? 0) <= dismissedMs) return false
      return true
    }

    const folderPaths = (
      section === 'recent' ? [...bucket.folders].filter(folderVisibleInRecent) : [...bucket.folders]
    ).sort((a, b) => {
      const aLocal = hostOf(a) === null
      const bLocal = hostOf(b) === null
      if (aLocal !== bLocal) return aLocal ? -1 : 1
      return a.localeCompare(b)
    })
    if (folderPaths.length === 0) continue

    let lastActivityMs = 0
    for (const path of folderPaths) {
      lastActivityMs = Math.max(lastActivityMs, bucket.folderActivityMs.get(path) ?? 0)
    }
    const primaryFolderPath = pickPrimary(folderPaths, focusedFolderPath, view.isMachineConnected)
    const offline = folderPaths.every((path) => !view.isMachineConnected(hostOf(path)))
    const focused = focusedFolderPath !== null && folderPaths.includes(focusedFolderPath)

    groups.push({
      key: bucket.key,
      section,
      isSpace: bucket.isSpace,
      name: bucket.isSpace ? 'Space' : folderName(primaryFolderPath),
      path: splitLocation(primaryFolderPath).path,
      folderPaths,
      primaryFolderPath,
      pinned: bucket.pinned,
      chats: openChats,
      doneCount: bucket.doneCount,
      terminalCount,
      terminalState,
      hasOpenTabs: bucket.hasOpenTabs,
      offline,
      focused,
      attentionTone: projectAttention(openChats),
      lastActivityMs
    })
  }

  const byName = (a: ProjectGroup, b: ProjectGroup) =>
    a.name.localeCompare(b.name, undefined, { sensitivity: 'base' }) || a.path.localeCompare(b.path)
  const byRecency = (a: ProjectGroup, b: ProjectGroup) => b.lastActivityMs - a.lastActivityMs || byName(a, b)

  const space = groups.find((g) => g.isSpace) ?? null
  const pinned = groups.filter((g) => g.section === 'pinned').sort(byName)
  const active = groups.filter((g) => g.section === 'active').sort(byRecency)
  const recent = groups.filter((g) => g.section === 'recent').sort(byRecency)

  const sections: { section: keyof typeof PROJECT_SECTIONS; projects: ProjectGroup[] }[] = []
  if (pinned.length) sections.push({ section: 'pinned', projects: pinned })
  if (active.length) sections.push({ section: 'active', projects: active })
  if (recent.length) sections.push({ section: 'recent', projects: recent })

  return { space, sections, all: [...(space ? [space] : []), ...pinned, ...active, ...recent] }
}
