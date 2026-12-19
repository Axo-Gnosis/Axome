<script lang="ts">
  import { onMount, tick } from 'svelte'
  import { backend } from '$lib/api/backend'
  import { Button } from '$lib/components/ui/button'
  import { Input } from '$lib/components/ui/input'
  import { Spinner } from '$lib/components/ui/progress'
  import { StatusDot } from '$lib/components/ui/status-dot'
  import PairForm from '$lib/features/machines/PairForm.svelte'
  import { pairForm } from '$lib/features/machines/pairing.svelte'
  import { machineTone } from '$lib/features/machines/machineTone'
  import { getMachines, machineInventory, machineLoadError, refreshMachines } from '$lib/features/machines/state.svelte'
  import { platform } from '$lib/platform'
  import type { PairedDevice } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import LocalServiceSection from './LocalServiceSection.svelte'
  import SettingRow from '../dialog/SettingRow.svelte'
  import SettingsSection from '../dialog/SettingsSection.svelte'

  const machines = $derived(getMachines())
  let devices = $state.raw<PairedDevice[]>([])
  let editing = $state<string | null>(null)
  let name = $state('')
  let busy = $state(false)
  let error = $state('')
  let deviceError = $state('')

  async function perform(action: () => Promise<void>, device = false) {
    if (busy) return
    busy = true
    if (device) deviceError = ''
    else error = ''
    try {
      await action()
      if (device) devices = await backend.devices.list()
      else editing = null
    } catch (cause) {
      if (device) deviceError = getErrorMessage(cause)
      else error = getErrorMessage(cause)
    } finally {
      busy = false
    }
  }

  function loadDevices(remove?: string) {
    return perform(async () => {
      if (remove) await backend.devices.remove(remove)
    }, true)
  }

  onMount(() => void loadDevices())

  async function startRepair(machineName: string) {
    pairForm.input = ''
    pairForm.name = machineName
    await tick()
    const field = document.getElementById('remote-pair-input')
    field?.scrollIntoView({ block: 'nearest' })
    field?.focus()
  }
</script>

<LocalServiceSection />

<SettingsSection title="Machines" description="Computers this machine connects to.">
  {#if machineLoadError()}
    <p class="text-sm text-danger" role="alert">{machineLoadError()}</p>
    <Button class="self-start" size="sm" onclick={refreshMachines}>Retry</Button>
  {:else if !machineInventory()}
    <Spinner label="Loading machines" />
  {:else if platform.native}
    <PairForm />
  {/if}
  {#if error}<p class="text-sm text-danger" role="alert">{error}</p>{/if}
  <div class="divide-y divide-edge">
    {#each machines as machine (machine.id)}
      <SettingRow as="div" label={machine.name} class="py-3">
        {#snippet description()}
          <span class="block font-mono break-all">{machine.address}</span>
          <span class="flex items-center gap-1.5">
            <StatusDot tone={machineTone(machine.state)} />{machine.state}
          </span>
          {#if machine.lastError}<span class="text-danger">{machine.lastError}</span>{/if}
        {/snippet}
        {#if platform.native && machine.source === 'direct'}
          {#if editing === machine.id}
            <form
              class="flex gap-2"
              onsubmit={(event) => {
                event.preventDefault()
                void perform(() => backend.machines.rename(machine.id, name))
              }}
            >
              <Input aria-label="New machine name" bind:value={name} disabled={busy} />
              <Button
                size="sm"
                type="submit"
                disabled={busy || !/^[A-Za-z0-9_-]+$/.test(name) || machines.some((m) => m.name === name)}>Save</Button
              >
              <Button size="sm" type="button" disabled={busy} onclick={() => (editing = null)}>Cancel</Button>
            </form>
          {:else}
            <Button
              size="xs"
              disabled={busy}
              onclick={() => {
                editing = machine.id
                name = machine.name
              }}>Rename</Button
            >
            <Button size="xs" disabled={busy} onclick={() => startRepair(machine.name)}>Re-pair</Button>
            <Button
              size="xs"
              variant="destructive"
              disabled={busy}
              onclick={() => perform(() => backend.machines.remove(machine.id))}>Remove</Button
            >
          {/if}
        {/if}
      </SettingRow>
    {:else}
      {#if machineInventory()}<p class="text-sm text-muted">No machines paired yet.</p>{/if}
    {/each}
  </div>
</SettingsSection>

<SettingsSection title="Paired devices" description="Devices allowed to connect to this computer.">
  {#snippet actions()}
    <Button size="xs" disabled={busy} onclick={() => loadDevices()}>Refresh</Button>
  {/snippet}
  {#if deviceError}<p class="text-sm text-danger" role="alert">{deviceError}</p>{/if}
  <div class="divide-y divide-edge">
    {#each devices as device (device.fingerprint)}
      <SettingRow as="div" label={device.name || 'Unnamed device'} class="py-3">
        {#snippet description()}
          <span class="font-mono break-all select-text">{device.fingerprint}</span>
        {/snippet}
        {#if device.declared}
          <span class="text-sm text-muted">Managed by configuration</span>
        {:else if platform.native}
          <Button size="xs" variant="destructive" disabled={busy} onclick={() => loadDevices(device.fingerprint)}
            >Remove</Button
          >
        {/if}
      </SettingRow>
    {:else}
      {#if !busy && !deviceError}<p class="text-sm text-muted">No paired devices.</p>{/if}
    {/each}
  </div>
</SettingsSection>
