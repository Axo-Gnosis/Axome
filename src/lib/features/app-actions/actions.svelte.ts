// App actions used by command-palette entries and global shortcuts. The sidebar
// and folder browser also reuse the settings and folder-picker actions.

import { backend } from '$lib/api/backend'
import { platform, requireNative } from '$lib/platform'
import { getLocalWorkingChatCount } from '$lib/features/active-work/state.svelte'
import { confirmAsync } from '$lib/features/confirm/service.svelte'
import { notify } from '$lib/features/notifications/state.svelte'
import { getErrorMessage } from '$lib/utils/client-error'
import { refreshLoadedSessionIndexes } from '$lib/features/sessions/state.svelte'
import { startDefaultShell, startShell } from '$lib/features/shells/service.svelte'
import { reloadShellListings } from '$lib/features/shells/state.svelte'
import { openSettings as openSettingsDialog } from '$lib/features/settings/dialog/state.svelte'
import { getLastTaskId, rerunLastTask } from '$lib/features/tasks/service.svelte'
import { openCommandPaletteWithSearch } from '$lib/features/command-palette/state.svelte'
import { startNewNote } from '$lib/features/notes/navigation.svelte'
import { confirmDiscardDirtyText, newChat } from '$lib/features/workbench/actions.svelte'
import { openTextFile } from '$lib/features/workbench/surfaces/text/service.svelte'
import { flushWorkbench } from '$lib/features/workbench/persistence'
import { getVisibleProjectFolder } from '$lib/features/workbench/openItems.svelte'
import { createUntitledTextTab } from '$lib/features/workbench/rightPane.svelte'
import { getActiveFolderPath, openFolder } from '$lib/features/workbench/state.svelte'
import { splitRemotePath } from '$lib/utils/paths'

/** Managed reload: confirm unsaved, flush persistence, then reload. */
export async function reloadView(): Promise<void> {
  // Web: the document's beforeunload guard owns the dirty prompt.
  if (platform.native && !(await confirmDiscardDirtyText('Reload'))) return
  try {
    flushWorkbench()
  } catch (error) {
    console.warn('Reload flush failed:', error)
  }
  window.location.reload()
}

/** Rebuild the integration catalog on the active folder's host, then reload this view to apply it. */
export async function reloadIntegrations(): Promise<void> {
  try {
    await backend.integrations.reload(getActiveFolderPath())
  } catch (error) {
    notify.error('Reload integrations failed', getErrorMessage(error))
    return
  }
  await reloadView()
}

/** Re-probe the active folder's host environment, then refresh launch listings and that host's session history. */
export async function reloadEnvironment(): Promise<void> {
  const active = getActiveFolderPath()
  try {
    await backend.environment.reload(active)
    await reloadShellListings()
    refreshLoadedSessionIndexes(
      (folderPath) => (splitRemotePath(folderPath)?.server ?? null) === (splitRemotePath(active ?? '')?.server ?? null)
    )
  } catch (error) {
    notify.error('Reload environment failed', getErrorMessage(error))
  }
}

export async function confirmServiceAction(action: 'restart' | 'stop'): Promise<void> {
  const verb = action === 'restart' ? 'Restart' : 'Stop'
  const count = getLocalWorkingChatCount()
  const warning =
    count === null
      ? 'Working chats will be interrupted.'
      : count === 0
        ? '0 chats are working.'
        : `${count} ${count === 1 ? 'chat is' : 'chats are'} working and will be interrupted.`
  try {
    await confirmAsync({
      title: `${verb} Axome Service`,
      message: `${warning}\nRunning terminals on this computer will stop.`,
      confirmLabel: `${verb} service`,
      run: requireNative().service[action]
    })
  } catch (error) {
    notify.error(`${verb} service failed`, getErrorMessage(error))
  }
}

export async function newWindow(): Promise<void> {
  await requireNative().window.create()
}

export function newEmptyFile(): void {
  const folderPath = getVisibleProjectFolder()
  if (!folderPath) return
  createUntitledTextTab(folderPath)
}

/** Native directory picker → open (or focus) that folder. */
export async function openFolderPicker(): Promise<void> {
  try {
    const path = await requireNative().dialogs.selectDirectory()
    if (path) await openFolder(path)
  } catch (error) {
    notify.error('Open folder failed', getErrorMessage(error))
  }
}

export function openSettings(): void {
  openSettingsDialog(getActiveFolderPath())
}

export async function openGlobalSettingsFile(): Promise<void> {
  try {
    await requireNative().settings.openGlobalFile()
  } catch (error) {
    notify.error('Open Global Settings failed', getErrorMessage(error))
  }
}

export async function openFolderSettingsFile(): Promise<void> {
  const folderPath = getVisibleProjectFolder()
  if (!folderPath) return

  try {
    await backend.settings.openFolderFile(folderPath)
    if (getVisibleProjectFolder() === folderPath) {
      await openTextFile(folderPath, '.axome/settings.jsonc', { temporary: false })
    }
  } catch (error) {
    notify.error('Open Folder Settings failed', getErrorMessage(error))
  }
}

export function revealActiveFolderInFileManager(): void {
  const folderPath = getVisibleProjectFolder()
  if (!folderPath || splitRemotePath(folderPath)) return
  void requireNative()
    .files.reveal(folderPath)
    .catch((error) => {
      notify.error('Reveal in file manager failed', getErrorMessage(error))
    })
}

export function openActiveFolderInExternalTerminal(): void {
  const folderPath = getVisibleProjectFolder()
  if (!folderPath) return
  void requireNative()
    .files.openInTerminal(folderPath)
    .catch((error) => {
      notify.error('Open in terminal failed', getErrorMessage(error))
    })
}

export function newChatInActiveFolder(): void {
  const folderPath = getVisibleProjectFolder()
  if (!folderPath) return
  void newChat(folderPath).catch((error) => {
    notify.error('Open chat failed', getErrorMessage(error))
  })
}

export function newNoteInActiveFolder(): void {
  const folderPath = getVisibleProjectFolder()
  if (folderPath) startNewNote(folderPath)
}

export function newTerminalSession(): void {
  const folderPath = getVisibleProjectFolder()
  if (!folderPath) return
  void startDefaultShell(folderPath).catch((error) => {
    notify.error('Open terminal failed', getErrorMessage(error))
  })
}

export function newTerminalWithPreset(preset: string): void {
  const folderPath = getVisibleProjectFolder()
  if (!folderPath) return
  void startShell(folderPath, preset).catch((error) => {
    notify.error('Open terminal failed', getErrorMessage(error))
  })
}

export function showTasks(): void {
  openCommandPaletteWithSearch('! ')
}

export function showFiles(): void {
  openCommandPaletteWithSearch('/ ')
}

export async function rerunLastFolderTask(): Promise<void> {
  const folderPath = getVisibleProjectFolder()
  if (!folderPath) return
  if (!getLastTaskId(folderPath)) return
  const runId = await rerunLastTask(folderPath)
  if (runId === null) {
    notify.error('Cannot re-run task', 'The last task is no longer defined in .axome/tasks.jsonc')
  }
}
