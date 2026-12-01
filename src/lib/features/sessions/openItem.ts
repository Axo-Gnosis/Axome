import type { OpenChatItem } from '$lib/features/chat/identity'

export type OpenItem = OpenChatItem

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
