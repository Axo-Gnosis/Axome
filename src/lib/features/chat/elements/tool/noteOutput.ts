import type { ToolStep } from '$lib/features/chat/turns'
import { record } from '$lib/utils/record'

/** What a `note` call commented on, from its result details; null while running or when malformed. */
export function parseNoteComment(call: ToolStep): { noteId: string; title: string; closed: boolean } | null {
  const { noteId, title, closed } = record(call.details)
  if (typeof noteId !== 'string' || typeof title !== 'string') return null
  return { noteId, title, closed: closed === true }
}
