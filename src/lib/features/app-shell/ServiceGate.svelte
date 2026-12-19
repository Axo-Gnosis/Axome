<script lang="ts">
  import { onMount, type Snippet } from 'svelte'
  import { Button } from '$lib/components/ui/button'
  import * as Dialog from '$lib/components/ui/dialog'
  import { Spinner } from '$lib/components/ui/progress'
  import { markActiveWorkDisconnected, refreshActiveWork } from '$lib/features/active-work/state.svelte'
  import { suspendKeybindings } from '$lib/features/command-palette/shortcuts/keybindings.svelte'
  import { requireNative, type LocalServiceStatus } from '$lib/platform'
  import { getErrorMessage, logClientError } from '$lib/utils/client-error'

  let { children }: { children: Snippet } = $props()
  const native = requireNative()
  let status = $state<LocalServiceStatus>({ state: 'starting' })
  let entered = $state(false)
  let busy = $state(false)
  let error = $state('')
  let unsubscribe: (() => void) | undefined
  let disposed = false
  let revision = 0

  function update(next: LocalServiceStatus) {
    revision++
    if (entered && next.state !== status.state) {
      if (next.state === 'connected') {
        void refreshActiveWork().catch((cause) => logClientError('Local active work refresh failed', { cause }))
      } else if (status.state === 'connected') {
        markActiveWorkDisconnected()
      }
    }
    status = next
    error = ''
    if (next.state === 'connected') entered = true
  }

  async function connect(action?: 'restart' | 'retry') {
    if (busy) return
    busy = true
    error = ''
    try {
      unsubscribe ??= await native.service.onStatus(update)
      if (disposed) return unsubscribe()
      if (action) await native.service[action]()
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
    void native.window.ready().catch((cause) => logClientError('Window ready failed', { cause }))
    void connect()
    return () => {
      disposed = true
      unsubscribe?.()
    }
  })

  $effect(() => {
    if (entered && status.state !== 'connected') return suspendKeybindings()
  })
</script>

{#snippet state()}
  <div class="flex flex-col items-center gap-4 text-center" aria-live="polite">
    {#if status.state === 'incompatible'}
      <p>The running Axome service is version {status.serviceVersion} and can't talk to this app.</p>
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

{#if entered}
  {@render children()}
  {#if status.state !== 'connected'}
    <Dialog.Root open={true}>
      <Dialog.Content escapeKeydownBehavior="ignore" interactOutsideBehavior="ignore">
        <Dialog.Title class="sr-only">Axome Service</Dialog.Title>
        {@render state()}
      </Dialog.Content>
    </Dialog.Root>
  {/if}
{:else}
  <main class="flex h-screen items-center justify-center bg-ground p-5 text-fg">
    <div class="max-w-lg">{@render state()}</div>
  </main>
{/if}
