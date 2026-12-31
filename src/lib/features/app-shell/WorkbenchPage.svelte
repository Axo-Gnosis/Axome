<script lang="ts">
  import { onMount } from 'svelte'
  import { initActiveWorkState } from '$lib/features/active-work/state.svelte'
  import { platform } from '$lib/platform'
  import { loadIntegrationCatalog } from '$lib/features/integrations/catalog.svelte'
  import WorkbenchView from '$lib/features/app-shell/WorkbenchView.svelte'
  import { initChatLists } from '$lib/features/inbox/state.svelte'
  import { initProjectLists } from '$lib/features/projects/state.svelte'
  import { loadShells } from '$lib/features/shells/state.svelte'
  import { reconcile } from '$lib/features/workbench/openItems.svelte'
  import { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'
  import { openFolder, openInFolder, restoreWorkbench } from '$lib/features/workbench/state.svelte'
  import { ensureTextFileSyncListeners, openDiskFile } from '$lib/features/workbench/surfaces/text/service.svelte'
  import { initBrowserEventListeners } from '$lib/features/workbench/surfaces/browser/service.svelte'
  import { startBrowserThemeSync } from '$lib/features/theme/browserThemeSync.svelte'
  import type { OpenTarget } from '$lib/types/backend'
  import { describeClientError, logClientError } from '$lib/utils/client-error'
  import { isPathWithin } from '$lib/utils/paths'
  import { markDeepLinksReady } from '$lib/features/machines/deepLink'
  import { resolveWorkspaceLink } from '$lib/features/machines/state.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'

  let bootstrapping = $state(true)
  let bootstrapError = $state<string | null>(null)

  async function openTarget(target: OpenTarget): Promise<void> {
    try {
      switch (target.type) {
        case 'link':
          await openFolder(await resolveWorkspaceLink(target.url))
          break
        case 'folder':
          await openFolder(target.folder_path)
          break
        case 'file': {
          // Keep the project on screen when it already contains the file; else use the owner the shell suggested.
          const current = getActiveFolderPath()
          const owner = current && isPathWithin(current, target.path) ? current : target.folder_path
          await openInFolder(owner, (folder) => openDiskFile(folder, target.path, { temporary: false }), {
            resolve: true,
            expandTabs: true
          })
          break
        }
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
    let lists: ReturnType<typeof initChatLists> | undefined
    let projects: ReturnType<typeof initProjectLists> | undefined
    let activeWork: ReturnType<typeof initActiveWorkState> | undefined
    let browserEvents: (() => void) | undefined
    let browserThemeSync: (() => void) | undefined

    function dispose(): void {
      if (disposed) return
      disposed = true
      activeWork?.dispose()
      lists?.dispose()
      projects?.dispose()
      browserEvents?.()
      browserThemeSync?.()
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

        lists = initChatLists()
        projects = initProjectLists()

        await ensureTextFileSyncListeners()
        if (disposed) return

        browserEvents = initBrowserEventListeners()
        browserThemeSync = startBrowserThemeSync()

        await restoreWorkbench()
        if (disposed) return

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
    <div class="max-w-3xl rounded-xl border border-danger/40 bg-danger-bg p-4 text-left">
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
