import { backend } from '$lib/api/backend'
import { notify } from '$lib/features/notifications/state.svelte'
import { launchLabel } from '$lib/features/shells/state.svelte'
import type { TerminalTab } from '$lib/features/workbench/model'
import { launchTerminal } from '$lib/features/workbench/surfaces/terminal/manager'
import type { ShellListing } from '$lib/types/backend'
import { getErrorMessage } from '$lib/utils/client-error'

function launchShell(folderPath: string, preset: string | null, replace?: TerminalTab): Promise<string | null> {
  return launchTerminal(
    { folderPath, terminalKind: 'shell', label: launchLabel(preset), preset, taskId: null },
    (params, sinks) => backend.shells.start({ ...params, preset }, sinks),
    { replace }
  )
}

export function startShell(folderPath: string, preset: string | null = null): Promise<string | null> {
  return launchShell(folderPath, preset)
}

export async function startDefaultShell(folderPath: string, listing?: ShellListing): Promise<string | null> {
  try {
    const { default_preset: preset, presets } = listing ?? (await backend.projects.menuConfig(folderPath)).shells
    if (preset !== null && !presets.some(({ name }) => name === preset)) {
      notify.error('Default shell preset unavailable', `${preset} is not defined in this folder's settings.`)
      return null
    }
    return startShell(folderPath, preset)
  } catch (error) {
    notify.error('Could not load terminal presets', getErrorMessage(error))
    return null
  }
}

/** Close the old run and start the same preset under a new run ID in the same tab. */
export async function restartShell(tab: TerminalTab): Promise<void> {
  await launchShell(tab.folderPath, tab.preset, tab)
}
