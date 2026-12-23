<script lang="ts">
  import { XIcon } from '@hugeicons/core-free-icons'
  import { IconButton } from '$lib/components/ui/button'
  import { describeTerminal } from '$lib/features/active-work/projection'
  import { getActiveTerminals, getFinishedTerminals } from '$lib/features/active-work/state.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'
  import type { TerminalDescriptor } from '$lib/features/terminal/identity'
  import { closeTerminal } from '$lib/features/workbench/actions.svelte'
  import { attachTerminal } from '$lib/features/workbench/surfaces/terminal/manager'
  import Icon from '$lib/icons/Icon.svelte'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { hostOf, splitLocation } from '$lib/utils/location'
  import { folderName } from '$lib/utils/paths'
  import { appletHeadingClass, appletRowClass } from './RailApplet.svelte'

  let { host, onAttach }: { host: string | null; onAttach: () => void } = $props()
  const running = $derived(getActiveTerminals().filter(({ folderPath }) => hostOf(folderPath) === host))
  const completed = $derived(getFinishedTerminals(host))
  const runs = $derived([...running, ...completed])

  function attach(terminal: TerminalDescriptor, finished: boolean) {
    onAttach()
    void attachTerminal(terminal, finished).catch((cause) =>
      notify.error('Open terminal failed', getErrorMessage(cause))
    )
  }

  async function close(terminal: TerminalDescriptor) {
    try {
      await closeTerminal(terminal)
    } catch (cause) {
      notify.error('Close terminal failed', getErrorMessage(cause))
    }
  }
</script>

{#if runs.length}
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
{/if}
