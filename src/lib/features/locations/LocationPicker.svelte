<script lang="ts">
  import { backend } from '$lib/api/backend'
  import { Button } from '$lib/components/ui/button'
  import * as DropdownMenu from '$lib/components/ui/dropdown-menu'
  import { Select } from '$lib/components/ui/select'
  import { selectFolder } from '$lib/features/browser/state.svelte'
  import { getMachines, machineName } from '$lib/features/machines/state.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'
  import { recentFolders } from '$lib/features/sessions/state.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { hostOf, splitLocation } from '$lib/utils/location'
  import { ArrowDown01Icon, Folder01Icon } from '@hugeicons/core-free-icons'
  import { locationLabel } from './index'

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
      .filter(({ state }) => state === 'connected')
      .map(({ id, name }) => ({ value: id, label: name }))
  ])
  const recent = $derived(recentFolders(host))
  let choosing = $state(false)

  async function home(machine: string | null) {
    choosing = true
    try {
      const path = await backend.chats.home(machine)
      if (!disabled) onChange(path)
    } catch (error) {
      notify.error('Could not open home folder', getErrorMessage(error))
    } finally {
      choosing = false
    }
  }

  async function chooseFolder() {
    const path = await selectFolder({ path: value })
    if (path && !disabled) onChange(path)
  }
</script>

<div data-slot="location-picker" class="flex min-w-0 items-center gap-2.5">
  {#if machines.length > 1}
    <Select
      aria-label="Machine"
      class="w-auto max-w-1/2"
      items={machines}
      value={host ?? 'local'}
      placeholder={machineName(host)}
      disabled={disabled || choosing}
      onValueChange={(next) => void home(next === 'local' ? null : next)}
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
      <DropdownMenu.Item onSelect={() => void home(host)}>Home</DropdownMenu.Item>
      {#each recent as path (path)}
        <DropdownMenu.Item onSelect={() => onChange(path)}>
          <span class="truncate font-mono" title={splitLocation(path).path}>{splitLocation(path).path}</span>
        </DropdownMenu.Item>
      {/each}
      <DropdownMenu.Separator />
      <DropdownMenu.Item onSelect={() => void chooseFolder()}>Choose Folder…</DropdownMenu.Item>
    </DropdownMenu.Content>
  </DropdownMenu.Root>
</div>
