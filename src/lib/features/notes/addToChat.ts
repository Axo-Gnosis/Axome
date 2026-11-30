import { NOTE_SCHEME } from '$lib/features/chat/parts/parts'
import { newChat } from '$lib/features/workbench/actions.svelte'
import { getSelectedChatEntry } from '$lib/features/workbench/state.svelte'
import type { ChatPart } from '$lib/types/backend'
import { normalizeAbsolutePath } from '$lib/utils/paths'

/**
 * Appends a `note://<id>` chip to the unsent message of the active chat in `folderPath`, or of a
 * new chat when no chat for `folderPath` is active. The note goes as a reference; axo reads it.
 */
export function addNoteToChat(folderPath: string, noteId: string): void {
  const controller = getSelectedChatEntry()?.controller
  const parts: ChatPart[] = [
    { type: 'file', path: NOTE_SCHEME + noteId },
    { type: 'text', text: ' ' }
  ]
  if (controller?.folderPath !== normalizeAbsolutePath(folderPath)) {
    void newChat(folderPath, { kind: 'draft', parts })
    return
  }
  const draft: ChatPart[] = [...controller.draft]
  const last = draft.at(-1)
  if (last?.type === 'text') {
    if (!/\s$/.test(last.text)) draft[draft.length - 1] = { type: 'text', text: last.text + ' ' }
  } else if (last) draft.push({ type: 'text', text: ' ' })
  controller.draft = [...draft, ...parts]
}
