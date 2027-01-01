<script lang="ts">
  import { Copy01Icon, Delete02Icon, LockPasswordIcon, Share08Icon, Tick02Icon } from '@hugeicons/core-free-icons'
  import { Button, IconButton } from '$lib/components/ui/button'
  import type { ToneStatus } from '$lib/components/ui/status-dot'
  import { formatCount } from '$lib/features/chat/format'
  import { notify } from '$lib/features/notifications/state.svelte'
  import {
    confirmRevokeAllArtifacts,
    confirmRevokeArtifact,
    openSharedArtifact,
    openSharingSettings
  } from '$lib/features/sharing/actions'
  import { formatExpiryCountdown } from '$lib/features/sharing/format'
  import { getShareHosts, getShareHostStatuses, getSharedArtifacts } from '$lib/features/sharing/state.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import { platform } from '$lib/platform'
  import type { ArtifactSummary } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { cn } from '$lib/utils/cn'
  import RailApplet, { appletRowClass, type AppletSide } from './RailApplet.svelte'

  let {
    side,
    anchor = null,
    open = $bindable(false)
  }: {
    side: AppletSide
    anchor?: HTMLElement | null
    open?: boolean
  } = $props()

  const hosts = $derived(getShareHosts())
  const statuses = $derived(getShareHostStatuses())
  const artifacts = $derived(getSharedArtifacts())
  const visible = $derived(hosts.length > 0 || artifacts.length > 0)

  const defaultHost = $derived(hosts.find((host) => host.isDefault) ?? hosts[0])
  const defaultStatus = $derived(defaultHost ? statuses.find((entry) => entry.id === defaultHost.id) : undefined)

  const status = $derived.by<ToneStatus>(() => {
    if (defaultStatus && !defaultStatus.connected) {
      return { tone: 'waiting', text: 'Default host unreachable' }
    }
    if (artifacts.length > 0) {
      return { tone: 'success', text: `${artifacts.length} live` }
    }
    return {
      tone: 'idle',
      text: `${formatCount(hosts.length, 'host')} · none live`
    }
  })

  let busy = $state(false)
  let copiedKey = $state<string | null>(null)

  function openItem(artifact: ArtifactSummary): void {
    open = false
    openSharedArtifact(artifact.id, artifact.hostId)
  }

  function openSharing(): void {
    open = false
    openSharingSettings()
  }

  async function copyItemUrl(artifact: ArtifactSummary): Promise<void> {
    const key = `${artifact.hostId}:${artifact.id}`
    try {
      await platform.clipboard.writeText(artifact.url)
      copiedKey = key
      setTimeout(() => {
        if (copiedKey === key) copiedKey = null
      }, 1500)
    } catch (error) {
      notify.error('Copy URL failed', getErrorMessage(error))
    }
  }

  async function revokeOne(artifact: ArtifactSummary): Promise<void> {
    if (busy) return
    open = false
    await confirmRevokeArtifact(artifact, null, {
      onBusyChange: (next) => (busy = next)
    })
  }

  async function revokeAll(): Promise<void> {
    if (busy || artifacts.length === 0) return
    open = false
    await confirmRevokeAllArtifacts(artifacts, null, {
      onBusyChange: (next) => (busy = next)
    })
  }
</script>

{#if visible}
  <RailApplet bind:open label="Shares" {status} {side} {anchor} actions={footerActions}>
    {#snippet icon()}
      <Icon icon={Share08Icon} size={16} />
    {/snippet}

    {#if artifacts.length === 0}
      <p class="px-2 py-3 text-center text-xs text-subtle">No live shared artifacts.</p>
    {:else}
      <div class="flex max-h-72 flex-col gap-0.5 overflow-y-auto">
        {#each artifacts as artifact (`${artifact.hostId}:${artifact.id}`)}
          {@const key = `${artifact.hostId}:${artifact.id}`}
          <div class={cn(appletRowClass, 'group h-auto gap-1.5 py-1.5')}>
            <button
              type="button"
              class="flex min-w-0 flex-1 cursor-pointer flex-col gap-0.5 bg-transparent text-left outline-none focus-visible:shadow-focus-ring"
              onclick={() => openItem(artifact)}
            >
              <span class="truncate text-sm text-fg group-hover:text-bright" title={artifact.title}>
                {artifact.title}
              </span>
              <span class="flex items-center gap-1.5 font-mono text-2xs text-subtle">
                <span>v{artifact.activeVersion}</span>
                <span aria-hidden="true">·</span>
                <span>{formatExpiryCountdown(artifact.expiresAt)}</span>
                {#if artifact.passwordProtected}
                  <Icon icon={LockPasswordIcon} size={10} class="shrink-0 text-muted" />
                {/if}
              </span>
            </button>
            <div
              class="flex shrink-0 items-center gap-0.5 opacity-0 group-focus-within:opacity-100 group-hover:opacity-100 touch:opacity-100"
            >
              <IconButton
                size="sm"
                tooltip={copiedKey === key ? 'Copied' : 'Copy URL'}
                onclick={() => void copyItemUrl(artifact)}
              >
                <Icon
                  icon={copiedKey === key ? Tick02Icon : Copy01Icon}
                  size={12}
                  class={copiedKey === key ? 'text-success' : undefined}
                />
              </IconButton>
              <IconButton
                size="sm"
                tone="danger"
                tooltip="Revoke"
                disabled={busy}
                onclick={() => void revokeOne(artifact)}
              >
                <Icon icon={Delete02Icon} size={12} />
              </IconButton>
            </div>
          </div>
        {/each}
      </div>
    {/if}
  </RailApplet>
{/if}

{#snippet footerActions()}
  {#if artifacts.length > 0}
    <Button
      variant="ghost"
      size="xs"
      class="mr-auto text-muted hover:text-danger-bright"
      disabled={busy}
      onclick={() => void revokeAll()}
    >
      Revoke all
    </Button>
  {/if}
  <Button variant="ghost" size="xs" onclick={openSharing}>Sharing</Button>
{/snippet}
