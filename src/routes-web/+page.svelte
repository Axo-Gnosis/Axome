<script lang="ts">
  import { onMount } from 'svelte'
  import { setHostConnection } from '$lib/api/hostConnection.svelte'
  import { registerHostTransport } from '$lib/api/transport'
  import { createWebHostTransport } from '$lib/api/transport.web'
  import AppShell from '$lib/features/app-shell/AppShell.svelte'
  import WorkbenchPage from '$lib/features/app-shell/WorkbenchPage.svelte'
  import { releaseAllEntries } from '$lib/features/chat/registry'
  import { notify } from '$lib/features/notifications/state.svelte'
  import * as terminals from '$lib/features/terminal/registry'
  import { flushWorkbench, stopWorkbenchPersistence } from '$lib/features/workbench/persistence'
  import { getDirtyTextSurfaceCount } from '$lib/features/workbench/surfaces/text/buffers.svelte'
  import { installPlatform } from '$lib/platform'
  import { createWebPlatform } from '$lib/platform/web'
  import { getErrorMessage, logClientError } from '$lib/utils/client-error'
  import { createWebRecovery } from './recovery'

  let phase = $state<'starting' | 'ready' | 'leaving'>('starting')

  onMount(() => {
    const recovery = createWebRecovery()
    const transport = createWebHostTransport({
      // `bun run dev:web` serves this shell from Vite; the dev daemon lists that
      // origin in web.allowedOrigins (.axome/scripts/dev-remote.fish).
      origin: import.meta.env.DEV
        ? ((import.meta.env.VITE_AXOME_ORIGIN as string | undefined) ?? 'http://127.0.0.1:7431')
        : window.location.href,
      onConnectionState(state) {
        if (phase === 'leaving') return
        if (state === 'reconnecting') recovery.onDisconnected()
        setHostConnection(state)
      },
      onReconnected() {
        if (phase === 'leaving') return
        void recovery.onReconnected().catch((error: unknown) => {
          if (phase === 'leaving') return
          logClientError('web recovery failed', { error })
          notify.error('Could not restore web connection', getErrorMessage(error))
        })
      },
      onLspDisconnected(serverDefinitionId) {
        if (phase !== 'leaving') recovery.onLspDisconnected(serverDefinitionId)
      }
    })

    installPlatform(createWebPlatform({ readFileBytes: (request) => transport.readFileBytes(request) }))
    registerHostTransport(transport)

    void transport.ready.then(
      () => {
        if (phase === 'starting') phase = 'ready'
      },
      () => {
        // Disposing before the first connection rejects readiness.
      }
    )

    function onVisibilityChange(): void {
      if (phase === 'leaving' || document.visibilityState !== 'hidden') return
      // Workbench storage is local, even while the host reconnects.
      try {
        flushWorkbench()
      } catch (error) {
        logClientError('web visibility flush failed', { error })
      }
    }

    function onPageShow(event: PageTransitionEvent): void {
      if (!event.persisted) return
      leave()
      document.body.inert = true
      window.location.reload()
    }

    function leave(): void {
      if (phase === 'leaving') return
      phase = 'leaving'
      document.removeEventListener('visibilitychange', onVisibilityChange)
      window.removeEventListener('pageshow', onPageShow)
      stopWorkbenchPersistence()
      terminals.releaseAll()
      releaseAllEntries()
      recovery.dispose()
      transport.dispose()
    }

    document.addEventListener('visibilitychange', onVisibilityChange)
    window.addEventListener('pageshow', onPageShow)
    return leave
  })

  $effect(() => {
    if (phase === 'leaving' || getDirtyTextSurfaceCount() === 0) return
    function onBeforeUnload(event: BeforeUnloadEvent): void {
      if (phase === 'leaving') return
      event.preventDefault()
      event.returnValue = ''
    }
    window.addEventListener('beforeunload', onBeforeUnload)
    return () => window.removeEventListener('beforeunload', onBeforeUnload)
  })
</script>

{#if phase === 'ready'}
  <AppShell>
    <WorkbenchPage />
  </AppShell>
{:else if phase === 'starting'}
  <div role="status" class="flex h-screen items-center justify-center bg-ground text-base text-muted">
    Connecting to server…
  </div>
{/if}
