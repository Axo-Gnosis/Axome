import type { ChatDiffFile } from '$lib/features/workbench/model'
import type { ChatChangeGroup, ChatFileChange } from '$lib/types/backend'
import { displayFilePath } from './elements/tool/payload'
import type { Turn } from './turns'

export type ChangeNote = NonNullable<ChatDiffFile['note']>

/** One group per turn that made tool calls: the assistant entries a change can be anchored to. */
export function changeGroups(turns: Turn[]): ChatChangeGroup[] {
  const groups: ChatChangeGroup[] = []
  for (const turn of turns) {
    const entries = new Set<string>()
    for (const step of turn.steps) if (step.kind === 'tool' && step.entryId !== null) entries.add(step.entryId)
    if (entries.size > 0) groups.push({ id: turn.id, entries: [...entries] })
  }
  return groups
}

/** Why a change has no diff to show; null when it has one. */
export function changeNote(file: ChatFileChange): ChangeNote | null {
  if (file.binary) return 'binary'
  if (file.omitted) return 'tooLarge'
  const uncaptured =
    (file.status !== 'added' && file.before === null) || (file.status !== 'deleted' && file.after === null)
  return uncaptured ? 'noDiff' : null
}

/** What clicking a changed file opens: its diff, the file itself when there is no diff, or nothing when it is also gone. */
export function changeOpens(file: ChatFileChange): 'diff' | 'file' | null {
  if (changeNote(file) === null) return 'diff'
  return file.status === 'deleted' ? null : 'file'
}

/**
 * The path a change is listed under. A scheme URL is shown only when `sessionId` itself wrote the
 * file's latest state: a descendant's `local://` URL names a different file in this session.
 */
export function changeDisplayPath(file: ChatFileChange, folderPath: string, sessionId: string | null): string {
  const own = (file.after ?? file.before)?.sessionId === sessionId
  return (own ? file.url : null) ?? displayFilePath(file.path, folderPath)
}

export function summarizeChanges(files: ChatFileChange[]): {
  additions: number
  deletions: number
  hasUnknownCounts: boolean
  unfinished: number
} {
  let additions = 0
  let deletions = 0
  let hasUnknownCounts = false
  let unfinished = 0
  for (const file of files) {
    if (file.unfinished) unfinished += 1
    if (file.additions === null || file.deletions === null) {
      hasUnknownCounts = true
    } else {
      additions += file.additions
      deletions += file.deletions
    }
  }
  return { additions, deletions, hasUnknownCounts, unfinished }
}

/** Rows for a chat diff tab. */
export function chatDiffFiles(files: ChatFileChange[], folderPath: string, sessionId: string): ChatDiffFile[] {
  return files.map((file) => ({
    path: changeDisplayPath(file, folderPath, sessionId),
    status: file.status,
    before: file.before,
    after: file.after,
    note: changeNote(file),
    additions: file.additions,
    deletions: file.deletions,
    unfinished: file.unfinished
  }))
}
