import { refreshActiveWork } from '$lib/features/active-work/state.svelte'
import type { TerminalSessionInit } from '$lib/features/terminal/behaviors'
import { terminalItemKey } from '$lib/features/terminal/identity'
import { getOrCreate } from '$lib/features/terminal/registry'
import { openLink } from '$lib/features/workbench/links/openLink'
import { beginTerminalLaunch, getSelectedItem, updateTerminalItem } from '$lib/features/workbench/openItems.svelte'
import { isAnyModalOpen } from '$lib/utils/modalRegistry.svelte'

export function getTerminalManager(init: TerminalSessionInit) {
  return getOrCreate(init, {
    update: (patch) => updateTerminalItem(init.folderPath, init.runId, patch),
    openLink: (target) => void openLink(target, { folderPath: init.folderPath }),
    canFocus: () => !isAnyModalOpen() && getSelectedItem()?.key === terminalItemKey(init.folderPath, init.runId)
  })
}

export async function launchTerminal(
  init: TerminalSessionInit,
  open: Parameters<ReturnType<typeof getTerminalManager>['launch']>[0],
  options?: Parameters<ReturnType<typeof getTerminalManager>['launch']>[1]
): Promise<void> {
  let finish: (() => void) | undefined
  try {
    await getTerminalManager(init).launch((params, sinks) => {
      finish = beginTerminalLaunch(init.folderPath, init.runId)
      return open(params, sinks)
    }, options)
  } finally {
    if (finish) {
      finish()
      // A prompt run may have started and exited while its initial view was detached.
      void refreshActiveWork(init.folderPath).catch(() => {})
    }
  }
}
