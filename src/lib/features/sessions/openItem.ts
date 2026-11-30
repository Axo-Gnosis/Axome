import type { OpenChatItem } from '$lib/features/chat/identity'
import type { TerminalStatus } from '$lib/features/terminal/behaviors'

export interface TerminalDescriptor {
  kind: 'terminal'
  key?: string
  folderPath: string
  runId: string
  terminalKind: 'shell' | 'task'
  label: string
  preset: string | null
  taskId: string | null
  status: TerminalStatus
  exitCode: number | null
}

export type OpenTerminalItem = TerminalDescriptor & { key: string }
export type OpenItem = OpenChatItem | OpenTerminalItem

/** A retained chat, or a host session the client has not retained yet. */
export type ChatSessionTarget =
  | OpenChatItem
  | {
      kind: 'chat'
      key?: undefined
      folderPath: string
      sessionId: string
      title?: string
      isChild?: true
    }

export type SessionTarget = ChatSessionTarget | TerminalDescriptor
