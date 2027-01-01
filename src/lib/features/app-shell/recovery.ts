import type { HostClientOptions } from '$lib/api/client'
import { setHostConnection } from '$lib/api/hostConnection.svelte'
import { markActiveWorkDisconnected, refreshActiveWorkForHost } from '$lib/features/active-work/state.svelte'
import { invalidateLspServerEntries, refreshLspFolderEnvironment } from '$lib/features/editor/lsp/registry'
import { refreshFolderTree } from '$lib/features/files/explorer.svelte'
import { markProjectFilesStale } from '$lib/features/files/projectFiles.svelte'
import { retryBranchPrefs } from '$lib/features/git/branches.svelte'
import { retryCommitPrefs } from '$lib/features/git/commit.svelte'
import { ensureGitWatch } from '$lib/features/git/state.svelte'
import { markChatListsDisconnected, refreshChatLists } from '$lib/features/inbox/state.svelte'
import type { Host, RefreshReason } from '$lib/features/machines/hostFeed.svelte'
import { machineInventory, recoverMachines } from '$lib/features/machines/state.svelte'
import { refreshHostCaptures } from '$lib/features/memory/captures.svelte'
import { refreshNotesForFolder } from '$lib/features/notes/state.svelte'
import { notify } from '$lib/features/notifications/state.svelte'
import { markProjectListsDisconnected, refreshProjectLists } from '$lib/features/projects/state.svelte'
import { getSettingsLoadFolder } from '$lib/features/settings/dialog/state.svelte'
import { catalogHosts, refreshCatalogs } from '$lib/features/settings/state/catalogs'
import { refreshSettingsDiagnostics } from '$lib/features/settings/state/diagnostics.svelte'
import { detectNix } from '$lib/features/settings/state/nix.svelte'
import { loadDesktopSettings, loadSettings } from '$lib/features/settings/state/settings.svelte'
import { recoverShares } from '$lib/features/sharing/state.svelte'
import { loadThemeFile } from '$lib/features/theme/state.svelte'
import { loadBackgrounds } from '$lib/features/backgrounds/state.svelte'
import { loadShells, loadShellsForFolder } from '$lib/features/shells/state.svelte'
import { refreshTasks } from '$lib/features/tasks/state.svelte'
import { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'
import { getErrorMessage, logClientError } from '$lib/utils/client-error'
import { hostOf } from '$lib/utils/location'

export function createHostRecovery(): HostClientOptions & { dispose(): void } {
  // Keep inventory and desktop settings independent even of a stuck local claim.
  const shared = Symbol('shared')
  type Scope = Host | typeof shared
  type Pass = { next?: RefreshReason; waiting?: boolean }
  const passes = new Map<Scope, Pass>()
  const lostLsp = new Map<string, { timer?: number; delay: number }>()
  let connected = false
  let disposed = false

  function resetLsp(host?: Host) {
    for (const [folder, loss] of lostLsp) {
      if (host !== undefined && hostOf(folder) !== host) continue
      window.clearTimeout(loss.timer)
      lostLsp.set(folder, { delay: 1000 })
    }
  }

  // The exit event must finish recording teardown before a replacement starts.
  // Retry each folder independently and wait for its peer's declarations, too.
  function scheduleLspRecovery(): void {
    if (!connected || disposed) return
    for (const [folder, loss] of lostLsp) {
      if (passes.get(hostOf(folder))?.waiting || loss.timer !== undefined) continue
      loss.timer = window.setTimeout(async () => {
        const current = () => lostLsp.get(folder) === loss && getActiveFolderPath() === folder
        try {
          if (current()) {
            invalidateLspServerEntries(folder)
            await refreshLspFolderEnvironment(folder, current)
          }
          if (lostLsp.get(folder) === loss) lostLsp.delete(folder)
        } catch (error) {
          if (current()) logClientError('LSP recovery failed', { folder, error })
          loss.delay = Math.min(loss.delay * 2, 30_000)
        } finally {
          loss.timer = undefined
          scheduleLspRecovery()
        }
      }, loss.delay)
    }
  }

  // At most one trailing pass per host. A stalled peer cannot delay another host,
  // and a second loss retires the whole queue, including its pending refresh.
  function request(host: Scope, reason: RefreshReason): void {
    if (!connected || disposed) return
    const pending = passes.get(host)
    if (pending) {
      // Only a real Resync needs another read; a reconnect cannot downgrade it.
      if (reason === 'resync') pending.next = reason
      return
    }
    const pass: Pass = { next: reason }
    passes.set(host, pass)
    const active = () => passes.get(host) === pass
    void Promise.resolve().then(async () => {
      try {
        while (active() && pass.next) {
          const next = pass.next
          pass.next = undefined
          await recoverHost(host, next, active)
        }
      } finally {
        if (active()) passes.delete(host)
      }
    })
  }

  async function recoverHost(host: Scope, reason: RefreshReason, active: () => boolean): Promise<void> {
    const folder = getActiveFolderPath()
    const settings = getSettingsLoadFolder(folder)
    const open = () => active() && getActiveFolderPath() === folder
    async function refresh(label: string, run: () => unknown, current = active) {
      if (!current()) return
      try {
        await run()
      } catch (error) {
        if (!current()) return
        logClientError('Host recovery failed', { operation: label, host, error })
        notify.error(`Could not refresh ${label}`, getErrorMessage(error))
      }
    }

    if (host === shared) {
      await Promise.all([
        refresh('machines', recoverMachines),
        refresh('shells', loadShells),
        refresh('desktop settings', () => (settings ? loadDesktopSettings() : loadSettings(null))),
        refresh('theme', loadThemeFile),
        refresh('backgrounds', loadBackgrounds)
      ])
      return
    }

    const jobs = [
      refresh('catalogs', () => refreshCatalogs(host)),
      refresh('chats', () => refreshChatLists(host, reason)),
      refresh('projects', () => refreshProjectLists(host, reason)),
      refresh('active work', () => refreshActiveWorkForHost(host, reason)),
      refresh('memory captures', () => refreshHostCaptures(host)),
      refresh('shares', () => recoverShares(host))
    ]
    if (settings && hostOf(settings) === host) {
      const editing = () => active() && getSettingsLoadFolder(getActiveFolderPath()) === settings
      jobs.push(refresh('settings', () => loadSettings(settings, true), editing))
    }
    if (hostOf(folder) === host) {
      const reload = (label: string, run: () => unknown) => jobs.push(refresh(label, run, open))
      reload('settings diagnostics', () => refreshSettingsDiagnostics(getActiveFolderPath))
      if (folder) {
        reload(`Git for ${folder}`, () => ensureGitWatch(folder, 'all', open))
        reload('commit preferences', () => retryCommitPrefs(folder))
        reload('branch preferences', () => retryBranchPrefs(folder))
        reload(`files for ${folder}`, () => {
          markProjectFilesStale(folder)
          // A restored directory watch already invalidates the watched listings.
          if (reason === 'resync') return refreshFolderTree(folder)
        })
        reload(`notes for ${folder}`, () => refreshNotesForFolder(folder))
        reload(`tasks for ${folder}`, () => refreshTasks(folder, open))
        reload(`Nix for ${folder}`, () => detectNix(folder, open))
        reload(`shells for ${folder}`, () => loadShellsForFolder(folder, open))
        if (!lostLsp.has(folder)) reload(`LSP for ${folder}`, () => refreshLspFolderEnvironment(folder, open))
      }
    }
    await Promise.all(jobs)
  }

  function recoverAll(excluded: ReadonlySet<Host>, reason: RefreshReason): void {
    // A watch can already have listed its directories while other declarations
    // are still pending. A later Resync must refresh them after the whole restore.
    for (const host of excluded) passes.set(host, { waiting: true, next: reason })
    request(shared, reason)
    const folder = getActiveFolderPath()
    const hosts = new Set([null, hostOf(folder), hostOf(getSettingsLoadFolder(folder)), ...catalogHosts()])
    for (const { id } of machineInventory() ?? []) hosts.add(id)
    for (const host of hosts) if (!excluded.has(host)) request(host, reason)
  }

  function reset(): void {
    connected = false
    passes.clear()
    resetLsp()
  }

  return {
    onConnectionState(state) {
      if (disposed) return
      if (state === 'reconnecting') {
        reset()
        markActiveWorkDisconnected()
        markChatListsDisconnected()
        markProjectListsDisconnected()
      } else if (state === 'connected') {
        connected = true
        scheduleLspRecovery()
      }
      setHostConnection(state)
    },
    onReconnected: (excluded) => recoverAll(excluded, 'reconnect'),
    onResync: (pending) => recoverAll(pending, 'resync'),
    onPeerDisconnected(host) {
      passes.set(host, { waiting: true })
      markActiveWorkDisconnected(host)
      markChatListsDisconnected(host)
      markProjectListsDisconnected(host)
      resetLsp(host)
    },
    onPeerRecovered(host) {
      const reason = passes.get(host)?.next ?? 'reconnect'
      passes.delete(host)
      scheduleLspRecovery()
      request(host, reason)
    },
    onLspDisconnected(folder) {
      if (disposed) return
      window.clearTimeout(lostLsp.get(folder)?.timer)
      lostLsp.set(folder, { delay: 1000 })
      scheduleLspRecovery()
    },
    dispose() {
      disposed = true
      reset()
      lostLsp.clear()
    }
  }
}
