<script lang="ts">
  import { FolderOpenIcon, ServerIcon } from '@hugeicons/core-free-icons'
  import { backend } from '$lib/api/backend'
  import { getHostConnection } from '$lib/api/hostConnection.svelte'
  import { Button } from '$lib/components/ui/button'
  import { StatusDot, statusToneText, type ToneStatus } from '$lib/components/ui/status-dot'
  import { selectFolder } from '$lib/features/browser/state.svelte'
  import { openMachines } from '$lib/features/machines/actions'
  import { machineTone } from '$lib/features/machines/machineTone'
  import { getMachines, machineName } from '$lib/features/machines/state.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'
  import { isConnected } from '$lib/features/sessions/state.svelte'
  import { openDraftAt } from '$lib/features/workbench/actions.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import { platform } from '$lib/platform'
  import type { MachineState } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import RailApplet, { appletRowClass, type AppletSide } from './RailApplet.svelte'
  import MachineTerminals from './MachineTerminals.svelte'

  let {
    side,
    anchor = null,
    open = $bindable(false)
  }: {
    side: AppletSide
    anchor?: HTMLElement | null
    open?: boolean
  } = $props()

  const STATE_LABEL: Record<MachineState, string> = {
    connected: 'Connected',
    connecting: 'Connecting…',
    unreachable: 'Unreachable',
    idle: 'Idle'
  }
  const CONNECTION: Record<NonNullable<ReturnType<typeof getHostConnection>>, ToneStatus> = {
    connecting: { tone: 'waiting', text: 'Connecting…' },
    connected: { tone: 'success', text: 'Connected' },
    reconnecting: { tone: 'waiting', text: 'Reconnecting…' }
  }
  const local = $derived(CONNECTION[getHostConnection() ?? 'connected'])
  const machines = $derived([
    { id: null, name: machineName(null), status: local, lastError: null },
    ...getMachines().map(({ id, name, state, lastError }) => ({
      id,
      name,
      lastError,
      status: { tone: machineTone(state), text: STATE_LABEL[state] }
    }))
  ])
  const count = $derived(machines.filter(({ id }) => isConnected(id)).length)
  const status = $derived<ToneStatus>(
    platform.native ? { tone: 'idle', text: `${count} of ${machines.length} connected` } : local
  )

  async function start(host: string | null) {
    open = false
    try {
      const path = await backend.folders.workingDirectory(host)
      const folder = await selectFolder({ path })
      if (folder) await openDraftAt(folder)
    } catch (error) {
      notify.error('Open folder failed', getErrorMessage(error))
    }
  }
</script>

<span class="sr-only" role="status">{machineName(null)} {local.text}</span>
<RailApplet bind:open label="Machines" {status} {side} {anchor} actions={platform.native ? manage : undefined}>
  {#snippet icon()}
    <Icon icon={ServerIcon} size={16} />
  {/snippet}
  <div class="flex max-h-96 flex-col gap-2 overflow-y-auto">
    {#each machines as machine (machine.id)}
      {@const connected = isConnected(machine.id)}
      <section aria-label={machine.name}>
        <div class="flex h-6 items-center gap-2 px-2" title={machine.lastError ?? undefined}>
          <StatusDot tone={machine.status.tone} size="sm" />
          <span class="min-w-0 flex-1 truncate font-mono text-sm text-bright">{machine.name}</span>
          <span class="shrink-0 text-xs {statusToneText[machine.status.tone]}">{machine.status.text}</span>
        </div>
        <button type="button" class={appletRowClass} disabled={!connected} onclick={() => void start(machine.id)}>
          <Icon icon={FolderOpenIcon} size={12} class="text-muted" /> New chat in…
        </button>
        {#if open && connected}
          <MachineTerminals host={machine.id} onAttach={() => (open = false)} />
        {/if}
      </section>
    {/each}
  </div>
</RailApplet>

{#snippet manage()}
  <Button
    variant="ghost"
    size="xs"
    onclick={() => {
      open = false
      void openMachines()
    }}>Machines</Button
  >
{/snippet}
