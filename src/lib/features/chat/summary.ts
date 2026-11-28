import type { StatusTone } from '$lib/components/ui/status-dot'
import type { ChatTab } from '$lib/features/workbench/model'
import type { ChatLiveSummary } from '$lib/types/backend'

export function isChatBusy(summary: ChatLiveSummary): boolean {
  return summary.running || summary.activeCommands > 0 || summary.activeChildren > 0
}

export function isChatWaiting(summary: ChatLiveSummary): boolean {
  return summary.pendingQuestions > 0 || summary.pendingReviews > 0
}

export function resolveChatTone(
  tab: Pick<ChatTab, 'status' | 'unreadAt'> | null,
  summary: ChatLiveSummary | undefined
): StatusTone {
  if (tab?.status === 'failed') return 'danger'
  const tone: StatusTone = summary
    ? isChatWaiting(summary)
      ? 'waiting'
      : isChatBusy(summary)
        ? 'working'
        : 'idle'
    : tab?.status === 'waiting'
      ? 'waiting'
      : tab?.status === 'running'
        ? 'working'
        : 'idle'
  return tone === 'idle' && tab?.unreadAt != null ? 'unread' : tone
}
