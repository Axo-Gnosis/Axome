<script lang="ts">
  import { onDestroy } from 'svelte'
  import { backend } from '$lib/api/backend'
  import { Button } from '$lib/components/ui/button'
  import * as DropdownMenu from '$lib/components/ui/dropdown-menu'
  import { Select } from '$lib/components/ui/select'
  import { selectFolder } from '$lib/features/browser/state.svelte'
  import { getMachines, isMachineConnected, machineName } from '$lib/features/machines/state.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { hostOf, splitLocation } from '$lib/utils/location'
  import { ArrowDown01Icon, Folder01Icon } from '@hugeicons/core-free-icons'
  import { locationLabel, recentFolders } from './state.svelte'

  let {
    value,
    onChange,
    disabled = false
  }: {
    value: string
    onChange: (location: string) => void
    disabled?: boolean
  } = $props()

  const host = $derived(hostOf(value))
  const machines = $derived([
    { value: 'local', label: machineName(null) },
    ...getMachines()
      .filter(({ id }) => isMachineConnected(id))
      .map(({ id }) => ({ value: id, label: machineName(id) }))
  ])
  const recent = $derived(recentFolders(host))

  const owner = $derived({ value, disabled, onChange })
  let pending = $state.raw<typeof owner | null>(null)
  const choosing = $derived(pending === owner)
  onDestroy(() => {
    pending = null
  })

  async function choose(lookup: () => Promise<string | null>) {
    if (disabled || choosing) return
    const request = owner
    pending = request
    try {
      const path = await lookup()
      if (path && pending === request && owner === request) request.onChange(path)
    } catch (error) {
      if (pending === request && owner === request) notify.error('Could not open folder', getErrorMessage(error))
    } finally {
      if (pending === request) pending = null
    }
  }

  function home(machine: string | null) {
    void choose(() => backend.chats.home(machine))
  }
</script>

<div data-slot="location-picker" class="flex min-w-0 items-center gap-2.5">
  {#if host !== null || machines.length > 1}
    <Select
      aria-label="Machine"
      class="w-auto max-w-1/2"
      items={machines}
      bind:value={() => host ?? 'local', (next) => home(next === 'local' ? null : next)}
      placeholder={machineName(host)}
      disabled={disabled || choosing}
    />
  {/if}
  <DropdownMenu.Root>
    <DropdownMenu.Trigger disabled={disabled || choosing}>
      {#snippet child({ props })}
        <Button {...props} size="sm" class="min-w-0 shrink" title={splitLocation(value).path}>
          <Icon icon={Folder01Icon} size={14} class="shrink-0 text-muted" />
          <span class="truncate">{locationLabel(value)}</span>
          <Icon icon={ArrowDown01Icon} size={14} class="shrink-0 text-muted" />
        </Button>
      {/snippet}
    </DropdownMenu.Trigger>
    <DropdownMenu.Content align="start" class="max-w-sm">
      <DropdownMenu.Item onSelect={() => home(host)}>Home</DropdownMenu.Item>
      {#each recent as path (path)}
        <DropdownMenu.Item onSelect={() => !disabled && !choosing && onChange(path)}>
          <span class="truncate font-mono" title={splitLocation(path).path}>{splitLocation(path).path}</span>
        </DropdownMenu.Item>
      {/each}
      <DropdownMenu.Separator />
      <DropdownMenu.Item onSelect={() => void choose(() => selectFolder({ path: value }))}>
        Choose Folder…
      </DropdownMenu.Item>
    </DropdownMenu.Content>
  </DropdownMenu.Root>
</div>
