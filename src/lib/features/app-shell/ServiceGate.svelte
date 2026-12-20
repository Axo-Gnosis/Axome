<script lang="ts">
  import { onMount, type Snippet } from 'svelte'
  import { Button } from '$lib/components/ui/button'
  import * as Dialog from '$lib/components/ui/dialog'
  import { Spinner } from '$lib/components/ui/progress'
  import { notify } from '$lib/features/notifications/state.svelte'
  import { getHostConnection } from '$lib/api/hostConnection.svelte'
  import { getHostClient } from '$lib/api/client'
  import { suspendKeybindings } from '$lib/features/command-palette/shortcuts/keybindings.svelte'
  import { requireNative, type LocalServiceStatus } from '$lib/platform'
  import { getErrorMessage } from '$lib/utils/client-error'
  import AppShell from './AppShell.svelte'
  import QuitWindow from './QuitWindow.svelte'

  let { children, ready }: { children: Snippet; ready: Promise<void> } = $props()
  const native = requireNative()
  let status = $state<LocalServiceStatus>({ state: 'starting' })
  let entered = $state(false)
  const connected = $derived(getHostConnection() === 'connected')
  let busy = $state(false)
  let error = $state('')
  let unsubscribe: (() => void) | undefined
  let disposed = false
  let revision = 0

  function closeError(title: string, cause: unknown) {
    const message = getErrorMessage(cause)
    if (entered && connected) notify.error(title, message)
    else error = `${title}: ${message}`
  }

  function update(next: LocalServiceStatus) {
    revision++
    status = next
    error = ''
    // Another window started or reached the service: follow it without waiting for the backoff.
    if (next.state === 'connected' && !connected) getHostClient().reconnect(false)
  }

  async function connect(action?: 'restart' | 'retry') {
    if (busy) return
    busy = true
    error = ''
    try {
      unsubscribe ??= await native.service.onStatus(update)
      if (disposed) return unsubscribe()
      if (action === 'restart') await native.service.restart()
      // The user asked: this connect may start a stopped service.
      if (action) getHostClient().reconnect(true)
      // A status event during the read supersedes the snapshot.
      const current = revision
      const snapshot = await native.service.status()
      if (current === revision) update(snapshot)
    } catch (cause) {
      error = getErrorMessage(cause)
    } finally {
      busy = false
    }
  }

  onMount(() => {
    // Native discovery can report connected before pipe_open has returned to this window.
    void ready.then(
      () => {
        entered = true
      },
      () => {}
    )
    void connect()
    return () => {
      disposed = true
      unsubscribe?.()
    }
  })

  $effect(() => {
    if (entered && !connected) return suspendKeybindings()
  })
</script>

{#snippet state()}
  <div class="flex flex-col items-center gap-4 text-center" aria-live="polite">
    {#if status.state === 'incompatible'}
      <p>The running Axome service speaks {status.serviceProtocol} and can't talk to this app.</p>
    {:else if status.state === 'unavailable'}
      <p class="break-words whitespace-pre-line">{status.message}</p>
      {#if !status.canStart}<code class="font-mono text-muted select-text">axome-server serve</code>{/if}
    {:else if !error}
      <p class="flex items-center gap-2.5">
        <Spinner />{status.state === 'starting' ? 'Starting Axome…' : 'Reconnecting to Axome…'}
      </p>
    {/if}
    {#if error}<p role="alert" class="text-danger">{error}</p>{/if}
    {#if error || entered || status.state !== 'starting'}
      <div class="flex gap-2.5">
        {#if status.state === 'incompatible'}
          <Button variant="accent" disabled={busy} onclick={() => connect('restart')}>Restart service</Button>
        {/if}
        <Button disabled={busy} onclick={() => connect('retry')}>Retry</Button>
      </div>
    {/if}
  </div>
{/snippet}

<QuitWindow onError={closeError}>
  {#snippet content(closing: boolean)}
    {#if entered}
      <AppShell {closing}>{@render children()}</AppShell>
      {#if !connected && !closing}
        <Dialog.Root open={true}>
          <Dialog.Content escapeKeydownBehavior="ignore" interactOutsideBehavior="ignore">
            <Dialog.Title class="sr-only">Axome Service</Dialog.Title>
            {@render state()}
          </Dialog.Content>
        </Dialog.Root>
      {/if}
    {:else}
      <main class="flex h-screen items-center justify-center bg-ground p-5 text-fg" inert={closing}>
        <div class="max-w-lg">{@render state()}</div>
      </main>
    {/if}
  {/snippet}
</QuitWindow>
