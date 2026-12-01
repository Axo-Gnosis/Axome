// Workbench model — shared types and pure helpers.
//
// Keep this module free of Svelte runes and side effects so persistence
// and feature services can depend on workbench shapes without importing
// the state store itself.

import type { OpenChatItem } from '$lib/features/chat/identity'
import type { OpenItem } from '$lib/features/sessions/openItem'
import type { TerminalStatus } from '$lib/features/terminal/behaviors'
import type { TerminalDescriptor } from '$lib/features/terminal/identity'
import type { DiskTarget, SnapshotTarget, TextTarget } from './document'

export { textTargetName } from './document'

export {
  chatHostKey,
  meaningfulChatTitle,
  newChatItemId,
  type ChatItemId,
  type OpenChatItem
} from '$lib/features/chat/identity'
export type { OpenItem } from '$lib/features/sessions/openItem'

export type TabId = string

export function generateTabId(): TabId {
  return `tab-${crypto.randomUUID()}`
}

export type MainSurface = OpenItem | { kind: 'fresh-install' } | { kind: 'pick-project' }

export type PersistedOpenChatItem = OpenChatItem & { sessionId: string }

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

export interface TurnDiffFile {
  path: string
  created: boolean
  beforeSha: string | null
  afterSha: string
  binary: boolean
  omitted: boolean
  additions: number | null
  deletions: number | null
  unfinished: boolean
}

export interface TurnDiffSource {
  kind: 'turn'
  sessionId: string
  turnId: string
  label: string
  files: TurnDiffFile[]
  revealNonce: number
}

function compareSidesEqual(a: CompareSide, b: CompareSide): boolean {
  return a.kind === 'file' ? b.kind === 'file' && a.path === b.path : b.kind === 'clipboard' && a.content === b.content
}

export type DiffSource =
  WorkingDiffSource | CommitDiffSource | StashDiffSource | RangeDiffSource | CompareDiffSource | TurnDiffSource

export type OpenDiffSource =
  | Omit<WorkingDiffSource, 'revealNonce'>
  | CommitDiffSource
  | StashDiffSource
  | RangeDiffSource
  | CompareDiffSource
  | Omit<TurnDiffSource, 'revealNonce'>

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
    case 'turn': {
      const other = b as TurnDiffSource
      return a.sessionId === other.sessionId && a.turnId === other.turnId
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
  /** Disk path of this tab's native claim; not saved in the layout. */
  claimPath?: string
  temporary: boolean
}

export interface TerminalTab extends TabBase, TerminalDescriptor {
  temporary: false
  /** Reported by the attached stream; never persisted. */
  status: TerminalStatus
  exitCode: number | null
}

export type RightTab = TextTab | DiffTab | TerminalTab

export type PersistedRightTab = { folderPath: string } & (
  | { kind: 'text'; target: DiskTarget | SnapshotTarget; temporary: boolean }
  | TerminalDescriptor
  | {
      kind: 'diff'
      source: PersistedDiffSource
      initialFile: string | null
      temporary: boolean
    }
)

export interface ProjectRightPane {
  tabs: RightTab[]
  activeTabId: TabId | null
  splitOpen: boolean
  workMode: boolean
}
