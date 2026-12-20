import { refreshActiveWork } from '$lib/features/active-work/state.svelte'
import type { TerminalDescriptor } from '$lib/features/terminal/identity'
import { terminalAction } from '$lib/features/terminal/lifecycle'
import * as terminals from '$lib/features/terminal/registry'
import type { TabId, TerminalTab } from '$lib/features/workbench/model'
import { openLink } from '$lib/features/workbench/links/openLink'
import { getRightTab, openTerminalTab, updateTerminalTab } from '$lib/features/workbench/rightPane.svelte'
import { openInFolder } from '$lib/features/workbench/state.svelte'
import { isFolderMissing } from '$lib/utils/client-error'
import { isAnyModalOpen } from '$lib/utils/modalRegistry.svelte'
import { showTerminalPreview } from './preview.svelte'

export function getTerminalManager({ folderPath, runId, terminalKind, preset, taskId }: TerminalDescriptor) {
  return terminals.getOrCreate(
    terminalKind === 'task'
      ? { kind: 'task', runId, folderPath, taskId: taskId ?? '' }
      : { kind: 'shell', runId, folderPath, preset },
    {
      update: (patch) => updateTerminalTab(folderPath, runId, patch),
      openLink: (target) => void openLink(target, { folderPath }),
      canFocus: () => !isAnyModalOpen()
    }
  )
}

/**
 * Publish a pinned tab for a fresh run ID, then submit the start without waiting for a surface.
 * `replace` closes that tab's run first, then swaps the new run into the same tab.
 */
export function launchTerminal(
  input: Omit<TerminalDescriptor, 'kind' | 'runId'>,
  open: Parameters<ReturnType<typeof getTerminalManager>['launch']>[0],
  options: { replace?: TerminalTab; prepare?: (folderPath: string) => Promise<boolean> } = {}
): Promise<string | null> {
  const { replace, prepare } = options
  const current = () => !replace || getRightTab(replace.id) === replace
  return openInFolder(
    input.folderPath,
    (folderPath) => {
      const descriptor: TerminalDescriptor = { ...input, kind: 'terminal', folderPath, runId: crypto.randomUUID() }
      if (!openTerminalTab(descriptor, 'running', replace)) return null
      if (replace) terminals.release(replace.folderPath, replace.runId)
      void getTerminalManager(descriptor)
        .launch(open)
        .catch(() => {}) // The tab shows the failure.
        // A prompt run may have started and exited while its initial view was detached.
        .finally(() => void refreshActiveWork(folderPath).catch(() => {}))
      return descriptor.runId
    },
    {
      prepare: async (folderPath) => {
        if (!current()) return false
        if (replace) await terminalAction(replace, 'close')
        return (!prepare || (await prepare(folderPath))) && current()
      }
    }
  )
}

/** Open or reveal the split tab for an existing run. Never launches; mounting attaches. */
export function attachTerminal(descriptor: TerminalDescriptor, finished = false): Promise<TabId | null> {
  return openInFolder(
    descriptor.folderPath,
    (folderPath) => openTerminalTab({ ...descriptor, folderPath }, 'unknown'),
    {
      // Even the already-focused folder (no new claim) may have been deleted externally.
      resolve: finished,
      onError(error) {
        if (!finished || !isFolderMissing(error)) return false
        showTerminalPreview(descriptor)
        return true
      }
    }
  )
}
