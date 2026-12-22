<!--
  @component
  PiSection — the pi bridge: whether Axome publishes pi's accounts, whose login files it
  uses, and its status. New pi accounts are added through the unified Add Provider dialog.
-->

<script lang="ts">
  import { Select } from '$lib/components/ui/select'
  import { StatusDot, type StatusTone } from '$lib/components/ui/status-dot'
  import { reloadHostAccounts, type HostAccountsState } from '$lib/features/accounts/state.svelte'
  import type { AxoPiCredentials, AxoPiStatus } from '$lib/types/backend'
  import SettingGroup from '../dialog/SettingGroup.svelte'
  import SettingRow from '../dialog/SettingRow.svelte'
  import SettingsSection from '../dialog/SettingsSection.svelte'
  import AxoToggleRow from './AxoToggleRow.svelte'
  import type { AxoFields } from './axoFields.svelte'

  let { host, fields, accountsState }: { host: string | null; fields: AxoFields; accountsState: HostAccountsState } =
    $props()

  const piSettings = $derived(fields.settings?.pi)
  const pi = $derived(accountsState.pi)
  const piEnabled = $derived(piSettings?.enabled ?? pi?.enabled ?? true)
  const piRunning = $derived(pi?.state === 'running')
  const piAccounts = $derived(accountsState.providers.filter((provider) => provider.via === 'pi').length)

  const PI_CREDENTIALS: { value: AxoPiCredentials; label: string }[] = [
    { value: 'shared', label: 'Shared with pi' },
    { value: 'separate', label: 'Separate' }
  ]

  function piStatus(status: AxoPiStatus | null): { tone: StatusTone; label: string } {
    switch (status?.state) {
      case 'running':
        return { tone: 'success', label: `Running · ${piAccounts} ${piAccounts === 1 ? 'account' : 'accounts'}` }
      case 'starting':
        return { tone: 'working', label: 'Starting' }
      case 'failed':
        return { tone: 'danger', label: status.error ?? 'pi could not start' }
      default:
        return { tone: 'idle', label: 'Off' }
    }
  }

  // While pi starts, read again after each completed read; a start with no accounts
  // changes no registry, so no event would report it.
  $effect(() => {
    if (pi?.state !== 'starting') return
    const timer = setTimeout(() => void reloadHostAccounts(host), 1000)
    return () => clearTimeout(timer)
  })

  function saveCredentials(next: AxoPiCredentials) {
    fields.save(['pi', 'credentials'], next)
  }
</script>

<SettingsSection title="pi" description="Use the accounts pi signs in to, through pi's own library.">
  <AxoToggleRow
    {fields}
    path={['pi', 'enabled']}
    label="Use pi accounts"
    description="Publish the accounts pi is signed in to. Needs Bun."
    checked={piEnabled}
  />
  <SettingGroup disabled={!piEnabled}>
    <SettingRow
      label="Logins"
      description={piSettings?.credentials === 'separate'
        ? 'Separate: Axome keeps its own pi login files on the selected host. Switching restarts pi and copies no tokens.'
        : 'Shared: sign-in and sign-out also affect the pi installed on the selected host (PI_CODING_AGENT_DIR or ~/.pi/agent). Switching restarts pi and copies no tokens.'}
    >
      <Select
        class="w-44 shrink-0"
        aria-label="Logins"
        value={piSettings?.credentials ?? 'shared'}
        disabled={!fields.settings}
        items={PI_CREDENTIALS}
        onValueChange={saveCredentials}
      />
    </SettingRow>
    <SettingRow label="Status" as="div">
      {#snippet description()}
        {@const status = piStatus(pi)}
        <span class="flex flex-col gap-1">
          <span class="flex items-center gap-2">
            <StatusDot tone={status.tone} label={status.label} />
            <span class={status.tone === 'danger' ? 'text-danger' : undefined}>{status.label}</span>
          </span>
          {#if piRunning && pi?.credentials === 'shared' && !pi.setUp}
            <span class="text-subtle">No pi logins on this machine yet. Add one via Add Provider above.</span>
          {:else if piRunning && piAccounts === 0}
            <span class="text-subtle">Add pi accounts through Add Provider above.</span>
          {/if}
        </span>
      {/snippet}
    </SettingRow>
  </SettingGroup>
</SettingsSection>
