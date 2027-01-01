<script lang="ts">
  import { onMount } from 'svelte'
  import { platform } from '$lib/platform'
  import { backend } from '$lib/api/backend'
  import { refreshChatModels } from '$lib/features/chat/models.svelte'
  import { refreshCatalogs } from '$lib/features/settings/state/catalogs'
  import { refreshAccountUsage } from '$lib/features/accounts/state.svelte'
  import { refreshNotesForFolder } from '$lib/features/notes/state.svelte'
  import { refreshNixForFolder } from '$lib/features/settings/state/nix.svelte'
  import { refreshShellListings } from '$lib/features/shells/state.svelte'
  import CommandCenter from '$lib/features/command-palette/CommandCenter.svelte'
  import ConfirmHost from '$lib/features/confirm/ConfirmHost.svelte'
  import GitDialogHost from '$lib/features/git/dialogs/GitDialogHost.svelte'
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
  import {
    applyDocumentTheme,
    applyThemePayload,
    getDerivedTheme,
    initSystemColorSchemeListener,
    isThemeReady,
    loadThemeFile
  } from '$lib/features/theme/state.svelte'
  import { loadBackgrounds } from '$lib/features/backgrounds/state.svelte'
  import { applyMonacoTheme } from '$lib/features/editor/renderers/monaco/core/monacoTheme'
  import { applyTerminalFont, applyTerminalTheme } from '$lib/features/terminal/xterm'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import { initWindowDecorations } from './windowDecorations.svelte'
  import { openExtensionSettings } from '$lib/features/settings/dialog/actions'
  import { closeSettings, getSettingsLoadFolder, isSettingsOpen } from '$lib/features/settings/dialog/state.svelte'
  import { locationKey } from '$lib/utils/location'
  import { setupGlobalShortcuts } from '$lib/features/command-palette/shortcuts/keybindings.svelte'
  import { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'
  import { openTextFile } from '$lib/features/workbench/surfaces/text/service.svelte'
  import { bindLspTextOpener } from '$lib/features/editor/lsp/registry'
  import { notify } from '$lib/features/notifications/state.svelte'
  import {
    ensureSettingsDiagnosticsListener,
    refreshSettingsDiagnostics
  } from '$lib/features/settings/state/diagnostics.svelte'
  import type { Snippet } from 'svelte'
  import { pushState } from '$app/navigation'
  import { initDeepLinks } from '$lib/features/machines/deepLink'
  import { initMachines } from '$lib/features/machines/state.svelte'
  import { initSharingState } from '$lib/features/sharing/state.svelte'
  import { startMemoryCaptures } from '$lib/features/memory/actions'
  import { initMobileBackNavigation } from '$lib/utils/backNavigation.svelte'
  import { isMobile, isTouch } from '$lib/utils/viewport.svelte'

  let { children, closing = false }: { children: Snippet; closing?: boolean } = $props()

  initMobileBackNavigation(
    () => !platform.native && (isMobile() || isTouch()),
    () => pushState('', { axomeBack: true })
  )

  // Typography settings override the bundled @theme font tokens.
  $effect(() => {
    const root = document.documentElement.style
    root.setProperty('--font-sans', getUiFontFamily())
    root.setProperty('--font-mono', getCodeFontFamily())
  })

  $effect(() => void applyTerminalFont(getTerminalFontFamily(), getTerminalFontSize()))

  $effect(() => {
    if (!isThemeReady()) return
    const theme = getDerivedTheme()
    applyDocumentTheme(theme)
    applyTerminalTheme(theme.xterm)
    applyMonacoTheme(theme)
    void platform.native?.window.setTheme(theme.polarity).catch(() => {})
  })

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
    const cleanupMachines = initMachines()
    const cleanupSharing = initSharingState()
    const cleanupDeepLinks = native ? initDeepLinks() : undefined
    const cleanupWindowDecorations = initWindowDecorations()
    const cleanupSystemTheme = initSystemColorSchemeListener()
    const unbindLspTextOpener = bindLspTextOpener((folderPath, filePath, reveal) =>
      openTextFile(folderPath, filePath, { temporary: true, reveal })
    )
    const reloadSettings = () => loadSettings(getSettingsLoadFolder(getActiveFolderPath()))
    let disposed = false

    const listeners = [
      backend.settings.onChanged((event) => {
        if (event.layer === 'global') void reloadSettings()
        refreshChatModels(event)
        refreshShellListings(event)
      }),
      backend.theme.onChanged((payload) => applyThemePayload(payload)),
      backend.backgrounds.onChanged(
        () => void loadBackgrounds().catch((error) => console.warn('Failed to reload backgrounds', error))
      ),
      backend.axo.onModelsChanged(({ server }) => void refreshCatalogs(server)),
      backend.axo.onExtensionsChanged(({ server }) => void refreshCatalogs(server)),
      backend.axo.onUsageChanged(({ server }) => refreshAccountUsage(server)),
      backend.axo.onExtensionStopped(({ server, id, folder, problem }) => {
        if (disposed) return
        const hostFolder = server ? (folder ?? locationKey(server, '/')) : null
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
                await backend.axo.retryExtension(id, folder, hostFolder)
                notify.update(notification, { actions: [viewDetails] })
              }
            }
          ]
        })
      }),
      startMemoryCaptures(),
      backend.notes.onChanged(({ folderPath }) => void refreshNotesForFolder(folderPath)),
      backend.nix.onChanged(({ folderPath }) => refreshNixForFolder(folderPath))
    ]

    void reloadSettings()
    void loadThemeFile().catch((error) => console.warn('Failed to load theme.jsonc', error))
    void loadBackgrounds().catch((error) => console.warn('Failed to load backgrounds', error))

    const cleanupShortcuts = setupGlobalShortcuts()

    return () => {
      disposed = true
      cleanupMachines()
      cleanupSharing()
      cleanupDeepLinks?.()
      cleanupWindowDecorations()
      cleanupSystemTheme()
      unbindLspTextOpener()
      cleanupShortcuts()
      for (const listener of listeners) listener.then((cleanup) => cleanup()).catch(() => {})
    }
  })
</script>

<Tooltip.Provider delayDuration={300}>
  <div class="flex h-dvh flex-col overflow-clip" inert={closing}>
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
  <ConfirmHost paused={closing} />
</Tooltip.Provider>
