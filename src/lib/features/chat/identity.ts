import { normalizeAbsolutePath } from '$lib/utils/paths'

export type ChatItemId = `chat:${string}`

export function newChatItemId(): ChatItemId {
  return `chat:${crypto.randomUUID()}`
}

/** Host identity for discovery/history, never a client item ID. */
export function chatHostKey(folderPath: string, sessionId: string): string {
  return `chat-host:${JSON.stringify([normalizeAbsolutePath(folderPath), sessionId])}`
}

export function meaningfulChatTitle(title: string | null | undefined): string | undefined {
  const trimmed = title?.trim()
  return trimmed && !['New Chat', 'Untitled Chat', 'Untitled Session'].includes(trimmed) ? trimmed : undefined
}

export interface OpenChatItem {
  kind: 'chat'
  key: ChatItemId
  folderPath: string
  sessionId: string | null
  title: string
  /** Window-local recovery label, independent of the title assigned by the host. */
  seedLabel?: string
  /** Comma-separated icon name candidates, as the host reports them. */
  icon?: string
  isChild?: true
  rootSessionId?: string
}
