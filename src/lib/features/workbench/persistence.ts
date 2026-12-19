// Workbench restore state is local to a desktop window or browser tab.
//
// Stores only view-local layout preferences:
// - Per-folder right-pane tabs, split/work mode
// - Last chat with a transcript

import {
  generateTabId,
  type ChatDiffFile,
  type CompareFileSide,
  type DiffSource,
  type PersistedRightTab,
  type ProjectRightPane,
  type RightTab
} from '$lib/features/workbench/model'
import { platform } from '$lib/platform'
import { getErrorMessage } from '$lib/utils/client-error'
import { locationKey, splitLocation } from '$lib/utils/location'
import {
  isAbsoluteDocumentPath,
  isRelativeDocumentPath,
  projectDiskTarget,
  textTargetName,
  type DiskTarget,
  type SnapshotTarget
} from './document'

const WEB_SESSION_KEY = 'axome:workbench:web:session:v1'
const WEB_SEED_KEY = 'axome:workbench:web:seed:v1'
const SAVE_DEBOUNCE_MS = 200
let stopped = false

interface PersistedProjectRightPane {
  tabs: PersistedRightTab[]
  activeIndex: number | null
  splitOpen: boolean
  workMode: boolean
}

interface LastChat {
  folderPath: string
  sessionId: string
  rootSessionId?: string
}

interface PersistedWorkbench {
  rightPanes: Record<string, PersistedProjectRightPane>
  lastChat: LastChat | null
}

type RestoreField = keyof PersistedWorkbench
type StoredSnapshot = Record<RestoreField, unknown>

function requireStorage(name: 'localStorage' | 'sessionStorage'): Storage {
  const storage = globalThis[name]
  if (!storage) throw new Error(`${name} is unavailable`)
  return storage
}

function desktopKey(field: RestoreField | 'openItems' | 'activeProject'): string {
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
    lastChat: parsed?.lastChat ?? null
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

function writeRestoreField<K extends RestoreField>(field: K, value: PersistedWorkbench[K]): void {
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
  requireStorage('localStorage').setItem(WEB_SEED_KEY, raw)
}

function rightTabToPersisted(tab: RightTab): PersistedRightTab | null {
  switch (tab.kind) {
    case 'text':
      return tab.target.kind === 'untitled'
        ? null
        : {
            kind: 'text',
            folderPath: tab.folderPath,
            target: tab.target,
            temporary: tab.temporary
          }
    case 'terminal': {
      const { folderPath, runId, terminalKind, label, preset, taskId } = tab
      return { kind: 'terminal', folderPath, runId, terminalKind, label, preset, taskId }
    }
    case 'diff':
      if (tab.source.kind === 'compare' && tab.source.left.kind === 'clipboard') return null
      return {
        kind: 'diff',
        folderPath: tab.folderPath,
        source:
          tab.source.kind === 'working'
            ? { kind: 'working', staged: tab.source.staged, scopePath: tab.source.scopePath }
            : tab.source.kind === 'chat'
              ? {
                  kind: 'chat',
                  sessionId: tab.source.sessionId,
                  scope: tab.source.scope,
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

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
}

function isFileSide(value: unknown): value is CompareFileSide {
  return isRecord(value) && value.kind === 'file' && typeof value.path === 'string'
}

function isCount(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0
}

function isChatBlob(value: unknown): boolean {
  return isRecord(value) && typeof value.sessionId === 'string' && typeof value.sha === 'string'
}

function isChatDiffFile(value: unknown): value is ChatDiffFile {
  return (
    isRecord(value) &&
    typeof value.path === 'string' &&
    (value.status === 'added' || value.status === 'modified' || value.status === 'deleted') &&
    (value.before === null || isChatBlob(value.before)) &&
    (value.after === null || isChatBlob(value.after)) &&
    (value.note === null || value.note === 'binary' || value.note === 'tooLarge' || value.note === 'noDiff') &&
    (value.additions === null || isCount(value.additions)) &&
    (value.deletions === null || isCount(value.deletions)) &&
    typeof value.unfinished === 'boolean'
  )
}

function decodeDiffSource(value: unknown): DiffSource | null {
  if (!isRecord(value)) return null
  switch (value.kind) {
    case 'working': {
      const { staged, scopePath } = value
      return typeof staged === 'boolean' && (scopePath == null || typeof scopePath === 'string')
        ? { kind: 'working', staged, scopePath: scopePath ?? null, revealNonce: 0 }
        : null
    }
    case 'commit': {
      const { commitHash, shortHash, message } = value
      return typeof commitHash === 'string' && typeof shortHash === 'string' && typeof message === 'string'
        ? { kind: 'commit', commitHash, shortHash, message }
        : null
    }
    case 'stash': {
      const { stashIndex, message } = value
      return isCount(stashIndex) && typeof message === 'string' ? { kind: 'stash', stashIndex, message } : null
    }
    case 'range': {
      const { base, baseLabel, target, targetLabel } = value
      return typeof base === 'string' &&
        typeof baseLabel === 'string' &&
        (target === null || typeof target === 'string') &&
        typeof targetLabel === 'string'
        ? { kind: 'range', base, baseLabel, target, targetLabel }
        : null
    }
    case 'compare': {
      const { left, right } = value
      // Clipboard comparisons are not persisted.
      return isFileSide(left) && isFileSide(right) ? { kind: 'compare', left, right } : null
    }
    case 'chat': {
      const { sessionId, scope, label, files } = value
      return typeof sessionId === 'string' &&
        typeof scope === 'string' &&
        typeof label === 'string' &&
        Array.isArray(files) &&
        files.every(isChatDiffFile)
        ? { kind: 'chat', sessionId, scope, label, files, revealNonce: 0 }
        : null
    }
    default:
      return null
  }
}

function decodeTextTarget(value: Record<string, unknown>, folderPath: string): DiskTarget | SnapshotTarget | null {
  if ('target' in value) {
    const { target } = value
    if (!isRecord(target)) return null
    if (target.kind === 'disk') {
      return isAbsoluteDocumentPath(target.path) && textTargetName({ kind: 'disk', path: target.path })
        ? { kind: 'disk', path: target.path }
        : null
    }
    if (target.kind !== 'snapshot') return null
    return decodeSnapshot(target)
  }
  // Previous layouts stored a path always relative to the pane, optionally at a revision.
  if (!isRelativeDocumentPath(value.filePath)) return null
  if (value.gitRef !== undefined) return decodeSnapshot(value)
  return value.refLabel === undefined ? projectDiskTarget(folderPath, value.filePath) : null
}

function decodeSnapshot(value: Record<string, unknown>): SnapshotTarget | null {
  const { filePath, gitRef, refLabel } = value
  if (
    !isRelativeDocumentPath(filePath) ||
    typeof gitRef !== 'string' ||
    !gitRef ||
    (refLabel !== undefined && typeof refLabel !== 'string')
  )
    return null
  return { kind: 'snapshot', filePath, gitRef, refLabel }
}

function decodeRightTab(value: unknown): RightTab | null {
  if (!isRecord(value)) return null
  const folderPath = persistedFolderPath(value.folderPath)
  if (!folderPath) return null
  const temporary = value.temporary === true
  switch (value.kind) {
    case 'text': {
      const target = decodeTextTarget(value, folderPath)
      return target ? { kind: 'text', id: generateTabId(), folderPath, target, temporary } : null
    }
    case 'terminal': {
      const { terminalKind, runId, label, preset, taskId } = value
      if (typeof runId !== 'string' || !runId || typeof label !== 'string') return null
      const shell = terminalKind === 'shell' && taskId === null && (preset === null || typeof preset === 'string')
      const task = terminalKind === 'task' && preset === null && typeof taskId === 'string' && taskId !== ''
      if (!shell && !task) return null
      return {
        kind: 'terminal',
        id: generateTabId(),
        folderPath,
        runId,
        label,
        terminalKind: shell ? 'shell' : 'task',
        preset: preset as string | null,
        taskId: taskId as string | null,
        temporary: false,
        status: 'unknown',
        exitCode: null
      }
    }
    case 'diff': {
      const source = decodeDiffSource(value.source)
      const initialFile = value.initialFile ?? null
      return source && (initialFile === null || typeof initialFile === 'string')
        ? { kind: 'diff', id: generateTabId(), folderPath, source, initialFile, temporary }
        : null
    }
    default:
      return null
  }
}

function serializeRightPane(pane: ProjectRightPane): PersistedProjectRightPane {
  const tabs: PersistedRightTab[] = []
  let activeIndex: number | null = null
  for (const tab of pane.tabs) {
    const persisted = rightTabToPersisted(tab)
    if (!persisted) continue
    if (tab.id === pane.activeTabId) activeIndex = tabs.length
    tabs.push(persisted)
  }
  return {
    tabs,
    activeIndex,
    splitOpen: pane.splitOpen && tabs.length > 0,
    workMode: pane.workMode
  }
}

function persistedFolderPath(value: unknown): string | null {
  if (typeof value !== 'string') return null
  const path = splitLocation(value).path === '/' ? value : value.replace(/\/$/, '')
  return isAbsoluteDocumentPath(path) ? path : null
}

export function loadRightPanes(): Record<string, ProjectRightPane> {
  try {
    const parsed = readRestoreField('rightPanes')
    if (!isRecord(parsed)) return {}
    const result: Record<string, ProjectRightPane> = {}
    for (const [key, value] of Object.entries(parsed)) {
      if (!isRecord(value) || !Array.isArray(value.tabs)) continue
      const storedTabs: unknown[] = value.tabs
      const firstTab = storedTabs[0]
      // Old scoped snapshots used `host:/path`; the tab path also disambiguates a remote named `local`.
      const legacy = /^([^:]+):(\/.*)$/s.exec(key)
      const path =
        persistedFolderPath(key) ??
        (legacy
          ? ((isRecord(firstTab) ? persistedFolderPath(firstTab.folderPath) : null) ??
            persistedFolderPath(locationKey(legacy[1] === 'local' ? null : legacy[1], legacy[2])))
          : null)
      if (!path) continue
      const decoded = storedTabs.map((entry) => {
        const tab = decodeRightTab(entry)
        return tab?.folderPath === path ? tab : null
      })
      const tabs = decoded.filter((tab) => tab !== null)
      result[path] = {
        tabs,
        activeTabId: (isCount(value.activeIndex) ? decoded[value.activeIndex]?.id : null) ?? tabs.at(-1)?.id ?? null,
        splitOpen: Boolean(value.splitOpen) && tabs.length > 0,
        workMode: Boolean(value.workMode)
      }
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

export const saveRightPanes = rightPanesWriter.save
export const flushWorkbench = rightPanesWriter.flush

export function stopWorkbenchPersistence(): void {
  stopped = true
  rightPanesWriter.discard()
}

function removeObsoleteFields(): void {
  if (platform.native) {
    for (const field of ['openItems', 'activeProject'] as const) globalThis.localStorage?.removeItem(desktopKey(field))
    return
  }
  for (const [name, key] of [
    ['sessionStorage', WEB_SESSION_KEY],
    ['localStorage', WEB_SEED_KEY]
  ] as const) {
    const storage = globalThis[name]
    const raw = storage?.getItem(key)
    if (raw && (raw.includes('"openItems"') || raw.includes('"activeProject"'))) {
      storage.setItem(key, JSON.stringify(parseWebSnapshot(raw)))
    }
  }
}

export function loadLastChat(): LastChat | null {
  try {
    if (!stopped) removeObsoleteFields()
    const saved = readRestoreField('lastChat')
    if (!isRecord(saved) || typeof saved.sessionId !== 'string' || !saved.sessionId) return null
    const folderPath = persistedFolderPath(saved.folderPath)
    if (!folderPath) return null
    const chat: LastChat = { folderPath, sessionId: saved.sessionId }
    if (typeof saved.rootSessionId === 'string' && saved.rootSessionId) chat.rootSessionId = saved.rootSessionId
    return chat
  } catch {
    return null
  }
}

export function saveLastChat(chat: LastChat | null): void {
  if (stopped) return
  try {
    writeRestoreField('lastChat', chat)
  } catch (error) {
    console.warn('Failed to save last chat:', error)
  }
}
