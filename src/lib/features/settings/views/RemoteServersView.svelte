<script lang="ts">
  import { onMount, tick } from 'svelte'
  import { backend } from '$lib/api/backend'
  import { platform, requireNative } from '$lib/platform'
  import { Button } from '$lib/components/ui/button'
  import { Input } from '$lib/components/ui/input'
  import { getErrorMessage } from '$lib/utils/client-error'
  import RemotePairForm from '$lib/features/remotes/RemotePairForm.svelte'
  import { pairForm } from '$lib/features/remotes/state.svelte'
  import { remoteTone } from '$lib/features/remotes/remoteTone'
  import { StatusDot } from '$lib/components/ui/status-dot'
  import { getRemoteStatus, refreshRemoteStatus, watchRemoteStatuses } from '$lib/features/remotes/status.svelte'
  import type { RemoteSettings } from '$lib/types/backend'
  import LocalServiceSection from './LocalServiceSection.svelte'
  import SettingRow from '../dialog/SettingRow.svelte'
  import SettingsSection from '../dialog/SettingsSection.svelte'

  let remotes = $state<Record<string, RemoteSettings>>({})
  let renameServer = $state<string | null>(null)
  let name = $state('')
  let busy = $state<string | null>(null)
  let error = $state('')
  let loaded = $state(false)
  let deviceFingerprint = $state('')

  onMount(() => {
    const stopStatuses = watchRemoteStatuses()
    let disposed = false
    requireNative()
      .remotes.clientFingerprint()
      .then((value) => {
        if (!disposed) deviceFingerprint = value
      })
      .catch((cause) => {
        if (!disposed) error = getErrorMessage(cause)
      })
    let generation = 0
    async function refresh() {
      if (disposed) return
      const current = ++generation
      try {
        // No folder argument: remotes always belong to this desktop's global settings.
        const { settings } = await backend.settings.getEffective()
        if (disposed || current !== generation) return
        remotes = settings.remotes
        loaded = true
        await Promise.all(Object.keys(remotes).map(refreshRemoteStatus))
      } catch (cause) {
        if (!disposed) error = getErrorMessage(cause)
      }
    }
    const listeners = [
      backend.settings.onChanged(({ layer }) => {
        if (layer === 'global') void refresh()
      })
    ]
    // Fetch after subscribing so no transition lands between the two.
    void Promise.allSettled(listeners).then(() => refresh())
    return () => {
      disposed = true
      stopStatuses()
      for (const listener of listeners) void listener.then((cleanup) => cleanup()).catch(() => {})
    }
  })

  async function change(server: string, action: 'rename' | 'remove') {
    if (busy) return
    busy = server
    error = ''
    try {
      if (action === 'rename') await requireNative().remotes.rename(server, name)
      else await requireNative().remotes.remove(server)
      remotes = (await backend.settings.getEffective()).settings.remotes
      renameServer = null
    } catch (cause) {
      error = getErrorMessage(cause)
    } finally {
      busy = null
    }
  }

  async function copy(value: string) {
    try {
      await platform.clipboard.writeText(value)
    } catch {
      error = 'Could not copy to the clipboard.'
    }
  }

  // Re-pair runs through the page's pairing form, targeted at this server.
  async function startRepair(server: string) {
    pairForm.input = ''
    pairForm.name = server
    await tick()
    const field = document.getElementById('remote-pair-input')
    field?.scrollIntoView({ block: 'nearest' })
    field?.focus()
  }
</script>

{#if platform.native}<LocalServiceSection />{/if}

<SettingsSection title="This Device">
  <SettingRow label="Fingerprint" as="div">
    {#snippet description()}
      <span class="block">
        Servers admit this fingerprint once paired, or when it is listed in their <span class="font-mono"
          >authorizedKeys</span
        >.
      </span>
      <span class="block font-mono break-all">{deviceFingerprint || 'Loading…'}</span>
    {/snippet}
    <Button size="xs" disabled={!deviceFingerprint} onclick={() => copy(deviceFingerprint)}>Copy Fingerprint</Button>
  </SettingRow>
</SettingsSection>

<RemotePairForm {remotes} />

<SettingsSection
  title="Saved Servers"
  description="A server cannot be renamed or removed while windows are using it or it has pending opens or worktree reservations. If stops are pending, reconnect the server and let them finish before removing it."
>
  {#if error}<p class="text-sm text-danger" role="alert">{error}</p>{/if}
  {#if !loaded}<p class="text-sm text-muted">Loading servers…</p>
  {:else if !Object.keys(remotes).length}<p class="text-sm text-muted">No servers paired yet.</p>{/if}
  <div class="divide-y divide-edge">
    {#each Object.entries(remotes) as [server, remote] (server)}
      {@const status = getRemoteStatus(server)}
      <article class="flex flex-col gap-3 py-5 {pairForm.name === server ? 'border-l-2 border-l-accent/50 pl-3' : ''}">
        <div class="flex items-center justify-between gap-3">
          <p class="text-md text-bright">{server}</p>
          <span class="flex items-center gap-1.5 text-sm text-muted">
            <StatusDot tone={remoteTone(status?.state ?? 'disconnected')} />
            {status?.state ?? 'disconnected'}
          </span>
        </div>
        <p class="font-mono text-sm break-all">{remote.address}</p>
        <div class="flex items-start gap-2">
          <p class="min-w-0 flex-1 font-mono text-xs break-all text-muted">{remote.fingerprint}</p>
          <Button size="xs" onclick={() => copy(remote.fingerprint)}>Copy Fingerprint</Button>
        </div>
        {#if status?.last_error}<p class="text-sm text-danger" role="alert">{status.last_error}</p>{/if}
        {#if renameServer === server}
          <form
            class="flex gap-2"
            onsubmit={(event) => {
              event.preventDefault()
              void change(server, 'rename')
            }}
          >
            <Input aria-label="New server name" bind:value={name} disabled={!!busy} />
            <Button
              size="sm"
              type="submit"
              disabled={!!busy || !/^[A-Za-z0-9_-]+$/.test(name) || (name !== server && name in remotes)}>Save</Button
            >
            <Button
              size="sm"
              type="button"
              disabled={!!busy}
              onclick={() => {
                renameServer = null
              }}>Cancel</Button
            >
          </form>
        {/if}
        <div class="flex flex-wrap gap-2">
          <Button
            size="xs"
            disabled={!!busy}
            onclick={() => {
              renameServer = server
              name = server
            }}>Rename</Button
          >
          <Button size="xs" variant="destructive" disabled={!!busy} onclick={() => change(server, 'remove')}
            >Remove</Button
          >
          <Button size="xs" disabled={!!busy} onclick={() => void startRepair(server)}>Re-pair</Button>
        </div>
      </article>
    {/each}
  </div>
</SettingsSection>
