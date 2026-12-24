<!--
  @component
  AgySection - the Antigravity (`agy acp`) bridge: enable toggle, binary discovery policy,
  status, and managed update action.
-->

<script lang="ts">
  import { backend } from '$lib/api/backend'
  import { Button } from '$lib/components/ui/button'
  import { Select } from '$lib/components/ui/select'
  import { Spinner } from '$lib/components/ui/progress'
  import { StatusDot, type StatusTone } from '$lib/components/ui/status-dot'
  import { reloadHostAccounts, type HostAccountsState } from '$lib/features/accounts/state.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'
  import type { AxoAgyBinaryPolicy, AxoAgyCredentials, AxoAgyStatus } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import SettingGroup from '../dialog/SettingGroup.svelte'
  import SettingRow from '../dialog/SettingRow.svelte'
  import SettingsSection from '../dialog/SettingsSection.svelte'
  import AxoToggleRow from './AxoToggleRow.svelte'
  import type { AxoFields } from './axoFields.svelte'

  let { host, fields, accountsState }: { host: string | null; fields: AxoFields; accountsState: HostAccountsState } =
    $props()

  const agySettings = $derived(fields.settings?.agy)
  const agy = $derived(accountsState.agy)
  const agyEnabled = $derived(agySettings?.enabled ?? agy?.enabled ?? false)
  const binaryPolicy = $derived(agySettings?.binary ?? agy?.binary ?? 'auto')
  const credentials = $derived(agySettings?.credentials ?? agy?.credentials ?? 'shared')
  let updating = $state(false)
  const canUpdate = $derived(agyEnabled && (binaryPolicy === 'auto' || binaryPolicy === 'managedOnly'))
  const busy = $derived(updating || agy?.state === 'installing')

  const BINARY_POLICIES: { value: AxoAgyBinaryPolicy; label: string }[] = [
    { value: 'auto', label: 'Auto (system, else managed)' },
    { value: 'systemOnly', label: 'System PATH only' },
    { value: 'managedOnly', label: 'Managed download' }
  ]

  const AGY_CREDENTIALS: { value: AxoAgyCredentials; label: string }[] = [
    { value: 'shared', label: 'Shared with agy' },
    { value: 'separate', label: 'Separate' }
  ]

  function formatVersion(version: string | null): string | null {
    if (!version) return null
    return version.startsWith('v') ? version : `v${version}`
  }

  function agyStatus(status: AxoAgyStatus | null): { tone: StatusTone; label: string } {
    switch (status?.state) {
      case 'ready': {
        const version = formatVersion(status.version)
        const source = status.source
        if (version && source) return { tone: 'success', label: `Ready · ${version} (${source})` }
        if (version) return { tone: 'success', label: `Ready · ${version}` }
        if (source) return { tone: 'success', label: `Ready (${source})` }
        return { tone: 'success', label: 'Ready' }
      }
      case 'installing':
        return { tone: 'working', label: 'Installing' }
      case 'failed':
        return { tone: 'danger', label: status.error ? `Failed · ${status.error}` : 'Failed' }
      default:
        return { tone: 'idle', label: 'Off' }
    }
  }

  function saveBinaryPolicy(next: AxoAgyBinaryPolicy) {
    fields.save(['agy', 'binary'], next)
  }

  function saveCredentials(next: AxoAgyCredentials) {
    fields.save(['agy', 'credentials'], next)
  }

  async function updateAgy() {
    if (!canUpdate || busy) return
    updating = true
    try {
      await backend.axo.updateAgy(host)
      await reloadHostAccounts(host)
    } catch (error) {
      notify.error('Could not update agy', getErrorMessage(error))
    } finally {
      updating = false
    }
  }
</script>

<SettingsSection title="Antigravity" description="Run Google Antigravity through its agy acp driver backend.">
  <AxoToggleRow
    {fields}
    path={['agy', 'enabled']}
    label="Enable Antigravity (agy)"
    description="Use Antigravity as an ACP provider. Turning this on downloads agy automatically if no compatible system install is found."
    checked={agyEnabled}
  />
  <SettingGroup disabled={!agyEnabled}>
    <SettingRow
      label="Binary policy"
      description={binaryPolicy === 'systemOnly'
        ? 'Uses only an agy binary found on PATH.'
        : binaryPolicy === 'managedOnly'
          ? 'Uses the agy binary managed by Axome.'
          : 'Prefers a compatible system agy on PATH, otherwise downloads a managed copy.'}
    >
      <Select
        class="w-60 shrink-0"
        aria-label="Binary policy"
        value={binaryPolicy}
        disabled={!fields.settings}
        items={BINARY_POLICIES}
        onValueChange={saveBinaryPolicy}
      />
    </SettingRow>
    <SettingRow
      label="Logins"
      description={credentials === 'separate'
        ? 'Separate: Axome keeps its own file-backed agy login on the selected host without touching the system agy CLI or OS keyring. Switching restarts agy and copies no tokens.'
        : 'Shared: sign-in and sign-out also affect the agy CLI installed on the selected host (OS keyring and ~/.gemini). Switching restarts agy and copies no tokens.'}
    >
      <Select
        class="w-44 shrink-0"
        aria-label="Logins"
        value={credentials}
        disabled={!fields.settings}
        items={AGY_CREDENTIALS}
        onValueChange={saveCredentials}
      />
    </SettingRow>
    <SettingRow label="Status" as="div">
      {#snippet description()}
        {@const status = agyStatus(agy)}
        <span class="flex items-center gap-2">
          <StatusDot tone={status.tone} label={status.label} />
          <span class={status.tone === 'danger' ? 'text-danger' : undefined}>{status.label}</span>
        </span>
      {/snippet}
      {#if canUpdate}
        <Button size="xs" variant="outline" disabled={busy} onclick={() => void updateAgy()}>
          {#if busy}<Spinner size={11} />{/if}
          Check for updates
        </Button>
      {/if}
    </SettingRow>
  </SettingGroup>
</SettingsSection>
