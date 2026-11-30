// Workbench restore state is local to a desktop window or browser tab.
//
// Stores only view-local layout preferences:
// - Per-project right-pane tabs (text & diff only), split/work mode
// - Last active project
// - Open chat metadata

import {
  chatHostKey,
  generateTabId,
  newChatItemId,
  type ChatItemId,
  type DiffSource,
  type OpenItem,
  type PersistedOpenChatItem,
  type PersistedRightTab,
  type ProjectRightPane,
  type RightTab,
  type TabId
} from '$lib/features/workbench/model'
import { platform } from '$lib/platform'
import { getErrorMessage } from '$lib/utils/client-error'
import { basename, normalizeAbsolutePath, splitRemotePath } from '$lib/utils/paths'

const WEB_SESSION_KEY = 'axome:workbench:web:session:v1'
const WEB_SEED_KEY = 'axome:workbench:web:seed:v1'
const SAVE_DEBOUNCE_MS = 200
let stopped = false

interface PersistedProjectRightPane {
  tabs: PersistedRightTab[]
  splitOpen: boolean
  workMode: boolean
}

interface PersistedWorkbench {
  rightPanes: Record<string, PersistedProjectRightPane>
  openItems: PersistedOpenChatItem[]
  activeProject: string | null
}

type RestoreField = keyof PersistedWorkbench
type StoredSnapshot = Record<RestoreField, unknown>

function requireStorage(name: 'localStorage' | 'sessionStorage'): Storage {
  const storage = globalThis[name]
  if (!storage) throw new Error(`${name} is unavailable`)
  return storage
}

function desktopKey(field: RestoreField): string {
  return `axome:workbench:desktop:v1:${platform.clientId}:${field}`
}

function parseWebSnapshot(raw: string | null): StoredSnapshot {
  let parsed: Partial<StoredSnapshot> | null = null
  try {
    if (raw !== null) parsed = JSON.parse(raw)
  } catch {
    // A damaged record should not prevent restoring or saving this tab.
  }
  return {
    rightPanes: parsed?.rightPanes ?? {},
    openItems: parsed?.openItems ?? [],
    activeProject: parsed?.activeProject ?? null
  }
}

function readWebSeed(): string | null {
  try {
    return globalThis.localStorage?.getItem(WEB_SEED_KEY) ?? null
  } catch {
    return null
  }
}

function webSnapshot(session: Storage): StoredSnapshot {
  const raw = session.getItem(WEB_SESSION_KEY)
  if (raw !== null) return parseWebSnapshot(raw)

  // The snapshot itself marks this tab initialized, even when all fields are empty.
  const snapshot = parseWebSnapshot(readWebSeed())
  if (!stopped) session.setItem(WEB_SESSION_KEY, JSON.stringify(snapshot))
  return snapshot
}

function readRestoreField(field: RestoreField): unknown {
  if (platform.native) {
    const raw = globalThis.localStorage?.getItem(desktopKey(field))
    return raw ? JSON.parse(raw) : null
  }
  const session = globalThis.sessionStorage
  return session ? webSnapshot(session)[field] : null
}

function writeRestoreField<K extends RestoreField>(field: K, value: PersistedWorkbench[K], updateSeed = true): void {
  if (platform.native) {
    const storage = requireStorage('localStorage')
    const key = desktopKey(field)
    if (value === null) storage.removeItem(key)
    else storage.setItem(key, JSON.stringify(value))
    return
  }

  const session = requireStorage('sessionStorage')
  const snapshot = webSnapshot(session)
  snapshot[field] = value
  const raw = JSON.stringify(snapshot)
  session.setItem(WEB_SESSION_KEY, raw)
  // Replace the seed with this tab's whole snapshot, never merge across tabs.
  if (updateSeed) requireStorage('localStorage').setItem(WEB_SEED_KEY, raw)
}

function rightTabToPersisted(tab: RightTab): PersistedRightTab | null {
  switch (tab.kind) {
    case 'text':
      if (tab.filePath == null) return null
      return {
        kind: 'text',
        folderPath: tab.folderPath,
        filePath: tab.filePath,
        gitRef: tab.gitRef,
        refLabel: tab.refLabel,
        temporary: tab.temporary
      }
    case 'diff':
      if (tab.source.kind === 'compare' && tab.source.left.kind === 'clipboard') return null
      return {
        kind: 'diff',
        folderPath: tab.folderPath,
        source:
          tab.source.kind === 'working'
            ? { kind: 'working', staged: tab.source.staged, scopePath: tab.source.scopePath }
            : tab.source.kind === 'turn'
              ? {
                  kind: 'turn',
                  sessionId: tab.source.sessionId,
                  turnId: tab.source.turnId,
                  label: tab.source.label,
                  files: tab.source.files
                }
              : tab.source,
        initialFile: tab.initialFile,
        temporary: tab.temporary
      }
    default: {
      const _exhaustive: never = tab
      return _exhaustive
    }
  }
}

function persistedToRightTab(persisted: PersistedRightTab, id: TabId): RightTab {
  switch (persisted.kind) {
    case 'text':
      return {
        kind: 'text',
        id,
        folderPath: persisted.folderPath,
        filePath: persisted.filePath,
        fileName: basename(persisted.filePath),
        temporary: persisted.temporary,
        gitRef: persisted.gitRef,
        refLabel: persisted.refLabel
      }
    case 'diff': {
      let source: DiffSource
      switch (persisted.source.kind) {
        case 'working':
          source = {
            kind: 'working',
            staged: persisted.source.staged,
            scopePath: persisted.source.scopePath ?? null,
            revealNonce: 0
          }
          break
        case 'commit':
          source = { ...persisted.source }
          break
        case 'stash':
          source = { ...persisted.source }
          break
        case 'range':
          source = { ...persisted.source }
          break
        case 'compare':
          source = { kind: 'compare', left: persisted.source.left, right: persisted.source.right }
          break
        case 'turn':
          source = {
            kind: 'turn',
            sessionId: persisted.source.sessionId,
            turnId: persisted.source.turnId,
            label: persisted.source.label,
            files: persisted.source.files,
            revealNonce: 0
          }
          break
      }
      return {
        kind: 'diff',
        id,
        folderPath: persisted.folderPath,
        source,
        initialFile: persisted.initialFile,
        temporary: persisted.temporary
      }
    }
    default: {
      const _exhaustive: never = persisted
      return _exhaustive
    }
  }
}

function serializeRightPane(pane: ProjectRightPane): PersistedProjectRightPane {
  const tabs: PersistedRightTab[] = []
  for (const tab of pane.tabs) {
    const persisted = rightTabToPersisted(tab)
    if (persisted) tabs.push(persisted)
  }
  return {
    tabs,
    splitOpen: pane.splitOpen && tabs.length > 0,
    workMode: pane.workMode
  }
}

function deserializeRightPane(persisted: PersistedProjectRightPane): ProjectRightPane {
  const tabs: RightTab[] = []
  for (const item of persisted.tabs) {
    if (item?.kind === 'text') {
      if (typeof item.filePath !== 'string') continue
    } else if (item?.kind === 'diff') {
      if (!item.source || (item.source.kind === 'compare' && item.source.left?.kind === 'clipboard')) continue
    } else {
      continue
    }
    tabs.push(persistedToRightTab(item, generateTabId()))
  }
  return {
    tabs,
    activeTabId: tabs.at(-1)?.id ?? null,
    splitOpen: Boolean(persisted.splitOpen) && tabs.length > 0,
    workMode: Boolean(persisted.workMode)
  }
}

function persistedFolderPath(value: unknown): string | null {
  if (typeof value !== 'string' || (!value.startsWith('/') && !splitRemotePath(value))) return null
  return normalizeAbsolutePath(value)
}

export function loadRightPanes(): Record<string, ProjectRightPane> {
  try {
    const parsed = readRestoreField('rightPanes')
    if (!parsed || typeof parsed !== 'object') return {}
    const result: Record<string, ProjectRightPane> = {}
    for (const [key, value] of Object.entries(parsed as Record<string, unknown>)) {
      if (!value || typeof value !== 'object') continue
      const entry = value as Partial<PersistedProjectRightPane>
      if (!Array.isArray(entry.tabs)) continue
      // Old scoped snapshots used `host:/path`; the tab path also disambiguates a remote named `local`.
      const legacy = /^([^:]+):(\/.*)$/s.exec(key)
      const path =
        persistedFolderPath(key) ??
        (legacy
          ? (persistedFolderPath(entry.tabs[0]?.folderPath) ??
            normalizeAbsolutePath(legacy[1] === 'local' ? legacy[2] : `axome://${legacy[1]}${legacy[2]}`))
          : null)
      if (!path) continue
      result[path] = deserializeRightPane({
        tabs: entry.tabs,
        splitOpen: Boolean(entry.splitOpen),
        workMode: Boolean(entry.workMode)
      })
    }
    return result
  } catch {
    return {}
  }
}

function debouncedWriter<T>(label: string, writeNow: (value: T) => void) {
  let pending: (() => T) | undefined
  let timer: ReturnType<typeof setTimeout> | undefined

  function cancelTimer(): void {
    clearTimeout(timer)
    timer = undefined
  }

  function discard(): void {
    cancelTimer()
    pending = undefined
  }

  function flush(): void {
    cancelTimer()
    const produce = pending
    if (!produce) return
    try {
      writeNow(produce())
      pending = undefined
    } catch (error) {
      throw new Error(`Could not save ${label}: ${getErrorMessage(error)}`, { cause: error })
    }
  }

  function save(produce: () => T): void {
    if (stopped) return
    cancelTimer()
    pending = produce
    timer = setTimeout(() => {
      try {
        flush()
      } catch (error) {
        console.warn(error)
      }
    }, SAVE_DEBOUNCE_MS)
  }

  return { save, flush, discard }
}

function isChatItemId(value: unknown): value is ChatItemId {
  return typeof value === 'string' && value.startsWith('chat:') && value.length > 'chat:'.length
}

export function loadOpenItems(): PersistedOpenChatItem[] {
  try {
    const parsed = readRestoreField('openItems')
    if (!Array.isArray(parsed)) return []
    const items: PersistedOpenChatItem[] = []
    const seenHosts = new Set<string>()
    const seenIds = new Set<ChatItemId>()
    let migrated = false
    for (const entry of parsed as Partial<PersistedOpenChatItem>[]) {
      if (!entry || entry.kind !== 'chat' || typeof entry.sessionId !== 'string' || !entry.sessionId) continue
      const folderPath = persistedFolderPath(entry.folderPath)
      if (!folderPath) continue
      const hostKey = chatHostKey(folderPath, entry.sessionId)
      if (seenHosts.has(hostKey)) continue
      seenHosts.add(hostKey)

      let key = entry.key
      if (!isChatItemId(key) || seenIds.has(key)) {
        key = newChatItemId()
        migrated = true
      }
      seenIds.add(key)
      items.push({
        kind: 'chat',
        key,
        folderPath,
        sessionId: entry.sessionId,
        title: typeof entry.title === 'string' && entry.title.trim() ? entry.title : 'Untitled Chat',
        ...(entry.isChild === true ? { isChild: true } : {})
      })
    }
    if (migrated && !stopped) {
      // Give old scoped records an ID once without changing another browser tab's seed on read.
      try {
        writeRestoreField('openItems', items, false)
      } catch (error) {
        console.warn('Failed to save migrated open items:', error)
      }
    }
    return items
  } catch {
    return []
  }
}

function writeOpenItemsNow(items: readonly OpenItem[]): void {
  const serialized: PersistedOpenChatItem[] = []
  for (const item of items) {
    if (item.kind !== 'chat' || !item.sessionId) continue
    serialized.push({ ...item, sessionId: item.sessionId })
  }
  writeRestoreField('openItems', serialized)
}

function writeRightPanesNow(panes: Record<string, ProjectRightPane>): void {
  const serialized: Record<string, PersistedProjectRightPane> = {}
  for (const [key, pane] of Object.entries(panes)) {
    const entry = serializeRightPane(pane)
    if (entry.tabs.length > 0 || entry.workMode) {
      serialized[key] = entry
    }
  }
  writeRestoreField('rightPanes', serialized)
}

const rightPanesWriter = debouncedWriter('right panes', writeRightPanesNow)
const openItemsWriter = debouncedWriter('open items', writeOpenItemsNow)

export const saveRightPanes = rightPanesWriter.save
export const saveOpenItems = openItemsWriter.save

export function flushWorkbench(): void {
  const errors: unknown[] = []
  for (const writer of [rightPanesWriter, openItemsWriter]) {
    try {
      writer.flush()
    } catch (error) {
      errors.push(error)
    }
  }
  if (errors.length === 1) throw errors[0]
  if (errors.length > 1) throw new AggregateError(errors, errors.map(getErrorMessage).join('\n'))
}

export function stopWorkbenchPersistence(): void {
  stopped = true
  rightPanesWriter.discard()
  openItemsWriter.discard()
}

export function loadLastActiveProject(): string | null {
  try {
    const saved = readRestoreField('activeProject')
    // Accept the prior shape only from the existing per-client storage.
    return persistedFolderPath(saved && typeof saved === 'object' && 'folderPath' in saved ? saved.folderPath : saved)
  } catch {
    return null
  }
}

export function saveLastActiveProject(folderPath: string | null): void {
  if (stopped) return
  try {
    writeRestoreField('activeProject', folderPath)
  } catch (error) {
    console.warn('Failed to save active project:', error)
  }
}
