<script lang="ts">
  import { backend } from '$lib/api/backend'
  import * as Alert from '$lib/components/ui/alert'
  import { Button } from '$lib/components/ui/button'
  import { Input } from '$lib/components/ui/input'
  import { Spinner } from '$lib/components/ui/progress'
  import { platform } from '$lib/platform'
  import type { RelayConfig, ServerConfigView } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import type { LocalService } from './localService.svelte'
  import SettingRow from '../dialog/SettingRow.svelte'
  import SettingsSection from '../dialog/SettingsSection.svelte'

  let {
    service,
    config,
    coordinatorName
  }: { service: LocalService; config: ServerConfigView; coordinatorName?: string } = $props()

  const editable = $derived(platform.native && config.writable)
  let url = $state('')
  let token = $state('')
  let port = $state<number | ''>('')
  let pending = $state.raw<RelayConfig & { pin: string }>()
  let probing = $state(false)
  let error = $state('')
  const busy = $derived(probing || service.busy)

  function add(relay: RelayConfig) {
    return service.perform(backend.serverConfig.setRelay(relay), (next) => {
      service.config = next
      service.link = ''
      pending = undefined
      url = token = port = ''
    })
  }

  async function probe() {
    if (busy || pending || !editable) return
    probing = true
    error = ''
    const relay = { url: url.trim(), token: token || undefined, quicPort: port || undefined }
    try {
      const { trusted, pin } = await backend.serverConfig.probeRelay(relay.url)
      if (trusted) await add(relay)
      else if (pin) pending = { ...relay, pin }
      else error = 'The relay did not provide a certificate.'
    } catch (cause) {
      error = `Could not reach the relay: ${getErrorMessage(cause)}`
    } finally {
      probing = false
    }
  }
</script>

<SettingsSection title="Relays">
  <div class="divide-y divide-edge">
    {#each config.relays as relay (relay.url)}
      <SettingRow as="div" label={relay.url} class="py-3 break-all">
        {#snippet description()}
          {#if relay.home && relay.connected}
            Connected
          {:else if relay.error}
            <span class="text-danger">Error: {relay.error}</span>
          {:else}
            Standby
          {/if}
          {#if relay.managed && coordinatorName}
            · From {coordinatorName}{/if}
          {#if /^http:/i.test(relay.url)}
            <span class="block">No certificate: connections through this relay stay relayed.</span>
          {/if}
        {/snippet}
        {#if !relay.managed && editable}
          <Button
            size="xs"
            variant="destructive"
            disabled={busy}
            onclick={() => service.update(backend.serverConfig.removeRelay(relay.url))}>Remove</Button
          >
        {/if}
      </SettingRow>
    {:else}
      <p class="text-sm text-muted">
        No relays. Machines on other networks need a relay you both use, or a reachable address.
      </p>
    {/each}
  </div>
  {#if editable}
    <form
      class="flex flex-col gap-3"
      onsubmit={(event) => {
        event.preventDefault()
        void probe()
      }}
    >
      <SettingRow label="URL" stacked>
        <Input type="url" required bind:value={url} disabled={busy || !!pending} placeholder="https://relay.example" />
      </SettingRow>
      <div class="flex flex-wrap gap-3">
        <SettingRow label="Token (optional)" stacked class="min-w-0 grow">
          <Input type="password" autocomplete="off" bind:value={token} disabled={busy || !!pending} />
        </SettingRow>
        <SettingRow label="QUIC port (optional)" stacked class="w-40">
          <Input type="number" min={1} max={65535} placeholder="7842" bind:value={port} disabled={busy || !!pending} />
        </SettingRow>
      </div>
      {#if error}<p role="alert" class="text-sm text-danger">{error}</p>{/if}
      {#if pending}
        {@const relay = pending}
        <Alert.Root variant="warning">
          <div class="flex flex-col gap-2">
            This relay's certificate isn't publicly trusted. Compare this with the relay's certificate before trusting
            it:
            <code class="font-mono text-fg select-text">{relay.pin.match(/.{1,4}/g)?.join(' ')}</code>
          </div>
        </Alert.Root>
        <div class="flex gap-2">
          <Button type="button" size="sm" disabled={busy} onclick={() => add(relay)}>Trust and add</Button>
          <Button type="button" size="sm" variant="ghost" disabled={busy} onclick={() => (pending = undefined)}
            >Cancel</Button
          >
        </div>
      {:else}
        <Button type="submit" size="sm" class="self-start" disabled={busy}>
          {#if probing}<Spinner />{/if}Add relay
        </Button>
      {/if}
    </form>
  {/if}
</SettingsSection>
