<!--
  @component
  RemotesApplet — desktop rail applet for paired servers: each server's
  state, folders recently opened on it, browsing it, and opening the remote manager.
-->

<script lang="ts">
  import { onMount } from 'svelte'
  import RailApplet, { appletRowClass, type AppletSide } from './RailApplet.svelte'
  import { Button } from '$lib/components/ui/button'
  import { StatusDot, type ToneStatus } from '$lib/components/ui/status-dot'
  import { Folder01Icon, Search01Icon, ServerIcon } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import { getServers, watchServers, type ServerState } from '$lib/features/remotes/servers.svelte'
  import { goToFolder } from '$lib/features/browser/actions'
  import { openBrowser } from '$lib/features/browser/state.svelte'
  import { getRecentProjects, projectName } from '$lib/features/projects/state.svelte'
  import { remoteTone } from '$lib/features/remotes/remoteTone'
  import { openRemoteManager } from '$lib/features/remotes/actions'
  import { parentPath, serverOf, splitRemotePath } from '$lib/utils/paths'
  import { cn } from '$lib/utils/cn'

  let {
    folderPath,
    side,
    anchor = null,
    open = $bindable(false)
  }: {
    folderPath: string | null
    side: AppletSide
    anchor?: HTMLElement | null
    open?: boolean
  } = $props()

  const RECENTS_PER_SERVER = 3
  const STATE_LABEL: Record<ServerState, string> = {
    connected: 'Connected',
    reconnecting: 'Reconnecting…',
    disconnected: 'Offline',
    error: 'Error',
    checking: 'Checking…'
  }

  let servers = $derived(getServers())
  let here = $derived(serverOf(folderPath))
  let hereState = $derived(servers.find((s) => s.name === here)?.state ?? null)
  let connectedCount = $derived(servers.filter((s) => s.state === 'connected').length)
  let status = $derived<ToneStatus>(
    here && hereState
      ? { tone: remoteTone(hereState), text: `${here}: ${STATE_LABEL[hereState]}` }
      : { tone: 'idle', text: `${connectedCount} of ${servers.length} connected` }
  )

  onMount(watchServers)

  function go(action: () => Promise<void> | void) {
    open = false
    void action()
  }
</script>

{#if servers.length > 0}
  <RailApplet bind:open label="Remote servers" {status} {side} {anchor}>
    {#snippet icon()}
      <Icon icon={ServerIcon} size={16} />
    {/snippet}

    <div class="flex max-h-96 flex-col gap-2 overflow-y-auto">
      {#each servers as server (server.name)}
        {@const recents = getRecentProjects(server.name).slice(0, RECENTS_PER_SERVER)}
        <section>
          <div class="flex h-6 items-center gap-2 px-2" title={server.lastError ?? undefined}>
            <StatusDot tone={remoteTone(server.state)} size="sm" />
            <span class="min-w-0 flex-1 truncate font-mono text-sm {server.name === here ? 'text-bright' : 'text-fg'}">
              {server.name}
            </span>
            <span class="shrink-0 text-xs {server.state === 'error' ? 'text-danger' : 'text-subtle'}">
              {STATE_LABEL[server.state]}
            </span>
          </div>

          {#each recents as recent (recent.path)}
            {@const localPath = splitRemotePath(recent.path)?.path ?? recent.path}
            <button
              type="button"
              class={appletRowClass}
              title={recent.path}
              onclick={() => go(() => goToFolder(recent.path))}
            >
              <Icon icon={Folder01Icon} size={12} class="shrink-0 text-muted" />
              <span class="shrink-0">{projectName(recent.path)}</span>
              <span class="min-w-0 truncate font-mono text-xs text-subtle">{parentPath(localPath)}</span>
            </button>
          {/each}

          <button
            type="button"
            class={cn(appletRowClass, 'text-muted')}
            onclick={() => go(() => openBrowser({ server: server.name }))}
          >
            <Icon icon={Search01Icon} size={12} class="shrink-0" />
            <span>Browse {server.name}…</span>
          </button>
        </section>
      {/each}
    </div>

    {#snippet actions()}
      <Button variant="ghost" size="xs" onclick={() => go(openRemoteManager)}>Manage servers</Button>
    {/snippet}
  </RailApplet>
{/if}
