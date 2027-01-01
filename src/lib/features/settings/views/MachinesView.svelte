<script lang="ts">
  import { onMount, tick } from 'svelte'
  import { backend } from '$lib/api/backend'
  import { getHostConnection } from '$lib/api/hostConnection.svelte'
  import { Badge } from '$lib/components/ui/badge'
  import { Button } from '$lib/components/ui/button'
  import { Input } from '$lib/components/ui/input'
  import { Spinner } from '$lib/components/ui/progress'
  import { StatusDot } from '$lib/components/ui/status-dot'
  import PairForm from '$lib/features/machines/PairForm.svelte'
  import { machineNameError, pairForm } from '$lib/features/machines/pairing.svelte'
  import { machineLabels } from '$lib/features/machines/identity'
  import { machineStatus } from '$lib/features/machines/machineStatus'
  import {
    getMachines,
    machineInventory,
    machineLoadError,
    machineName,
    onMachineDetailsChanged,
    refreshMachines,
    type MachineView
  } from '$lib/features/machines/state.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'
  import { platform } from '$lib/platform'
  import type { Member, Membership, PairedDevice } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { coalesced } from '$lib/utils/coalesce'
  import LocalServiceSection from './LocalServiceSection.svelte'
  import { LocalService } from './localService.svelte'
  import SettingRow from '../dialog/SettingRow.svelte'
  import SettingsSection from '../dialog/SettingsSection.svelte'

  // Web sessions can list machines but cannot request local service or membership details.
  const service = platform.native ? new LocalService() : null
  const machines = $derived(getMachines())
  let membership = $state.raw<Membership | null>(null)
  let members = $state.raw<Member[]>([])
  let devices = $state.raw<PairedDevice[]>([])
  let editing = $state<string | null>(null)
  let name = $state('')
  let busy = $state(false)
  let error = $state('')
  let pairFormView = $state<PairForm>()
  let loading = $state(true)
  let hidden = $state.raw<string[]>([])
  let showHidden = $state(false)
  let revision = 0
  let disposed = false
  const memberLabels = $derived(machineLabels(members))
  const deviceLabels = $derived(machineLabels(devices))
  const renameError = $derived(editing && machineNameError(machines, editing, name, 'rename'))

  // The coordinator itself is saved as a direct pairing and stays paired after leaving.
  const coordinator = $derived(machines.find((machine) => machine.id === membership?.coordinatorId))
  const coordinatorName = $derived(coordinator ? machineName(coordinator.id) : membership?.coordinatorName)
  const shared = $derived(machines.filter((machine) => machine === coordinator || machine.source === 'coordinator'))
  const listed = $derived(
    service ? machines.filter((machine) => machine !== coordinator && machine.source === 'direct') : machines
  )
  const visible = $derived(shared.filter((machine) => !hidden.includes(machine.id)))
  const joinBlocked = $derived(
    membership
      ? membership.declared
        ? `Managed by ${coordinatorName} in configuration.`
        : `Already managed by ${coordinatorName}. Leave it first.`
      : service?.coordinator
        ? 'A coordinator cannot join another list.'
        : undefined
  )

  const loadDetails = coalesced(async () => {
    if (!service || disposed || getHostConnection() !== 'connected') return
    const current = revision
    loading = true
    const [list, peers, paired] = await Promise.allSettled([
      backend.machines.membership(),
      service.refresh().then((config) => (current === revision && config?.coordinator ? backend.members.list() : [])),
      backend.devices.list()
    ])
    if (current !== revision) return
    if (list.status === 'fulfilled') membership = list.value
    if (peers.status === 'fulfilled') members = peers.value
    if (paired.status === 'fulfilled') devices = paired.value
    const failure = [list, peers, paired].find((result) => result.status === 'rejected')
    error = failure ? getErrorMessage(failure.reason) : ''
    loading = false
  })

  $effect(() => {
    if (getHostConnection() !== 'connected') revision++
  })

  const hiddenKey = 'machines.hidden'
  async function readHidden(): Promise<string[]> {
    const raw = await backend.app.stateGet(hiddenKey)
    const value: unknown = raw && JSON.parse(raw)
    return Array.isArray(value) ? value.filter((id) => typeof id === 'string') : []
  }

  onMount(() => {
    if (!service) return
    void readHidden()
      .then((ids) => (hidden = ids))
      .catch((cause) => notify.error('Could not load hidden machines', getErrorMessage(cause)))
    const stopDetails = onMachineDetailsChanged(loadDetails)
    const config = backend.serverConfig.onChanged(() => void loadDetails())
    void loadDetails()
    return () => {
      disposed = true
      revision++
      stopDetails()
      void config.then((stop) => stop()).catch(() => {})
    }
  })

  async function toggleHidden(id: string) {
    const ids = new Set(await readHidden())
    if (hidden.includes(id)) ids.delete(id)
    else ids.add(id)
    const next = [...ids]
    await backend.app.statePut(hiddenKey, JSON.stringify(next))
    hidden = next
    if (visible.length === shared.length) showHidden = false
  }

  async function perform(action: () => Promise<void>) {
    if (busy) return
    busy = true
    try {
      await action()
      editing = null
    } catch (cause) {
      notify.error('Could not update machines', getErrorMessage(cause))
    } finally {
      busy = false
    }
  }

  async function startRepair(savedName: string) {
    pairForm.input = ''
    pairForm.name = savedName
    await tick()
    pairFormView?.focus()
  }
</script>

{#snippet details(machine: MachineView)}
  <span class="block font-mono break-all select-text">{machine.id}</span>
  <span class="block font-mono break-all">{machine.addresses[0] ?? 'Through a relay'}</span>
  <span class="flex items-center gap-1.5">
    <StatusDot tone={machineStatus(machine.state).tone} />{machineStatus(machine.state).text}
    {#if machine.state === 'connected'}
      {#if machine.route === 'direct'}
        <Badge>Direct</Badge>
      {:else if machine.route === 'relay'}
        <Badge title="Traffic goes through a relay. It is slower than a direct connection.">Relayed</Badge>
      {/if}
    {/if}
    {#if machine === coordinator}<Badge>Coordinator</Badge>{/if}
  </span>
  {#if machine.lastError}<span class="text-danger">{machine.lastError}</span>{/if}
{/snippet}

{#if service}
  <LocalServiceSection {service} {coordinatorName} />
{/if}

{#if error}
  <p class="text-sm text-danger" role="alert">{error}</p>
  <Button size="sm" onclick={loadDetails}>Retry</Button>
{/if}

{#if membership}
  <SettingsSection
    title={`My machines · managed by ${coordinatorName}`}
    description={!membership.syncedAt
      ? 'Waiting for first sync'
      : coordinator?.state === 'unreachable'
        ? `Last synced ${new Date(membership.syncedAt).toLocaleString()}`
        : undefined}
  >
    {#snippet actions()}
      {#if visible.length < shared.length}
        <Button size="xs" onclick={() => (showHidden = !showHidden)}>{showHidden ? 'Hide again' : 'Show hidden'}</Button
        >
      {/if}
      {#if membership?.declared}
        <span class="text-sm text-muted">Managed by configuration</span>
      {:else}
        <Button size="xs" variant="destructive" disabled={busy} onclick={() => perform(backend.machines.leave)}
          >Leave list</Button
        >
      {/if}
    {/snippet}
    <div class="divide-y divide-edge">
      {#each showHidden ? shared : visible as machine (machine.id)}
        <SettingRow as="div" label={machineName(machine.id)} class="py-3">
          {#snippet description()}{@render details(machine)}{/snippet}
          <Button size="xs" disabled={busy} onclick={() => perform(() => toggleHidden(machine.id))}>
            {hidden.includes(machine.id) ? 'Show' : 'Hide'}
          </Button>
        </SettingRow>
      {/each}
    </div>
  </SettingsSection>
{/if}

{#if service?.config?.coordinator}
  <SettingsSection title="List members">
    {#snippet actions()}
      <Button size="xs" disabled={loading || busy} onclick={loadDetails}>Refresh</Button>
    {/snippet}
    <div class="divide-y divide-edge">
      {#each members as member (member.id)}
        <SettingRow as="div" label={memberLabels.get(member.id) ?? member.name} class="py-3">
          {#snippet description()}
            {#if member.addresses}
              <span class="block font-mono break-all">{member.addresses[0] ?? 'Through a relay'}</span>
            {/if}
            {#if member.declared && !member.joinedAt}
              Declared in configuration · Last seen never
            {:else}
              Joined {new Date(member.joinedAt).toLocaleString()} · Last seen {member.lastSeen
                ? new Date(member.lastSeen).toLocaleString()
                : 'never'}
            {/if}
          {/snippet}
          {#if member.declared}
            <span class="text-sm text-muted">Managed by configuration</span>
          {:else}
            <Button
              size="xs"
              variant="destructive"
              disabled={busy}
              onclick={() => perform(() => backend.members.remove(member.id))}>Remove</Button
            >
          {/if}
        </SettingRow>
      {:else}
        {#if !loading && !error}<p class="text-sm text-muted">No list members.</p>{/if}
      {/each}
    </div>
  </SettingsSection>
{/if}

<SettingsSection
  title={membership ? 'Paired directly' : 'Machines'}
  description={service
    ? 'Computers this machine connects to.'
    : 'Manage machines, devices and pairing in the desktop app.'}
>
  {#if machineLoadError()}
    <p class="text-sm text-danger" role="alert">{machineLoadError()}</p>
    <Button class="self-start" size="sm" onclick={refreshMachines}>Retry</Button>
  {:else if !machineInventory()}
    <Spinner label="Loading machines" />
  {:else if service}
    <PairForm
      bind:this={pairFormView}
      network={service.config?.network}
      turnOn={service.networkDisabled ? undefined : () => service.setNetwork(true)}
      {joinBlocked}
    />
  {/if}
  <div class="divide-y divide-edge">
    {#each listed as machine (machine.id)}
      <SettingRow as="div" label={machineName(machine.id)} class="py-3">
        {#snippet description()}{@render details(machine)}{/snippet}
        {#if service}
          {#if editing === machine.id}
            <form
              class="flex gap-2"
              onsubmit={(event) => {
                event.preventDefault()
                if (!renameError && name !== machine.name) void perform(() => backend.machines.rename(machine.id, name))
              }}
            >
              <div>
                <Input aria-label="New machine name" aria-invalid={!!renameError} bind:value={name} disabled={busy} />
                {#if renameError}<p class="text-sm text-danger" role="alert">{renameError}</p>{/if}
              </div>
              <Button size="sm" type="submit" disabled={busy || !!renameError || name === machine.name}>Save</Button>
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

{#if service}
  <SettingsSection title="Paired devices" description="Devices allowed to connect to this computer.">
    {#snippet actions()}
      <Button size="xs" disabled={loading || busy} onclick={loadDetails}>Refresh</Button>
    {/snippet}
    <div class="divide-y divide-edge">
      {#each devices as device (device.id)}
        <SettingRow as="div" label={deviceLabels.get(device.id) || 'Unnamed device'} class="py-3">
          {#snippet description()}
            <span class="font-mono break-all select-text">{device.id}</span>
          {/snippet}
          {#if device.declared}
            <span class="text-sm text-muted">Managed by configuration</span>
          {:else if members.some((member) => member.id === device.id)}
            <span class="text-sm text-muted">List member</span>
          {:else}
            <Button
              size="xs"
              variant="destructive"
              disabled={busy}
              onclick={() => perform(() => backend.devices.remove(device.id))}>Remove</Button
            >
          {/if}
        </SettingRow>
      {:else}
        {#if !loading && !error}<p class="text-sm text-muted">No paired devices.</p>{/if}
      {/each}
    </div>
  </SettingsSection>
{/if}
