import { backend } from '$lib/api/backend'
import { notify } from '$lib/features/notifications/state.svelte'
import { getShellListing, launchLabel } from '$lib/features/shells/state.svelte'
import { openTerminalView } from '$lib/features/workbench/state.svelte'
import { launchTerminal } from '$lib/features/workbench/surfaces/terminal/manager'
import { getErrorMessage } from '$lib/utils/client-error'

function launchShell(folderPath: string, runId: string, preset: string | null, replace = false) {
  return launchTerminal(
    { kind: 'shell', runId, folderPath, preset },
    (params, sinks) => backend.shells.start({ ...params, preset }, sinks),
    { replace }
  )
}

export async function startShell(folderPath: string, preset: string | null = null): Promise<string | null> {
  const runId = crypto.randomUUID()
  const opened = await openTerminalView(
    {
      runId,
      folderPath,
      terminalKind: 'shell',
      label: launchLabel(preset),
      preset
    },
    {
      onOpen: (path) => {
        void launchShell(path, runId, preset).catch((error) => {
          notify.error('Start terminal failed', getErrorMessage(error))
        })
      }
    }
  )
  return opened ? runId : null
}

export async function startDefaultShell(folderPath: string): Promise<string | null> {
  const { default_preset: preset, presets } = getShellListing(folderPath)
  if (preset !== null && !presets.some(({ name }) => name === preset)) {
    notify.error('Default shell preset unavailable', `${preset} is not defined in this folder's settings.`)
    return null
  }
  return startShell(folderPath, preset)
}

export function restartShell(folderPath: string, runId: string, preset: string | null): Promise<void> {
  return launchShell(folderPath, runId, preset, true)
}
