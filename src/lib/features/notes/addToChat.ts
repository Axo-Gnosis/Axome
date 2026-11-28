import { getOrCreate } from '$lib/features/chat/registry'
import { NOTE_SCHEME } from '$lib/features/chat/parts/parts'
import { newChat } from '$lib/features/sessions/service.svelte'
import { getActiveTab } from '$lib/features/workbench/state.svelte'
import type { ChatPart } from '$lib/types/backend'

/**
 * Appends a `note://<id>` chip to the unsent message of the active chat in `folderPath`, or of a
 * new chat when the active tab is anything else. The note goes as a reference; axo reads it.
 */
export function addNoteToChat(folderPath: string, noteId: string): void {
  const active = getActiveTab()
  const tabId = active?.kind === 'chat' && active.folderPath === folderPath ? active.id : newChat(folderPath)
  const controller = getOrCreate(tabId)
  const draft: ChatPart[] = [...controller.draft]
  const last = draft.at(-1)
  if (last?.type === 'text') {
    if (!/\s$/.test(last.text)) draft[draft.length - 1] = { type: 'text', text: last.text + ' ' }
  } else if (last) draft.push({ type: 'text', text: ' ' })
  controller.draft = [...draft, { type: 'file', path: NOTE_SCHEME + noteId }, { type: 'text', text: ' ' }]
}
