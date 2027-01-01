import { chatHostKey } from '$lib/features/chat/identity'
import type { TerminalDescriptor } from '$lib/features/terminal/identity'
import type { ActiveChatItem, ActiveTerminalItem, ChatLiveSummary } from '$lib/types/backend'

export interface ActiveChatSummary extends ChatLiveSummary {
  tone: 'waiting' | 'working' | 'idle'
}

export const IDLE_CHAT_SUMMARY: ActiveChatSummary = {
  running: false,
  pendingQuestions: null,
  waitingAgentText: null,
  pendingReviews: 0,
  pendingArtifactApprovals: 0,
  activeCommands: 0,
  activeChildren: 0,
  tone: 'idle'
}

export interface ActiveChat extends ActiveChatItem {
  summary: ActiveChatSummary
}

export function projectActiveChats(chats: readonly ActiveChatItem[]): Map<string, ActiveChat> {
  return new Map(
    chats.map((chat) => {
      const { summary } = chat
      const waiting =
        summary.pendingQuestions !== null || summary.pendingReviews > 0 || summary.pendingArtifactApprovals > 0
      const busy = summary.running || summary.activeCommands > 0 || summary.activeChildren > 0
      return [
        chatHostKey(chat.folderPath, chat.sessionId),
        {
          ...chat,
          summary: { ...summary, tone: waiting ? 'waiting' : busy ? 'working' : 'idle' }
        }
      ]
    })
  )
}

/** A host run, live or finished, as a split-tab descriptor. Labels match shell launches. */
export function describeTerminal({
  runId,
  folderPath,
  kind
}: Pick<ActiveTerminalItem, 'runId' | 'folderPath' | 'kind'>): TerminalDescriptor {
  return {
    kind: 'terminal',
    runId,
    folderPath,
    terminalKind: kind.type,
    label: kind.type === 'task' ? kind.taskId : kind.preset ? `Terminal · ${kind.preset}` : 'Terminal',
    preset: kind.type === 'shell' ? (kind.preset ?? null) : null,
    taskId: kind.type === 'task' ? kind.taskId : null
  }
}
