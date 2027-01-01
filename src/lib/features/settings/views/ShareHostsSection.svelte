<!--
  @component
  ShareHostsSection — pairing form (with link preview & machine-link handoff)
  and per-host status/actions for Settings → Sharing.
-->

<script lang="ts">
  import { onMount } from 'svelte'
  import { backend } from '$lib/api/backend'
  import * as Alert from '$lib/components/ui/alert'
  import { Badge } from '$lib/components/ui/badge'
  import { Button } from '$lib/components/ui/button'
  import { Checkbox } from '$lib/components/ui/checkbox'
  import { Input } from '$lib/components/ui/input'
  import { StatusDot, statusToneText } from '$lib/components/ui/status-dot'
  import { confirmAsync } from '$lib/features/confirm/service.svelte'
  import { openPairLink } from '$lib/features/machines/actions'
  import { parsePairLink } from '$lib/features/machines/pairing.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'
  import { formatBytes, formatRetention, hostStatusTone } from '$lib/features/sharing/format'
  import {
    getShareHosts,
    getShareHostStatuses,
    recordShareHostStatus,
    sharePairForm
  } from '$lib/features/sharing/state.svelte'
  import { platform } from '$lib/platform'
  import type { ShareHost, ShareHostStatus } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { copyToClipboard } from '$lib/utils/clipboard'
  import SettingRow from '../dialog/SettingRow.svelte'
  import SettingsSection from '../dialog/SettingsSection.svelte'

  let {
    onHostRemoved
  }: {
    onHostRemoved?: (hostId: string) => void
  } = $props()

  const hosts = $derived(getShareHosts())
  const statuses = $derived(getShareHostStatuses())

  let isCoordinator = $state(false)
  let pairing = $state(false)
  let pairError = $state('')
  let busyHostId = $state<string | null>(null)
  let testingHostId = $state<string | null>(null)

  const pairInput = $derived(sharePairForm.input.trim())
  const typingPairLink = $derived(pairInput.startsWith('axome-pair:'))
  const parsedLink = $derived(typingPairLink ? parsePairLink(pairInput) : null)

  function statusFor(hostId: string): ShareHostStatus | undefined {
    return statuses.find((entry) => entry.id === hostId)
  }

  function resetPairForm(): void {
    sharePairForm.input = ''
    sharePairForm.name = ''
    sharePairForm.shareWithFleet = false
    pairError = ''
  }

  function handoffToMachines(): void {
    const link = pairInput
    resetPairForm()
    openPairLink(link)
  }

  async function loadCoordinatorState(): Promise<void> {
    if (!platform.native) return
    try {
      const config = await backend.serverConfig.get()
      isCoordinator = config.coordinator
    } catch {
      isCoordinator = false
    }
  }

  onMount(() => {
    void loadCoordinatorState()
    if (!platform.native) return
    const listener = backend.serverConfig.onChanged(() => void loadCoordinatorState())
    return () => {
      listener.then((unsubscribe) => unsubscribe()).catch(() => {})
    }
  })

  async function pairHost(): Promise<void> {
    if (!parsedLink?.share || pairing) return
    pairing = true
    pairError = ''
    try {
      const host = await backend.share.pairHost(
        pairInput,
        sharePairForm.name.trim(),
        isCoordinator && sharePairForm.shareWithFleet
      )
      resetPairForm()
      notify.success(`Paired share host ${host.name}`, host.baseDomain)
    } catch (error) {
      pairError = getErrorMessage(error)
    } finally {
      pairing = false
    }
  }

  async function setDefault(host: ShareHost): Promise<void> {
    if (busyHostId) return
    busyHostId = host.id
    try {
      await backend.share.setDefaultHost(host.id)
    } catch (error) {
      notify.error('Set default host failed', getErrorMessage(error))
    } finally {
      busyHostId = null
    }
  }

  async function testHost(host: ShareHost): Promise<void> {
    if (testingHostId) return
    testingHostId = host.id
    try {
      const next = await backend.share.testHost(host.id)
      recordShareHostStatus(next)
      if (next.connected) {
        notify.info(`${host.name} reachable`, `${next.activeArtifacts} active`)
      } else {
        notify.error(`${host.name} unreachable`, next.error ?? 'Connection failed')
      }
    } catch (error) {
      notify.error('Test host failed', getErrorMessage(error))
    } finally {
      testingHostId = null
    }
  }

  async function removeHost(host: ShareHost): Promise<void> {
    if (busyHostId) return
    try {
      const confirmed = await confirmAsync({
        title: `Remove share host “${host.name}”?`,
        message: `Disconnects ${host.baseDomain} from this machine. Artifacts already hosted there remain live until revoked or expired.`,
        confirmLabel: 'Remove',
        run: async () => {
          busyHostId = host.id
          try {
            await backend.share.removeHost(host.id)
            onHostRemoved?.(host.id)
          } finally {
            busyHostId = null
          }
        }
      })
      if (confirmed) notify.info('Share host removed', host.name)
    } catch (error) {
      notify.error('Remove host failed', getErrorMessage(error))
    }
  }
</script>

<SettingsSection title="Share Hosts" description="Pair axome-share hosts to publish and manage artifacts.">
  {#if platform.native}
    <form
      class="flex flex-col gap-3"
      onsubmit={(event) => {
        event.preventDefault()
        void pairHost()
      }}
    >
      <div class="flex flex-wrap items-center gap-2">
        <!-- Mask once it looks like a pairing link because it carries a single-use token. -->
        <Input
          type={typingPairLink ? 'password' : 'text'}
          class="min-w-64 flex-1 font-mono text-sm"
          placeholder="axome-pair://…?share&u=…"
          aria-label="Share host pairing link"
          autocomplete="off"
          spellcheck={false}
          bind:value={sharePairForm.input}
          disabled={pairing}
          oninput={() => (pairError = '')}
        />
        <Input
          class="w-44 shrink-0 text-sm"
          placeholder="Name (optional)"
          aria-label="Share host name"
          bind:value={sharePairForm.name}
          disabled={pairing}
        />
        <Button type="submit" size="sm" variant="accent" disabled={pairing || !parsedLink?.share}>
          {pairing ? 'Pairing…' : 'Pair'}
        </Button>
      </div>

      {#if typingPairLink && !parsedLink}
        <p class="text-sm text-danger" role="alert">
          Incomplete link. Copy the whole line starting with axome-pair://.
        </p>
      {:else if parsedLink && !parsedLink.share}
        <Alert.Root variant="warning">
          <div class="flex flex-wrap items-center justify-between gap-2">
            <p class="m-0 text-sm">This is a machine pairing link — pair it in <strong>Settings → Machines</strong>.</p>
            <Button type="button" size="xs" variant="outline" onclick={handoffToMachines}>Open Machines</Button>
          </div>
        </Alert.Root>
      {:else if parsedLink?.share}
        <dl class="grid grid-cols-[6rem_1fr] gap-x-3 gap-y-1 rounded-lg border border-edge bg-surface p-3 text-sm">
          <dt class="text-muted">Domain</dt>
          <dd class="font-mono break-all text-fg">{parsedLink.baseDomain}</dd>
          <dt class="text-muted">Host ID</dt>
          <dd class="font-mono text-fg" title={parsedLink.id}>{parsedLink.id.slice(0, 8)}…{parsedLink.id.slice(-8)}</dd>
          <dt class="text-muted">Address</dt>
          <dd class="font-mono break-all text-fg">{parsedLink.addresses[0] ?? 'Through a relay'}</dd>
          {#if parsedLink.relays.length > 0}
            <dt class="text-muted">Relays</dt>
            <dd class="font-mono break-all text-fg">{parsedLink.relays.map(({ url }) => url).join(', ')}</dd>
          {/if}
        </dl>
      {/if}

      {#if isCoordinator}
        <label class="flex items-center gap-2 text-sm text-fg">
          <Checkbox bind:checked={sharePairForm.shareWithFleet} disabled={pairing} />
          Share with fleet (coordinator)
        </label>
      {/if}

      {#if pairError}
        <p class="text-sm text-danger" role="alert">{pairError}</p>
      {/if}
    </form>
  {/if}

  <div class="divide-y divide-edge">
    {#each hosts as host (host.id)}
      {@const status = statusFor(host.id)}
      {@const tone = hostStatusTone(status)}
      {@const busy = busyHostId === host.id || testingHostId === host.id}
      <SettingRow as="div" label={host.name} class="items-start py-4">
        {#snippet description()}
          <div class="flex flex-col gap-1.5">
            <div class="flex flex-wrap items-center gap-2">
              <StatusDot tone={tone.tone} size="sm" />
              <span class="font-mono text-xs text-fg">{host.baseDomain}</span>
              {#if host.isDefault}
                <Badge variant="accent">Default</Badge>
              {/if}
              {#if host.source === 'coordinator'}
                <Badge>Coordinator</Badge>
              {/if}
            </div>
            <div class="flex flex-wrap items-center gap-x-4 gap-y-1 text-xs">
              <span class={statusToneText[tone.tone]}>Status: {tone.text}</span>
              <span class="font-mono text-muted">Active: {status ? status.activeArtifacts : '—'}</span>
              <span class="font-mono text-muted">
                Storage: {status
                  ? status.limits
                    ? `${formatBytes(status.usedBytes)} / ${formatBytes(status.limits.maxTotalBytes)}`
                    : formatBytes(status.usedBytes)
                  : '—'}
              </span>
              <span class="font-mono text-muted">
                Retention: {status?.limits ? formatRetention(status.limits.maxVersionsPerArtifact) : '—'}
              </span>
              <span class="font-mono text-muted">
                Max bundle: {status?.limits ? formatBytes(status.limits.maxArtifactBytes) : '—'}
              </span>
            </div>
          </div>
        {/snippet}

        <div class="flex flex-wrap items-center justify-end gap-1.5">
          {#if platform.native && !host.isDefault}
            <Button size="xs" disabled={busy} onclick={() => void setDefault(host)}>Set Default</Button>
          {/if}
          <Button size="xs" disabled={busy} onclick={() => void testHost(host)}>
            {testingHostId === host.id ? 'Testing…' : 'Test'}
          </Button>
          <Button size="xs" variant="ghost" onclick={() => void copyToClipboard(host.id, 'Copy host ID failed')}>
            Copy ID
          </Button>
          {#if host.declared}
            <span class="text-sm text-muted">Managed by configuration</span>
          {:else if platform.native && (host.source !== 'coordinator' || isCoordinator)}
            <Button size="xs" variant="destructive" disabled={busy} onclick={() => void removeHost(host)}>
              Remove
            </Button>
          {/if}
        </div>
      </SettingRow>
    {:else}
      <p class="py-2 text-sm text-muted">No share hosts paired yet.</p>
    {/each}
  </div>
</SettingsSection>
