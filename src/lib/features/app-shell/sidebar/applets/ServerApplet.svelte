<!--
  @component
  ServerApplet — the page's own server: connection state, recent folders
  here, browse it. Web counterpart of RemotesApplet.
-->

<script lang="ts">
  import RailApplet, { appletHeadingClass, appletRowClass, type AppletSide } from './RailApplet.svelte'
  import type { ToneStatus } from '$lib/components/ui/status-dot'
  import { Folder01Icon, Search01Icon, ServerIcon } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import { getHostConnection } from '$lib/api/hostConnection.svelte'
  import type { WebConnectionState } from '$lib/api/transport.web'
  import { goToFolder } from '$lib/features/browser/actions'
  import { openBrowser } from '$lib/features/browser/state.svelte'
  import { getRecentProjects, projectName } from '$lib/features/projects/state.svelte'
  import { localHostLabel } from '$lib/features/remotes/servers.svelte'
  import { parentPath } from '$lib/utils/paths'
  import { cn } from '$lib/utils/cn'

  let {
    side,
    anchor = null,
    open = $bindable(false)
  }: {
    side: AppletSide
    anchor?: HTMLElement | null
    open?: boolean
  } = $props()

  const SHOWN_RECENTS = 5
  const CONNECTION: Record<WebConnectionState, ToneStatus> = {
    connecting: { tone: 'waiting', text: 'Connecting…' },
    connected: { tone: 'success', text: 'Connected' },
    reconnecting: { tone: 'waiting', text: 'Reconnecting…' }
  }

  let status = $derived(CONNECTION[getHostConnection() ?? 'connecting'])
  let recents = $derived(getRecentProjects(null).slice(0, SHOWN_RECENTS))

  function go(action: () => Promise<void> | void) {
    open = false
    void action()
  }
</script>

<span class="sr-only" role="status" aria-live="polite">Server {status.text}</span>

<RailApplet bind:open label="Server" {status} {side} {anchor}>
  {#snippet icon()}
    <Icon icon={ServerIcon} size={16} />
  {/snippet}

  <p class="px-2 pb-1 text-xs text-subtle">Terminal, LSP, and file streams reconnect on their own.</p>

  {#if recents.length}
    <div class={appletHeadingClass}>Recent</div>
    {#each recents as { path } (path)}
      <button type="button" class={appletRowClass} title={path} onclick={() => go(() => goToFolder(path))}>
        <Icon icon={Folder01Icon} size={12} class="shrink-0 text-muted" />
        <span class="shrink-0">{projectName(path)}</span>
        <span class="min-w-0 truncate font-mono text-xs text-subtle">{parentPath(path)}</span>
      </button>
    {/each}
  {/if}

  <button
    type="button"
    class={cn(appletRowClass, 'text-muted')}
    onclick={() => go(() => openBrowser({ server: null }))}
  >
    <Icon icon={Search01Icon} size={12} class="shrink-0" />
    <span>Browse {localHostLabel()}…</span>
  </button>
</RailApplet>
