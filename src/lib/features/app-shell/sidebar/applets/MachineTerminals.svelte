<script lang="ts">
  import { XIcon } from '@hugeicons/core-free-icons'
  import { backend } from '$lib/api/backend'
  import { IconButton } from '$lib/components/ui/button'
  import { describeTerminal } from '$lib/features/active-work/projection'
  import { getActiveTerminals, getActiveWorkSnapshot } from '$lib/features/active-work/state.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'
  import type { TerminalDescriptor } from '$lib/features/terminal/identity'
  import { closeTerminal } from '$lib/features/workbench/actions.svelte'
  import { attachTerminal } from '$lib/features/workbench/surfaces/terminal/manager'
  import Icon from '$lib/icons/Icon.svelte'
  import type { CompletedTerminalItem } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { hostOf, locationKey, splitLocation } from '$lib/utils/location'
  import { folderName } from '$lib/utils/paths'
  import { appletHeadingClass, appletRowClass } from './RailApplet.svelte'

  let { host, onAttach }: { host: string | null; onAttach: () => void } = $props()
  const running = $derived(getActiveTerminals().filter(({ folderPath }) => hostOf(folderPath) === host))
  let completed = $state.raw<CompletedTerminalItem[]>([])
  let error = $state('')
  let closeRevision = $state(0)
  const runs = $derived.by(() => {
    // A process can exit between the active-work snapshot and the completed-runs read.
    const finished = new Set(completed.map(({ runId }) => runId))
    return [...running.filter(({ runId }) => !finished.has(runId)), ...completed]
  })

  // Mounted only for connected machines while the applet is open. Observe only this host.
  $effect(() => {
    getActiveWorkSnapshot(locationKey(host, '/'))
    closeRevision
    let cancelled = false
    void backend.pty.listCompleted(host).then(
      (items) => {
        if (cancelled) return
        completed = items
        error = ''
      },
      (cause) => {
        if (!cancelled) error = getErrorMessage(cause)
      }
    )
    return () => {
      cancelled = true
    }
  })

  function attach(terminal: TerminalDescriptor, finished: boolean) {
    onAttach()
    void attachTerminal(terminal, finished).catch((cause) =>
      notify.error('Open terminal failed', getErrorMessage(cause))
    )
  }

  async function close(terminal: TerminalDescriptor) {
    try {
      await closeTerminal(terminal)
      closeRevision++
      completed = completed.filter(({ runId }) => runId !== terminal.runId)
    } catch (cause) {
      notify.error('Close terminal failed', getErrorMessage(cause))
    }
  }
</script>

{#if runs.length || error}
  <div class={appletHeadingClass}>Terminals</div>
  {#each runs as run (run.runId)}
    {@const terminal = describeTerminal(run)}
    {@const finished = 'exitCode' in run}
    <div class="flex items-center">
      <button
        type="button"
        class="{appletRowClass} min-w-0 flex-1"
        title={splitLocation(run.folderPath).path}
        onclick={() => attach(terminal, finished)}
      >
        <span class="max-w-1/2 truncate">{terminal.label}</span>
        <span class="min-w-0 flex-1 truncate font-mono text-xs text-muted">{folderName(run.folderPath)}</span>
        <span class="shrink-0 text-xs text-muted"
          >{finished ? (run.exitCode === null ? 'Exited' : `Exit ${run.exitCode}`) : 'Running'}</span
        >
      </button>
      {#if finished}
        <IconButton tooltip="Close" onclick={() => void close(terminal)}><Icon icon={XIcon} size={12} /></IconButton>
      {/if}
    </div>
  {/each}
  {#if error}<p class="px-2 text-xs text-danger">{error}</p>{/if}
{/if}
