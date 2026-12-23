// App actions used by command-palette entries and global shortcuts. The sidebar
// and folder browser also reuse the settings and folder-picker actions.

import { backend } from '$lib/api/backend'
import { SERVICE_QUIT } from '$lib/api/client.protocol'
import { platform, requireNative } from '$lib/platform'
import { getLocalWorkingChatCount } from '$lib/features/active-work/state.svelte'
import { confirmAsync } from '$lib/features/confirm/service.svelte'
import { notify } from '$lib/features/notifications/state.svelte'
import { getErrorMessage } from '$lib/utils/client-error'
import { startDefaultShell, startShell } from '$lib/features/shells/service.svelte'
import { reloadShellListings } from '$lib/features/shells/state.svelte'
import { openSettings as openSettingsDialog } from '$lib/features/settings/dialog/state.svelte'
import { getLastTaskId, rerunLastTask } from '$lib/features/tasks/service.svelte'
import { openCommandPaletteWithSearch } from '$lib/features/command-palette/state.svelte'
import { startNewNote } from '$lib/features/notes/navigation.svelte'
import { confirmDiscardDirtyText } from '$lib/features/workbench/actions.svelte'
import { openTextFile } from '$lib/features/workbench/surfaces/text/service.svelte'
import { flushWorkbench } from '$lib/features/workbench/persistence'
import { createUntitledTextTab } from '$lib/features/workbench/rightPane.svelte'
import { openFolder } from '$lib/features/workbench/state.svelte'
import { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'
import { hostOf } from '$lib/utils/location'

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

/** Re-probe the active folder's host environment, then refresh launch listings. */
export async function reloadEnvironment(): Promise<void> {
  const active = getActiveFolderPath()
  try {
    await backend.environment.reload(active)
    await reloadShellListings()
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
    const confirmed = await confirmAsync({
      title: `${verb} Axome Service`,
      message: `${warning}\nRunning terminals on this computer will stop.`,
      confirmLabel: `${verb} service`,
      run: action === 'restart' ? requireNative().service.restart : undefined
    })
    // Release the confirmation before shutdown can ask this window to quit.
    if (confirmed && action === 'stop') await stopService()
  } catch (error) {
    notify.error(`${verb} service failed`, getErrorMessage(error))
  }
}

/** The quit can close the connection before its reply arrives; that close is the success. */
async function stopService(): Promise<void> {
  try {
    await backend.service.quit()
  } catch (error) {
    if (!(error instanceof Error && error.message === SERVICE_QUIT)) throw error
  }
}

export async function newWindow(): Promise<void> {
  await requireNative().window.create()
}

export function newEmptyFile(): void {
  const folderPath = getActiveFolderPath()
  if (!folderPath) return
  createUntitledTextTab(folderPath)
}

export function newMarkdownFile(): void {
  const folderPath = getActiveFolderPath()
  if (!folderPath) return
  createUntitledTextTab(folderPath, '.md')
}

/** Native directory picker → open that folder as a project. */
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
  const folderPath = getActiveFolderPath()
  if (!folderPath) return

  try {
    await backend.settings.openFolderFile(folderPath)
    if (getActiveFolderPath() === folderPath) {
      await openTextFile(folderPath, '.axome/settings.jsonc', { temporary: false })
    }
  } catch (error) {
    notify.error('Open Folder Settings failed', getErrorMessage(error))
  }
}

export function revealActiveFolderInFileManager(): void {
  const folderPath = getActiveFolderPath()
  if (!folderPath || hostOf(folderPath)) return
  void requireNative()
    .files.reveal(folderPath)
    .catch((error) => {
      notify.error('Reveal in file manager failed', getErrorMessage(error))
    })
}

export function openActiveFolderInExternalTerminal(): void {
  const folderPath = getActiveFolderPath()
  if (!folderPath) return
  void requireNative()
    .files.openInTerminal(folderPath)
    .catch((error) => {
      notify.error('Open in terminal failed', getErrorMessage(error))
    })
}

export function newNoteInActiveFolder(): void {
  const folderPath = getActiveFolderPath()
  if (folderPath) startNewNote(folderPath)
}

export function newTerminalSession(): void {
  const folderPath = getActiveFolderPath()
  if (!folderPath) return
  void startDefaultShell(folderPath).catch((error) => {
    notify.error('Open terminal failed', getErrorMessage(error))
  })
}

export function newTerminalWithPreset(preset: string): void {
  const folderPath = getActiveFolderPath()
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
  const folderPath = getActiveFolderPath()
  if (!folderPath) return
  if (!getLastTaskId(folderPath)) return
  const runId = await rerunLastTask(folderPath)
  if (runId === null) {
    notify.error('Cannot re-run task', 'The last task is no longer defined in .axome/tasks.jsonc')
  }
}
