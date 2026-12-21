// The folder palette as the one way to say where a chat lives: move an existing chat, or place the draft.
import { getActiveChat } from '$lib/features/active-work/state.svelte'
import { chooseDestination } from '$lib/features/browser/state.svelte'
import type { ChatItemId } from '$lib/features/chat/identity'
import { getChatRow } from '$lib/features/inbox/state.svelte'
import { moveChat } from './actions.svelte'
import { openDraftAt } from './state.svelte'

/** Ask where to move the chat, saying so when the move will stop it first. */
export function moveChatFrom(source: { folderPath: string; sessionId: string }, anchor?: HTMLElement): void {
  const { folderPath, sessionId } = source
  const working =
    (getActiveChat(folderPath, sessionId)?.summary.tone ?? 'idle') !== 'idle' &&
    !getChatRow(folderPath, sessionId)?.done
  chooseDestination({
    anchor,
    title: 'Move Chat',
    action: working ? 'Stop and Move Here' : 'Move Here',
    exclude: source.folderPath,
    note: working ? 'axo is working. Moving stops it first.' : undefined,
    run: (target) => moveChat(source, target)
  })
}

/** Ask where the unsent draft should start; `origin` fences a draft that was replaced meanwhile. */
export function startDraftAt(
  folderPath: string,
  origin: { key: ChatItemId; revision: number },
  anchor?: HTMLElement
): void {
  chooseDestination({
    anchor,
    title: 'New Chat Folder',
    action: 'Start Here',
    exclude: folderPath,
    run: async (target) => (await openDraftAt(target, undefined, origin)) !== null
  })
}
