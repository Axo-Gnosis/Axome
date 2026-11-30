import { chatHostKey } from '$lib/features/chat/identity'
import type { TerminalDescriptor } from '$lib/features/sessions/openItem'
import type { ActiveChatItem, ActiveTerminalItem, ActiveWorkSnapshot, ChatLiveSummary } from '$lib/types/backend'
import { splitRemotePath } from '$lib/utils/paths'

export interface ActiveChatSummary extends ChatLiveSummary {
  tone: 'waiting' | 'working' | 'idle'
  waitingDetail: string | null
}

export interface ActiveChat extends ActiveChatItem {
  summary: ActiveChatSummary
}

function waitingDetail({ pendingQuestions: questions, pendingReviews: reviews }: ChatLiveSummary): string | null {
  if (questions > 0 && reviews > 0) return 'question and review waiting'
  if (questions === 1) return 'a question is waiting'
  if (questions > 1) return `${questions} questions waiting`
  if (reviews === 1) return 'a review is waiting'
  if (reviews > 1) return `${reviews} reviews waiting`
  return null
}

export function projectActiveChats(chats: readonly ActiveChatItem[]): Map<string, ActiveChat> {
  return new Map(
    chats.map((chat) => {
      const { summary } = chat
      const detail = waitingDetail(summary)
      const busy = summary.running || summary.activeCommands > 0 || summary.activeChildren > 0
      return [
        chatHostKey(chat.folderPath, chat.sessionId),
        {
          ...chat,
          summary: { ...summary, tone: detail ? 'waiting' : busy ? 'working' : 'idle', waitingDetail: detail }
        }
      ]
    })
  )
}

export function isUnreachableFolder(folderPath: string, unreachable: readonly string[]): boolean {
  const host = splitRemotePath(folderPath)?.server
  return host !== undefined && unreachable.includes(host)
}

/** Missing rows are authoritative only for hosts that answered this request. */
export function retainUnreachableWork(
  snapshot: ActiveWorkSnapshot,
  previous: ActiveWorkSnapshot | null
): ActiveWorkSnapshot {
  if (!previous || snapshot.unreachable.length === 0) return snapshot
  const retain = (row: { folderPath: string }) => isUnreachableFolder(row.folderPath, snapshot.unreachable)
  return {
    ...snapshot,
    chats: [...snapshot.chats, ...previous.chats.filter(retain)],
    terminals: [...snapshot.terminals, ...previous.terminals.filter(retain)]
  }
}

export function activeTerminalView({ runId, folderPath, kind }: ActiveTerminalItem): TerminalDescriptor {
  return {
    kind: 'terminal',
    runId,
    folderPath,
    terminalKind: kind.type,
    label: kind.type === 'task' ? kind.taskId : kind.preset || 'Shell',
    preset: kind.type === 'shell' ? (kind.preset ?? null) : null,
    taskId: kind.type === 'task' ? kind.taskId : null,
    live: true,
    exitCode: null
  }
}
