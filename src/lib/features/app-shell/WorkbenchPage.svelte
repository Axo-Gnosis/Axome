<script lang="ts">
  import { onMount } from 'svelte'
  import { initActiveWorkState } from '$lib/features/active-work/state.svelte'
  import { platform } from '$lib/platform'
  import { loadIntegrationCatalog } from '$lib/features/integrations/catalog.svelte'
  import WorkbenchView from '$lib/features/app-shell/WorkbenchView.svelte'
  import { initProjectsState } from '$lib/features/projects/state.svelte'
  import { loadShells } from '$lib/features/shells/state.svelte'
  import { getOpenItems, reconcile } from '$lib/features/workbench/openItems.svelte'
  import { findDiskTab, getOpenPaneFolders, setActiveRightTab } from '$lib/features/workbench/rightPane.svelte'
  import { openFolder, openInProject, restoreWorkbench } from '$lib/features/workbench/state.svelte'
  import { ensureTextFileSyncListeners, openDiskFile } from '$lib/features/workbench/surfaces/text/service.svelte'
  import type { OpenTarget } from '$lib/types/backend'
  import { describeClientError, logClientError } from '$lib/utils/client-error'
  import { markDeepLinksReady } from '$lib/features/machines/deepLink.svelte'
  import { resolveLaunchPath } from '$lib/features/machines/state.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'

  let bootstrapping = $state(true)
  let bootstrapError = $state<string | null>(null)
  // Native routes external file opens to windows that have a containing project open.
  const openFolders = $derived(
    [...new Set([...getOpenItems().map(({ folderPath }) => folderPath), ...getOpenPaneFolders()])].sort().join('\n')
  )
  $effect(() => {
    const folders = openFolders ? openFolders.split('\n') : []
    void platform.native?.window
      .setOpenFolders(folders)
      .catch((error) => logClientError('open folders report failed', { error }))
  })

  async function openTarget(target: OpenTarget): Promise<void> {
    try {
      const folder = await resolveLaunchPath(target.folder_path)
      if (target.type === 'folder') {
        await openFolder(folder)
      } else {
        // Reveal an existing tab in its own pane; switching only if that pane is not visible.
        const path = await resolveLaunchPath(target.path)
        const tab = findDiskTab(path)
        if (tab) await openInProject(tab.folderPath, () => setActiveRightTab(tab.id))
        else await openInProject(folder, (folderPath) => openDiskFile(folderPath, path))
      }
    } catch (error) {
      notify.error('Failed to open path', describeClientError(error))
    } finally {
      await platform.native?.window.openTargetFinished(target)
    }
  }

  onMount(() => {
    const native = platform.native
    let disposed = false
    let unlisten: (() => void) | undefined
    let projects: ReturnType<typeof initProjectsState> | undefined
    let activeWork: ReturnType<typeof initActiveWorkState> | undefined

    function dispose(): void {
      if (disposed) return
      disposed = true
      activeWork?.dispose()
      projects?.dispose()
      unlisten?.()
    }

    void loadShells().catch(() => {})
    void loadIntegrationCatalog().catch((error) => {
      logClientError('integration catalog preload failed', { error })
    })

    void (async () => {
      try {
        if (native) {
          const cleanup = await native.window.onOpenTarget((payload) => {
            void openTarget(payload).catch((error) => logClientError('open target failed', { error, payload }))
          })
          if (disposed) {
            cleanup()
            return
          }
          unlisten = cleanup
        }

        projects = initProjectsState()
        await projects.ready
        if (disposed) return

        await ensureTextFileSyncListeners()
        if (disposed) return

        await restoreWorkbench()
        if (disposed) return

        // Restore hydrates retained items before discovery can add or revise them.
        // Host liveness does not gate local workspace or external-open readiness.
        activeWork = initActiveWorkState(reconcile)

        if (native) {
          await native.window.ready()
          if (!disposed) markDeepLinksReady()
        }
        if (disposed) return
        bootstrapping = false
      } catch (error) {
        if (disposed) return
        dispose()
        bootstrapError = describeClientError(error)
        bootstrapping = false
        logClientError('startup bootstrap failed', {
          phase: 'WorkbenchPage onMount',
          error,
          detail: bootstrapError
        })
      }
    })()

    return dispose
  })
</script>

{#if bootstrapError}
  <div class="flex min-h-0 flex-1 items-center justify-center bg-ground p-6">
    <div class="max-w-3xl rounded-xl border border-danger-border bg-danger-bg/30 p-4 text-left">
      <h2 class="mb-2 text-sm font-semibold text-danger-bright">Startup failed</h2>
      <p class="mb-3 text-base text-danger">
        Open the devtools console and look for the logged `[axome] startup bootstrap failed` details.
      </p>
      <pre class="overflow-auto text-sm whitespace-pre-wrap text-fg">{bootstrapError}</pre>
    </div>
  </div>
{:else if bootstrapping}
  <div class="flex min-h-0 flex-1 items-center justify-center bg-ground text-base text-muted">
    Restoring workspace...
  </div>
{:else}
  <WorkbenchView />
{/if}
