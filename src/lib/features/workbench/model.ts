// Workbench model — shared types and pure helpers.
//
// Keep this module free of Svelte runes and side effects so persistence
// and feature services can depend on workbench shapes without importing
// the state store itself.

import type { ChatItemId } from '$lib/features/chat/identity'
import type { TerminalStatus } from '$lib/features/terminal/behaviors'
import type { TerminalDescriptor } from '$lib/features/terminal/identity'
import type { ChatBlob, ChatFileChange } from '$lib/types/backend'
import type { HostId } from '$lib/utils/location'
import type { DiskTarget, SnapshotTarget, TextTarget } from './document'

export type TabId = string

export function generateTabId(): TabId {
  return `tab-${crypto.randomUUID()}`
}

interface TabBase {
  id: TabId
  /** Canonical absolute folder this right-pane tab belongs to. */
  folderPath: string
}

export interface WorkingDiffSource {
  kind: 'working'
  staged: boolean
  scopePath: string | null
  revealNonce: number
}

export interface CommitDiffSource {
  kind: 'commit'
  commitHash: string
  shortHash: string
  message: string
}

export interface StashDiffSource {
  kind: 'stash'
  stashIndex: number
  message: string
}

export interface RangeDiffSource {
  kind: 'range'
  base: string
  baseLabel: string
  target: string | null
  targetLabel: string
}

/** A file in the compare tab's own folder; folder-relative like every persisted path. */
export interface CompareFileSide {
  kind: 'file'
  path: string
}

export interface CompareClipboardSide {
  kind: 'clipboard'
  content: string
}

export type CompareSide = CompareFileSide | CompareClipboardSide

export interface CompareDiffSource {
  kind: 'compare'
  left: CompareSide
  right: CompareFileSide
}

/** One file of what a chat changed: both sides as snapshot blobs, or why there is no diff. */
export interface ChatDiffFile {
  path: string
  status: ChatFileChange['status']
  before: ChatBlob | null
  after: ChatBlob | null
  note: 'binary' | 'tooLarge' | 'noDiff' | null
  additions: number | null
  deletions: number | null
  unfinished: boolean
}

export interface ChatDiffSource {
  kind: 'chat'
  sessionId: string
  /** A turn id, or `session` for the whole chat. */
  scope: string
  label: string
  files: ChatDiffFile[]
  revealNonce: number
}

function compareSidesEqual(a: CompareSide, b: CompareSide): boolean {
  return a.kind === 'file' ? b.kind === 'file' && a.path === b.path : b.kind === 'clipboard' && a.content === b.content
}

export type DiffSource =
  WorkingDiffSource | CommitDiffSource | StashDiffSource | RangeDiffSource | CompareDiffSource | ChatDiffSource

export type OpenDiffSource =
  | Omit<WorkingDiffSource, 'revealNonce'>
  | CommitDiffSource
  | StashDiffSource
  | RangeDiffSource
  | CompareDiffSource
  | Omit<ChatDiffSource, 'revealNonce'>

export type PersistedDiffSource =
  { kind: 'working'; staged: boolean; scopePath?: string | null } | Exclude<OpenDiffSource, { kind: 'working' }>

export function diffSourcesEqual(a: DiffSource, b: DiffSource): boolean {
  if (a.kind !== b.kind) return false
  switch (a.kind) {
    case 'working':
      return a.staged === (b as WorkingDiffSource).staged && a.scopePath === (b as WorkingDiffSource).scopePath
    case 'commit':
      return a.commitHash === (b as CommitDiffSource).commitHash
    case 'stash':
      return a.stashIndex === (b as StashDiffSource).stashIndex
    case 'range': {
      const other = b as RangeDiffSource
      return a.base === other.base && a.target === other.target
    }
    case 'compare': {
      const other = b as CompareDiffSource
      return compareSidesEqual(a.left, other.left) && compareSidesEqual(a.right, other.right)
    }
    case 'chat': {
      const other = b as ChatDiffSource
      return a.sessionId === other.sessionId && a.scope === other.scope
    }
    default: {
      const _exhaustive: never = a
      return _exhaustive
    }
  }
}

export interface DiffTab extends TabBase {
  kind: 'diff'
  source: DiffSource
  initialFile: string | null
  temporary: boolean
}

export interface TextTab extends TabBase {
  kind: 'text'
  target: TextTarget
  temporary: boolean
}

export interface TerminalTab extends TabBase, TerminalDescriptor {
  temporary: false
  /** Reported by the attached stream; never persisted. */
  status: TerminalStatus
  exitCode: number | null
}

export interface AgentChatTab extends TabBase {
  kind: 'agentChat'
  /** Child agent session ID displayed in this side-chat tab. */
  sessionId: string
  /** Owning root session ID for cleanup and migration. */
  rootSessionId: string
  /** Short display label for the tab strip (e.g. `auth`, `spec`). */
  label: string
  temporary: false
}

export interface BrowserTab extends TabBase {
  kind: 'browser'
  url: string
  title: string
  /** Optional logical display URL (e.g. `local://mockup.html`) preserved alongside the resolved `file://` URL. */
  displayUrl?: string
  /** Actual host of a `file://` document when opened from a cross-host file tab; defaults to `hostOf(folderPath)`. */
  fileHost?: HostId | null
  /** Ephemeral counter incremented when re-activating a `file://` tab so disk edits reload. */
  reloadNonce?: number
  temporary: false
}

export type RightTab = TextTab | DiffTab | TerminalTab | AgentChatTab | BrowserTab

/** Registry key for side-pane agent chat tabs, distinct from main open chat items. */
export function agentChatEntryKey(folderPath: string, sessionId: string): ChatItemId {
  return `agent-tab:${folderPath}\0${sessionId}` as ChatItemId
}

/** Whether a right-pane tab belongs to a chat (usable even when its folder is missing). */
export function isChatScopedTab(tab: RightTab | null): boolean {
  if (!tab) return false
  return tab.kind === 'agentChat' || (tab.kind === 'diff' && tab.source.kind === 'chat')
}

export type PersistedRightTab = { folderPath: string } & (
  | { kind: 'text'; target: DiskTarget | SnapshotTarget; temporary: boolean }
  | TerminalDescriptor
  | {
      kind: 'diff'
      source: PersistedDiffSource
      initialFile: string | null
      temporary: boolean
    }
  | { kind: 'agentChat'; sessionId: string; rootSessionId: string; label: string; temporary: false }
  | {
      kind: 'browser'
      url: string
      title: string
      displayUrl?: string
      fileHost?: HostId | null
      temporary: false
    }
)

export type PaneLayout = 'chat' | 'split' | 'tabs'

export interface RightPane {
  tabs: RightTab[]
  activeTabId: TabId | null
  /** Whether only the chat shows, chat and tabs share the workspace, or tabs fill it. Only applies while tabs are open. */
  layout: PaneLayout
}
