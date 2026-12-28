import { teamDisplayName, teamKey, type TeamRosterGroup } from '$lib/features/chat/agentRoster'
import { getReceiptStatus, type BoardStore } from '$lib/features/chat/board.svelte'
import type { ChatBoardMessage, ChatBoardMessageKind } from '$lib/types/backend'

const SPEAKER_HUES = ['text-accent', 'text-info', 'text-success', 'text-warning', 'text-purple', 'text-teal'] as const

export function speakerColor(key: string): string {
  let hash = 0
  for (let i = 0; i < key.length; i++) hash = (hash * 31 + key.charCodeAt(i)) | 0
  return SPEAKER_HUES[Math.abs(hash) % SPEAKER_HUES.length]
}

export function isLongText(text: string): boolean {
  if (text.length > 220) return true
  let lines = 1
  for (let i = 0; i < text.length; i++) {
    if (text.charCodeAt(i) === 10 && ++lines > 4) return true
  }
  return false
}

export function kindBadge(kind: ChatBoardMessageKind): { label: string; cls: string } | null {
  switch (kind) {
    case 'task':
      return { label: 'task', cls: 'bg-surface text-muted' }
    case 'steer':
      return { label: 'steer', cls: 'bg-accent-bg text-accent' }
    case 'followUp':
      return { label: 'wake', cls: 'bg-accent-bg text-accent' }
    case 'result':
      return { label: 'result', cls: 'bg-success-bg text-success' }
    case 'broadcast':
      return { label: 'board', cls: 'bg-accent-bg text-accent' }
    case 'note':
      return { label: 'note', cls: 'bg-surface text-muted' }
    case 'message':
      return null
  }
}

export function targetLabel(msg: ChatBoardMessage): string {
  if (msg.scope.kind === 'team') {
    return `#${teamDisplayName(msg.scope)}`
  }
  if (msg.kind === 'broadcast' && msg.wake.length === 0) {
    return 'all'
  }
  if (msg.kind === 'result' && msg.recipients.length === 0) return 'you'
  if (msg.recipients.length === 0) return 'board'
  if (msg.recipients.length <= 3) {
    return msg.recipients.map((r) => r.label).join(', ')
  }
  return `${msg.recipients
    .slice(0, 2)
    .map((r) => r.label)
    .join(', ')} +${msg.recipients.length - 2}`
}

export function replyTargetFor(
  msg: ChatBoardMessage,
  rootSessionId: string | null
): { id: string; label: string } | null {
  if (msg.scope.kind === 'team') {
    return { id: teamKey(msg.scope), label: `!${teamDisplayName(msg.scope)}` }
  }
  if (msg.from.kind === 'agent' && msg.from.sessionId !== rootSessionId) {
    return { id: msg.from.sessionId, label: `!${msg.from.label}` }
  }
  const single = msg.recipients.length === 1 ? msg.recipients[0] : null
  if (single && single.sessionId !== rootSessionId) {
    return { id: single.sessionId, label: `!${single.label}` }
  }
  return null
}

export function deliverySummary(store: BoardStore | undefined, msg: ChatBoardMessage): string | null {
  if (!store || msg.from.kind !== 'user' || msg.recipients.length === 0) return null
  let delivered = 0
  let queued = 0
  let skipped = 0
  for (const r of msg.recipients) {
    const status = getReceiptStatus(store, msg.id, r.sessionId, r.status)
    if (status === 'delivered') delivered++
    else if (status === 'queued') queued++
    else skipped++
  }
  const parts: string[] = []
  if (delivered > 0) parts.push(`delivered ${delivered}`)
  if (queued > 0) parts.push(`queued ${queued}`)
  if (skipped > 0) parts.push(`skipped ${skipped}`)
  return parts.join(' · ') || null
}

export function filterBoardMessages(params: {
  messages: readonly ChatBoardMessage[]
  activeFilter: string
  teams: readonly TeamRosterGroup[]
  showStopped: boolean
  stoppedSessionIds: ReadonlySet<string>
  stoppedTeamKeys: ReadonlySet<string>
}): ChatBoardMessage[] {
  const { messages, activeFilter, teams, showStopped, stoppedSessionIds, stoppedTeamKeys } = params
  const visible =
    showStopped || stoppedSessionIds.size === 0
      ? messages
      : messages.filter((msg) => {
          if (msg.scope.kind === 'team' && stoppedTeamKeys.has(teamKey(msg.scope))) return false
          if (msg.from.kind === 'agent' && stoppedSessionIds.has(msg.from.sessionId)) return false
          if (msg.recipients.length > 0 && msg.recipients.every((r) => stoppedSessionIds.has(r.sessionId))) {
            return false
          }
          return true
        })

  if (activeFilter === 'all') return [...visible]
  if (activeFilter.startsWith('team:')) {
    const team = teams.find((t) => t.key === activeFilter)
    const memberIds = new Set(team?.members.map((m) => m.sessionId) ?? [])
    return visible.filter((msg) => {
      if (msg.scope.kind === 'team' && teamKey(msg.scope) === activeFilter) return true
      if (msg.from.kind === 'agent' && memberIds.has(msg.from.sessionId)) return true
      return msg.recipients.some((r) => memberIds.has(r.sessionId))
    })
  }
  return visible.filter((msg) => {
    if (msg.from.kind === 'agent' && msg.from.sessionId === activeFilter) return true
    return msg.recipients.some((r) => r.sessionId === activeFilter)
  })
}
