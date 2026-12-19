<script lang="ts">
  import { onMount } from 'svelte'
  import { backend } from '$lib/api/backend'
  import * as Alert from '$lib/components/ui/alert'
  import { Button } from '$lib/components/ui/button'
  import { Spinner } from '$lib/components/ui/progress'
  import { Switch } from '$lib/components/ui/switch'
  import { getLocalWorkingChatCount } from '$lib/features/active-work/state.svelte'
  import { confirmServiceAction } from '$lib/features/app-actions/actions.svelte'
  import { machineName } from '$lib/features/machines/state.svelte'
  import { platform } from '$lib/platform'
  import type { ServerConfigView } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import SettingRow from '../dialog/SettingRow.svelte'
  import SettingsSection from '../dialog/SettingsSection.svelte'

  let config = $state<ServerConfigView>()
  let link = $state('')
  let error = $state('')
  let busy = $state(false)
  let revision = 0
  const count = $derived(getLocalWorkingChatCount())

  // A reconnect replaces the service, invalidating any pending response or link.
  async function perform<T>(request: Promise<T>, apply: (result: T) => void) {
    const current = ++revision
    busy = true
    error = ''
    try {
      const next = await request
      if (current === revision) apply(next)
    } catch (cause) {
      if (current === revision) error = getErrorMessage(cause)
    } finally {
      if (current === revision) busy = false
    }
  }

  function load(enabled?: boolean) {
    link = ''
    const request = enabled === undefined ? backend.serverConfig.get() : backend.serverConfig.setNetwork(enabled)
    return perform(request, (next) => (config = next))
  }

  onMount(() => {
    const listener = platform.native?.service
      .onStatus(({ state }) => {
        if (state === 'connected') void load()
      })
      .catch((cause) => {
        error = getErrorMessage(cause)
      })
    void load()
    return () => {
      void listener?.then((stop) => stop?.())
    }
  })

  $effect(() => {
    if (!link) return
    const timer = setTimeout(() => (link = ''), 10 * 60_000)
    return () => clearTimeout(timer)
  })
</script>

<SettingsSection title="This computer">
  {#if error}<p role="alert" class="text-sm text-danger">{error}</p>{/if}
  {#if config}
    {@const { listenOverridden, writable, configPath, machineId } = config}
    <SettingRow label="Name" as="div">{machineName(null)}</SettingRow>
    <SettingRow label="Machine ID" as="div">
      {#snippet description()}
        <span class="font-mono break-all select-text">{machineId}</span>
      {/snippet}
      <Button size="xs" disabled={busy} onclick={() => perform(platform.clipboard.writeText(machineId), () => {})}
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
          {/if}
        {/snippet}
        <Switch
          bind:checked={() => config?.network ?? false, (enabled) => void load(enabled)}
          disabled={busy || listenOverridden || !writable}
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
          <SettingRow label="Pairing link" as="div">
            {#snippet description()}
              <span class="block font-mono break-all select-text">{link}</span>
              Valid for 10 minutes
            {/snippet}
            <Button size="sm" disabled={busy} onclick={() => perform(platform.clipboard.writeText(link), () => {})}
              >Copy</Button
            >
          </SettingRow>
        {:else}
          <Button
            class="self-start"
            size="sm"
            disabled={busy}
            onclick={() => perform(backend.pairing.create(null), (value) => (link = value))}>Pair a device</Button
          >
        {/if}
      {/if}
    {:else}
      <SettingRow label="Allow other machines to connect" as="div">{config.network ? 'On' : 'Off'}</SettingRow>
    {/if}
  {:else if busy}
    <Spinner label="Loading service settings" />
  {:else}
    <Button class="self-start" size="sm" onclick={() => load()}>Retry</Button>
  {/if}
</SettingsSection>
