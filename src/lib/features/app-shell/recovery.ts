import type { HostClientOptions } from '$lib/api/client'
import { setHostConnection } from '$lib/api/hostConnection.svelte'
import { refreshMachines } from '$lib/features/machines/state.svelte'
import { markActiveWorkDisconnected, refreshActiveWork } from '$lib/features/active-work/state.svelte'
import { invalidateLspServerEntries, refreshLspFolderEnvironment } from '$lib/features/editor/lsp/registry'
import { markProjectFilesStale } from '$lib/features/files/projectFiles.svelte'
import { retryBranchPrefs } from '$lib/features/git/branches.svelte'
import { retryCommitPrefs } from '$lib/features/git/commit.svelte'
import { ensureGitWatch } from '$lib/features/git/state.svelte'
import { refreshNotesForFolder } from '$lib/features/notes/state.svelte'
import { notify } from '$lib/features/notifications/state.svelte'
import { refreshChatLists } from '$lib/features/inbox/state.svelte'
import { loadShells, loadShellsForFolder } from '$lib/features/shells/state.svelte'
import { detectNix, getNixDetection } from '$lib/features/settings/state/nix.svelte'
import { getSettingsLoadFolder } from '$lib/features/settings/dialog/state.svelte'
import { loadSettings } from '$lib/features/settings/state/settings.svelte'
import { refreshExtensionsForHost } from '$lib/features/settings/state/extensions.svelte'
import { refreshTasks } from '$lib/features/tasks/state.svelte'
import { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'
import { getErrorMessage, logClientError } from '$lib/utils/client-error'
import { coalesced } from '$lib/utils/coalesce'

export function createHostRecovery(): HostClientOptions & { dispose(): void } {
  const lostLspFolders = new Map<string, number>()
  let generation = 0
  let lossRevision = 0
  let connected = true
  let recoveringLsp = false
  let retryDelay = 1000
  let lspTimer: number | undefined
  let disposed = false

  function onDisconnected(): void {
    generation++
    connected = false
    markActiveWorkDisconnected()
    window.clearTimeout(lspTimer)
    lspTimer = undefined
  }

  function onLspDisconnected(folderPath: string): void {
    if (disposed) return
    lostLspFolders.set(folderPath, ++lossRevision)
    scheduleLspRecovery()
  }

  function scheduleLspRecovery(): void {
    if (disposed || !connected || recoveringLsp || lspTimer !== undefined || !lostLspFolders.size) return
    // The exit event must finish recording registry teardown before a replacement starts.
    lspTimer = window.setTimeout(() => {
      lspTimer = undefined
      void recoverLsp()
    }, retryDelay)
  }

  async function recoverLsp(): Promise<void> {
    if (disposed || !connected || recoveringLsp) return
    recoveringLsp = true
    const current = generation
    const active = () => !disposed && connected && generation === current
    try {
      await Promise.all(
        [...lostLspFolders].map(async ([folderPath, revision]) => {
          if (!active()) return
          try {
            // A definition ID can be shared by unrelated machines. Rebuild only
            // the disconnected folder, even when its configuration is unchanged.
            invalidateLspServerEntries(folderPath)
            await refreshLspFolderEnvironment(folderPath)
            if (active() && lostLspFolders.get(folderPath) === revision) lostLspFolders.delete(folderPath)
          } catch (error) {
            if (active()) logClientError('LSP recovery failed', { folderPath, error })
          }
        })
      )
    } finally {
      recoveringLsp = false
      retryDelay = lostLspFolders.size ? Math.min(retryDelay * 2, 30_000) : 1000
      scheduleLspRecovery()
    }
  }

  // One pass at a time; a reconnect or `Resync` during a pass gets one trailing pass.
  const recover = coalesced(recoverOnce)

  // Re-read every snapshot this window mirrors. A disconnect fences off the rest of the pass.
  async function recoverOnce(): Promise<void> {
    if (disposed || !connected) return
    const current = generation
    const active = () => !disposed && connected && current === generation
    const folder = getActiveFolderPath()

    const jobs: { label: string; run: () => Promise<unknown> | void }[] = [
      { label: 'settings', run: () => loadSettings(getSettingsLoadFolder(folder)) },
      { label: 'extensions', run: () => refreshExtensionsForHost(null) },
      { label: 'chats', run: () => refreshChatLists() },
      { label: 'machines', run: refreshMachines },
      { label: 'active work', run: () => refreshActiveWork() }
    ]

    // Launch discovery is opportunistic and logs failures; the cache reset is synchronous.
    void loadShells().catch(() => {})
    invalidateLspServerEntries()

    if (folder) {
      const open = () => active() && getActiveFolderPath() === folder
      jobs.push(
        {
          label: `Git for ${folder}`,
          run: () => {
            if (open()) {
              return Promise.all([ensureGitWatch(folder, 'all'), retryCommitPrefs(folder), retryBranchPrefs(folder)])
            }
          }
        },
        {
          label: `files for ${folder}`,
          run: () => {
            if (open()) markProjectFilesStale(folder)
          }
        },
        { label: `tasks for ${folder}`, run: () => (open() ? refreshTasks(folder) : undefined) },
        {
          label: `environment and launchers for ${folder}`,
          run: async () => {
            if (!open()) return
            if (getNixDetection(folder)) await detectNix(folder)
            if (open()) await loadShellsForFolder(folder, open)
          }
        },
        {
          label: `notes for ${folder}`,
          run: () => (open() ? refreshNotesForFolder(folder) : undefined)
        }
      )
    }

    const results = await Promise.allSettled(jobs.map(({ run }) => Promise.resolve().then(() => active() && run())))
    if (!active()) return
    for (let index = 0; index < results.length; index++) {
      const result = results[index]
      if (result.status !== 'rejected') continue
      logClientError('Host recovery failed', { operation: jobs[index].label, error: result.reason })
      notify.error(`Could not refresh ${jobs[index].label}`, getErrorMessage(result.reason))
    }
  }

  function report(error: unknown): void {
    if (disposed) return
    logClientError('Host recovery failed', { error })
    notify.error('Could not restore connection', getErrorMessage(error))
  }

  function dispose(): void {
    disposed = true
    generation++
    window.clearTimeout(lspTimer)
    lostLspFolders.clear()
  }

  return {
    onConnectionState(state) {
      if (disposed) return
      if (state === 'reconnecting') onDisconnected()
      setHostConnection(state)
    },
    onReconnected() {
      if (disposed) return
      connected = true
      scheduleLspRecovery()
      void recover().catch(report)
    },
    onResync() {
      // Before reconnect recovery has run, that pass covers what was lost.
      if (!disposed && connected) void recover().catch(report)
    },
    onLspDisconnected,
    dispose
  }
}
