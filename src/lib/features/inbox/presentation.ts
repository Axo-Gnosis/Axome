import { isUnread, type InboxItem } from './items'

export type RowKind =
  | 'offline'
  | 'done'
  | 'question'
  | 'review'
  | 'artifact'
  | 'failed'
  | 'interrupted'
  | 'reply'
  | 'updated'
  | 'agents'
  | 'command'
  | 'working'
  | 'idle'

export interface RowDescription {
  kind: RowKind
  label: string
  detail: string | null
}

export function isWaitingRow(kind: RowKind): boolean {
  return kind === 'question' || kind === 'review' || kind === 'artifact'
}

export function isDefaultBranch(branch: string | null | undefined): boolean {
  return !branch || branch === 'main' || branch === 'master'
}

export function describeRow(item: InboxItem): RowDescription {
  if (item.offline) return { kind: 'offline', label: 'Offline', detail: null }
  if (item.done) return { kind: 'done', label: 'Done', detail: null }

  const { summary, lastRun } = item
  if (summary.pendingQuestions !== null) {
    const count = summary.pendingQuestions
    const label = count === 0 ? 'Input needed' : count === 1 ? 'Question' : jobs(count, 'question')
    return { kind: 'question', label, detail: summary.waitingAgentText }
  }
  if (summary.pendingReviews) return { kind: 'review', label: 'Review', detail: summary.waitingAgentText }
  if (summary.pendingArtifactApprovals > 0) {
    return { kind: 'artifact', label: 'Approve publish', detail: summary.waitingAgentText ?? null }
  }

  const unread = isUnread(item)
  if (!unread && summary.tone === 'working') {
    if (summary.activeChildren) return { kind: 'agents', label: jobs(summary.activeChildren, 'subagent'), detail: null }
    if (summary.activeCommands)
      return {
        kind: 'command',
        label: summary.activeCommands === 1 ? 'Command' : jobs(summary.activeCommands, 'command'),
        detail: null
      }
    return { kind: 'working', label: 'Working', detail: null }
  }

  // The unread flag can arrive before the index catches up. Never quote a different run.
  const run = item.unseenRunId === null || lastRun?.runId === item.unseenRunId ? lastRun : null
  if (run?.outcome === 'failed') return { kind: 'failed', label: 'Failed', detail: run.detail }
  if (run?.outcome === 'interrupted') return { kind: 'interrupted', label: 'Interrupted', detail: run.detail }
  if (unread) {
    if (run?.outcome === 'done' && run.detail) return { kind: 'reply', label: 'New reply', detail: run.detail }
    return { kind: 'updated', label: 'Updated', detail: null }
  }
  return { kind: 'idle', label: 'Idle', detail: null }
}

/** A local, default-branch, idle chat collapses to a single line. */
export function rowNeedsSecondLine(
  item: InboxItem,
  reason: RowDescription,
  branch: string | null | undefined
): boolean {
  return item.remote || !isDefaultBranch(branch) || reason.kind !== 'idle'
}

function jobs(count: number, noun: string): string {
  return `${count > 99 ? '99+' : count} ${noun}${count === 1 ? '' : 's'}`
}

/** The row has room for one reason; the tooltip and accessible name give the full state. */
export function statusText(item: InboxItem, { kind, label }: RowDescription): string {
  const parts = [isUnread(item) && 'Unread', label]
  const { summary } = item
  if (!item.offline && !item.done) {
    if (kind === 'question' && summary.pendingReviews) parts.push('Review')
    if ((kind === 'question' || kind === 'review') && summary.pendingArtifactApprovals > 0)
      parts.push('Approve publish')
    if (kind !== 'agents' && summary.activeChildren) parts.push(jobs(summary.activeChildren, 'subagent'))
    if (kind !== 'command' && summary.activeCommands) parts.push(jobs(summary.activeCommands, 'command'))
  }
  return parts.filter(Boolean).join(' · ')
}
