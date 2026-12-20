import { isUnread, needsAttention, type InboxItem } from './items'

/** Fixed row heights; only Chats, Working and Done virtualize. Attention rows size to their preview. */
export const rowHeight = { regular: 46, compact: 26, search: 64 } as const
export type RowVariant = 'attention' | keyof typeof rowHeight

/** Pinned is a section, not a presentation: its rows can have different heights. */
export function rowVariant(item: InboxItem, searching: boolean): RowVariant {
  if (searching) return 'search'
  if (item.done) return 'compact'
  return needsAttention(item) ? 'attention' : 'regular'
}

type RowKind =
  | 'offline'
  | 'done'
  | 'question'
  | 'review'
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

function jobs(count: number, noun: string): string {
  return `${count > 99 ? '99+' : count} ${noun}${count === 1 ? '' : 's'}`
}

/** The row has room for one reason; the tooltip and accessible name give the full state. */
export function statusText(item: InboxItem, { kind, label }: RowDescription): string {
  const parts = [item.pinned && 'Pinned', isUnread(item) && 'Unread', label]
  const { summary } = item
  if (!item.offline && !item.done) {
    if (kind === 'question' && summary.pendingReviews) parts.push('Review')
    if (kind !== 'agents' && summary.activeChildren) parts.push(jobs(summary.activeChildren, 'subagent'))
    if (kind !== 'command' && summary.activeCommands) parts.push(jobs(summary.activeCommands, 'command'))
  }
  return parts.filter(Boolean).join(' · ')
}
