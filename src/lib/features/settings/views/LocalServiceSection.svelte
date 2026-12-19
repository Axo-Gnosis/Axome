<script lang="ts">
  import { backend } from '$lib/api/backend'
  import * as Alert from '$lib/components/ui/alert'
  import { Button } from '$lib/components/ui/button'
  import { Spinner } from '$lib/components/ui/progress'
  import { Switch } from '$lib/components/ui/switch'
  import { getLocalWorkingChatCount } from '$lib/features/active-work/state.svelte'
  import { confirmServiceAction } from '$lib/features/app-actions/actions.svelte'
  import { platform } from '$lib/platform'
  import type { LocalService } from './localService.svelte'
  import SettingRow from '../dialog/SettingRow.svelte'
  import SettingsSection from '../dialog/SettingsSection.svelte'

  let { service, managed }: { service: LocalService; managed: boolean } = $props()
  const { config, busy, link, error } = $derived(service)
  const count = $derived(getLocalWorkingChatCount())

  function createLink(join: boolean) {
    return service.perform(backend.pairing.create(null, join), (value) => (service.link = value))
  }
</script>

<SettingsSection title="This computer">
  {#if error}<p role="alert" class="text-sm text-danger">{error}</p>{/if}
  {#if config}
    {@const { listenOverridden, writable, configPath, machineId } = config}
    <SettingRow label="Name" as="div">{config.machineName}</SettingRow>
    <SettingRow label="Machine ID" as="div">
      {#snippet description()}
        <span class="font-mono break-all select-text">{machineId}</span>
      {/snippet}
      <Button size="xs" disabled={busy} onclick={() => service.perform(platform.clipboard.writeText(machineId))}
        >Copy ID</Button
      >
    </SettingRow>
    {#if platform.native}
      <SettingRow label="Allow other machines to connect">
        {#snippet description()}
          {#if listenOverridden}
            Set by the service's --listen option
          {:else if !writable}
            Managed by a read-only config file: <span class="font-mono break-all">{configPath}</span>
          {:else if service.coordinator}
            Turn off the shared machine list first to stop accepting connections.
          {/if}
        {/snippet}
        <Switch
          bind:checked={() => config?.network ?? false, (enabled) => void service.setNetwork(enabled)}
          disabled={service.networkDisabled}
        />
      </SettingRow>
      <SettingRow label="Keep my machine list on this computer">
        {#snippet description()}
          {#if managed}
            Leave the current list first.
          {:else if !config.network}
            Requires “Allow other machines to connect”.
          {/if}
        {/snippet}
        <Switch
          bind:checked={() => service.coordinator, (enabled) => void service.setCoordinator(enabled)}
          disabled={busy || !writable || !config.network || managed}
        />
      </SettingRow>
      {#if config.restartRequired}
        <Alert.Root variant="warning" class="flex-wrap items-center justify-between">
          Restart the service to apply.
          <Button size="sm" disabled={busy} onclick={() => confirmServiceAction('restart')}>
            Restart service{count === null ? '' : ` (${count} ${count === 1 ? 'chat' : 'chats'} working)`}
          </Button>
        </Alert.Root>
      {:else if config.network}
        {#if link}
          <SettingRow label={link.endsWith('?join') ? 'Join link' : 'Pairing link'} as="div">
            {#snippet description()}
              <span class="block font-mono break-all select-text">{link}</span>
              Valid for 10 minutes
            {/snippet}
            <Button size="sm" disabled={busy} onclick={() => service.perform(platform.clipboard.writeText(link))}
              >Copy</Button
            >
            <Button size="sm" variant="ghost" onclick={() => (service.link = '')}>Done</Button>
          </SettingRow>
        {:else}
          <div class="flex flex-wrap gap-2">
            {#if config.coordinator}
              <Button size="sm" disabled={busy} onclick={() => createLink(true)}>Add a machine to my list</Button>
            {/if}
            <Button size="sm" disabled={busy} onclick={() => createLink(false)}>Pair a device</Button>
          </div>
        {/if}
      {/if}
    {:else}
      <SettingRow label="Allow other machines to connect" as="div">{config.network ? 'On' : 'Off'}</SettingRow>
      <SettingRow label="Keep my machine list on this computer" as="div">{config.coordinator ? 'On' : 'Off'}</SettingRow
      >
    {/if}
  {:else if busy}
    <Spinner label="Loading service settings" />
  {:else}
    <Button class="self-start" size="sm" onclick={() => service.load()}>Retry</Button>
  {/if}
</SettingsSection>
