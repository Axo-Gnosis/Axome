import { backend } from '$lib/api/backend'
import type { Unsubscribe } from '$lib/api/transport'
import { chatHostKey } from '$lib/features/chat/identity'
import { notify } from '$lib/features/notifications/state.svelte'
import { closeSettings } from '$lib/features/settings/dialog/state.svelte'
import { openChat, openDraftAt } from '$lib/features/workbench/actions.svelte'
import { openFileLocation } from '$lib/features/workbench/links/openLink'
import type { MemoryCapturedFact } from '$lib/types/backend'
import { getErrorMessage } from '$lib/utils/client-error'
import { hostOf, locationKey } from '$lib/utils/location'
import { factCounts, openRoles, reveal, runFolder, runTitle, upsertCapture, type CaptureRun } from './captures.svelte'

let reviewRevision = 0

export async function openNote(hostFolder: string | null, fact: MemoryCapturedFact): Promise<void> {
  await openFileLocation(fact.path, null, hostFolder)
}

export async function openBank(hostFolder: string | null, bank: string): Promise<void> {
  try {
    const directory = await backend.memory.ensureBank(bank, hostFolder)
    await openDraftAt(locationKey(hostOf(hostFolder), directory))
  } catch (error) {
    notify.error('Open memory bank failed', getErrorMessage(error))
  }
}

/** Reopen the run's chat, opening its folder if needed; the chat then opens the run's band. */
export async function reviewCapture(run: CaptureRun): Promise<void> {
  const revision = ++reviewRevision
  const folderPath = runFolder(run)
  // A failed or superseded navigation must not leave a reveal for a later visit.
  reveal.current = null
  try {
    const itemId = await openChat({
      folderPath,
      sessionId: run.sessionId,
      title: run.title ?? 'Chat'
    })
    if (!itemId || revision !== reviewRevision) return
    reveal.current = { hostKey: chatHostKey(folderPath, run.sessionId), captureId: run.id }
    closeSettings()
  } catch (error) {
    notify.error('Open chat failed', getErrorMessage(error))
  }
}

function toast(run: CaptureRun): void {
  const title = runTitle(run)
  if (run.error) {
    notify.error(
      `Memory couldn’t save from “${title}”`,
      `${run.error} ${run.facts.length ? 'It' : 'Nothing was saved; it'} will try again next time this chat closes or compacts.`,
      { actions: run.noModel ? [{ label: 'Open Roles', run: () => openRoles(run) }] : [] }
    )
    return
  }
  const { added, updated, known } = factCounts(run)
  const n = added + updated
  const changed = [added && `${added} new`, updated && `${updated} updated`].filter(Boolean).join(', ')
  const knownText = known === 0 ? '' : known === 1 ? ' One was already known.' : ` ${known} were already known.`
  notify.success(`Memory saved ${n} ${n === 1 ? 'fact' : 'facts'} from “${title}”`, `${changed}.${knownText}`, {
    actions: [{ label: 'Review', run: () => reviewCapture(run) }]
  })
}

export function startMemoryCaptures(): Promise<Unsubscribe> {
  return backend.memory.onCaptureChanged(({ server, capture, notify }) => {
    const run = upsertCapture(server, capture)
    if (notify) toast(run)
  })
}
