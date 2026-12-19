<script lang="ts">
  import RailApplet, { appletRowClass, type AppletSide } from './RailApplet.svelte'
  import { Button } from '$lib/components/ui/button'
  import { StatusDot, type ToneStatus } from '$lib/components/ui/status-dot'
  import { Folder01Icon, Search01Icon, ServerIcon } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import { getMachines, machineName } from '$lib/features/machines/state.svelte'
  import type { MachineState } from '$lib/types/backend'
  import { goToFolder } from '$lib/features/browser/actions'
  import { openBrowser } from '$lib/features/browser/state.svelte'
  import { getRecentProjects, projectName } from '$lib/features/projects/state.svelte'
  import { machineTone } from '$lib/features/machines/machineTone'
  import { openMachines } from '$lib/features/machines/actions'
  import { hostOf, splitLocation } from '$lib/utils/location'
  import { parentPath } from '$lib/utils/paths'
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
  const STATE_LABEL: Record<MachineState, string> = {
    connected: 'Connected',
    connecting: 'Connecting…',
    unreachable: 'Unreachable',
    idle: 'Idle'
  }

  const servers = $derived(getMachines())
  const here = $derived(hostOf(folderPath))
  const hereState = $derived(servers.find((s) => s.id === here)?.state)
  const connectedCount = $derived(servers.filter((s) => s.state === 'connected').length)
  const status = $derived<ToneStatus>(
    here && hereState
      ? { tone: machineTone(hereState), text: `${machineName(here)}: ${STATE_LABEL[hereState]}` }
      : { tone: 'idle', text: `${connectedCount} of ${servers.length} connected` }
  )

  function go(action: () => Promise<void> | void) {
    open = false
    void action()
  }
</script>

{#if servers.length > 0}
  <RailApplet bind:open label="Machines" {status} {side} {anchor}>
    {#snippet icon()}
      <Icon icon={ServerIcon} size={16} />
    {/snippet}

    <div class="flex max-h-96 flex-col gap-2 overflow-y-auto">
      {#each servers as server (server.id)}
        {@const recents = getRecentProjects(server.id).slice(0, RECENTS_PER_SERVER)}
        <section>
          <div class="flex h-6 items-center gap-2 px-2" title={server.lastError ?? undefined}>
            <StatusDot tone={machineTone(server.state)} size="sm" />
            <span class="min-w-0 flex-1 truncate font-mono text-sm {server.id === here ? 'text-bright' : 'text-fg'}">
              {server.name}
            </span>
            <span class="shrink-0 text-xs {server.state === 'unreachable' ? 'text-danger' : 'text-subtle'}">
              {STATE_LABEL[server.state]}
            </span>
          </div>

          {#each recents as recent (recent.path)}
            {@const localPath = splitLocation(recent.path).path}
            <button
              type="button"
              class={appletRowClass}
              title={localPath}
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
            onclick={() => go(() => openBrowser({ server: server.id }))}
          >
            <Icon icon={Search01Icon} size={12} class="shrink-0" />
            <span>Browse {server.name}…</span>
          </button>
        </section>
      {/each}
    </div>

    {#snippet actions()}
      <Button variant="ghost" size="xs" onclick={() => go(openMachines)}>Machines</Button>
    {/snippet}
  </RailApplet>
{/if}
