<script lang="ts">
  import { onMount } from 'svelte'
  import { platform } from '$lib/platform'
  import * as terminals from '$lib/features/terminal/registry'
  import { releaseAllEntries } from '$lib/features/chat/registry'
  import { backend } from '$lib/api/backend'
  import { refreshChatModels, reloadChatModels } from '$lib/features/chat/models.svelte'
  import { refreshNotesForFolder } from '$lib/features/notes/state.svelte'
  import { refreshNixForFolder } from '$lib/features/settings/state/nix.svelte'
  import { refreshLoadedSessionIndexes } from '$lib/features/sessions/state.svelte'
  import { refreshShellListings } from '$lib/features/shells/state.svelte'
  import CommandCenter from '$lib/features/command-palette/CommandCenter.svelte'
  import ConfirmHost from '$lib/features/confirm/ConfirmHost.svelte'
  import GitDialogHost from '$lib/features/git/dialogs/GitDialogHost.svelte'
  import { confirmAsync } from '$lib/features/confirm/service.svelte'
  import NotificationToasts from '$lib/features/notifications/NotificationToasts.svelte'
  import Browser from '$lib/features/browser/Browser.svelte'
  import { getErrorMessage } from '$lib/utils/client-error'
  import SettingsDialog from '$lib/features/settings/dialog/SettingsDialog.svelte'
  import { loadSettings } from '$lib/features/settings/state/settings.svelte'
  import {
    getCodeFontFamily,
    getTerminalFontFamily,
    getTerminalFontSize,
    getUiFontFamily
  } from '$lib/features/settings/state/typography.svelte'
  import { applyTerminalFont } from '$lib/features/terminal/xterm'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import { initWindowDecorations } from './windowDecorations.svelte'
  import { openExtensionSettings } from '$lib/features/settings/dialog/actions'
  import { closeSettings, getSettingsLoadFolder, isSettingsOpen } from '$lib/features/settings/dialog/state.svelte'
  import { isAnyModalOpen } from '$lib/utils/modalRegistry.svelte'
  import { serverOf, splitRemotePath } from '$lib/utils/paths'
  import { setupGlobalShortcuts } from '$lib/features/command-palette/shortcuts/keybindings.svelte'
  import { confirmDiscardDirtyText } from '$lib/features/workbench/actions.svelte'
  import { flushWorkbench, stopWorkbenchPersistence } from '$lib/features/workbench/persistence'
  import { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'
  import { getSelectedItem } from '$lib/features/workbench/openItems.svelte'
  import { openTextFile } from '$lib/features/workbench/surfaces/text/service.svelte'
  import { bindLspTextOpener } from '$lib/features/editor/lsp/registry'
  import { notify } from '$lib/features/notifications/state.svelte'
  import {
    ensureSettingsDiagnosticsListener,
    refreshSettingsDiagnostics
  } from '$lib/features/settings/state/diagnostics.svelte'
  import type { Snippet } from 'svelte'
  import { initDeepLinks } from '$lib/features/remotes/deepLink.svelte'
  import { startMemoryCaptures } from '$lib/features/memory/captures.svelte'

  let { children }: { children: Snippet } = $props()

  // Keep xterm's textarea focus aligned with the active terminal view.
  const activeTerminalKey = $derived.by(() => {
    const item = getSelectedItem()
    return item?.kind === 'terminal' ? item.key : null
  })
  const anyModalOpen = $derived(isAnyModalOpen())

  $effect(() => {
    const key = activeTerminalKey
    if (anyModalOpen || !key || !document.hasFocus()) return
    const frame = requestAnimationFrame(() => {
      const item = getSelectedItem()
      if (item?.kind === 'terminal' && item.key === key && document.hasFocus()) {
        terminals.focus(item.folderPath, item.runId)
      }
    })
    return () => cancelAnimationFrame(frame)
  })

  // Typography settings override the bundled @theme font tokens.
  $effect(() => {
    const root = document.documentElement.style
    root.setProperty('--font-sans', getUiFontFamily())
    root.setProperty('--font-mono', getCodeFontFamily())
  })

  $effect(() => void applyTerminalFont(getTerminalFontFamily(), getTerminalFontSize()))

  // Settings diagnostics are app-global; re-read whenever the active folder changes.
  $effect(() => {
    ensureSettingsDiagnosticsListener(getActiveFolderPath)
    const requestedFolderPath = getActiveFolderPath()
    let disposed = false
    void refreshSettingsDiagnostics(getActiveFolderPath).catch((error) => {
      if (!disposed && requestedFolderPath === getActiveFolderPath()) {
        notify.error('Failed to load settings diagnostics', getErrorMessage(error))
      }
    })
    return () => {
      disposed = true
    }
  })

  onMount(() => {
    const native = platform.native
    const cleanupDeepLinks = native ? initDeepLinks() : undefined
    const cleanupWindowDecorations = initWindowDecorations()
    const unbindLspTextOpener = bindLspTextOpener((folderPath, filePath, reveal) =>
      openTextFile(folderPath, filePath, { temporary: true, reveal })
    )
    const reloadSettings = () => loadSettings(getSettingsLoadFolder(getActiveFolderPath()))
    let disposed = false

    const listeners = [
      ...(native
        ? [
            native.remotes.onStatus(({ server, connected }) => {
              if (connected) refreshLoadedSessionIndexes((path) => serverOf(path) === server)
            })
          ]
        : []),
      backend.settings.onChanged((event) => {
        if (event.layer === 'global') void reloadSettings()
        refreshChatModels(event)
        refreshShellListings(event)
        refreshLoadedSessionIndexes((folderPath) => event.layer === 'global' || folderPath === event.folder_path)
      }),
      backend.axo.onModelsChanged(({ server }) => void reloadChatModels(server)),
      backend.axo.onExtensionsChanged(({ server }) => void reloadChatModels(server)),
      backend.axo.onExtensionStopped(({ server, id, folder, problem }) => {
        if (disposed) return
        const hostFolder = server ? (folder ?? `axome://${server}/`) : null
        const scopeFolder = folder && (splitRemotePath(folder)?.path ?? folder)
        const viewDetails = {
          label: 'View Details',
          run: () => openExtensionSettings({ hostFolder, projectFolder: folder, id })
        }
        const notification = notify.error(`${id} stopped`, problem.message, {
          actions: [
            viewDetails,
            {
              label: 'Retry',
              async run() {
                await backend.axo.retryExtension(id, scopeFolder, hostFolder)
                notify.update(notification, { actions: [viewDetails] })
              }
            }
          ]
        })
      }),
      startMemoryCaptures(),
      backend.notes.onChanged(({ folderPath }) => void refreshNotesForFolder(folderPath)),
      backend.nix.onChanged(({ folderPath }) => {
        refreshNixForFolder(folderPath)
        refreshLoadedSessionIndexes((loaded) => loaded === folderPath)
      })
    ]

    void reloadSettings()

    let closePending = false
    const unlisten = native?.window.onCloseRequested(async (event) => {
      if (closePending) {
        event.preventDefault()
        return
      }
      closePending = true

      try {
        if (!(await confirmDiscardDirtyText('Quit'))) {
          event.preventDefault()
          return
        }

        try {
          flushWorkbench()
        } catch (error) {
          const proceed = await confirmAsync({
            title: 'Could not save workbench layout',
            message: `${getErrorMessage(error)}\n\nSome layout changes may not be restored.`,
            confirmLabel: 'Quit Anyway',
            cancelLabel: 'Keep Working'
          })
          if (!proceed) {
            event.preventDefault()
            return
          }
        }

        stopWorkbenchPersistence()
        terminals.releaseAll()
        releaseAllEntries()
      } finally {
        closePending = false
      }
    })

    const cleanupShortcuts = setupGlobalShortcuts()

    return () => {
      disposed = true
      cleanupDeepLinks?.()
      cleanupWindowDecorations()
      unbindLspTextOpener()
      cleanupShortcuts()
      for (const listener of listeners) listener.then((cleanup) => cleanup()).catch(() => {})
      unlisten?.then((cleanup) => cleanup()).catch(() => {})
    }
  })
</script>

<Tooltip.Provider delayDuration={300}>
  <div class="flex h-screen flex-col overflow-clip">
    <main class="flex min-h-0 flex-1 flex-col overflow-clip">
      {@render children()}
    </main>
  </div>

  <!-- Dialogs and overlays live under the same Tooltip.Provider as the
       main app so IconButtons inside them (e.g. Settings close) find a
       provider without needing a per-surface one. -->
  <CommandCenter />
  <SettingsDialog open={isSettingsOpen()} onClose={closeSettings} />
  <NotificationToasts />
  <Browser />
  <GitDialogHost />
  <ConfirmHost />
</Tooltip.Provider>
