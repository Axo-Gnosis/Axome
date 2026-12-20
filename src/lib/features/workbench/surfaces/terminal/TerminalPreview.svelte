<script lang="ts">
  import { tick } from 'svelte'
  import { Button } from '$lib/components/ui/button'
  import { WindowDialog } from '$lib/components/ui/dialog'
  import { DropRegistry } from '$lib/features/dnd/registry.svelte'
  import { displayLocation } from '$lib/features/machines/state.svelte'
  import type { TerminalDescriptor } from '$lib/features/terminal/identity'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { closePreviewedRun, dismissTerminalPreview } from './preview.svelte'
  import TerminalSurface from './TerminalSurface.svelte'

  let { terminal }: { terminal: TerminalDescriptor } = $props()
  let closing = $state(false)
  let error = $state('')

  // The native drop registry looks through overlays to underlying live terminals.
  function blockInput(element: HTMLElement) {
    const suppress = (event: Event) => {
      event.preventDefault()
      event.stopPropagation()
    }
    const unregister = DropRegistry.register({ id: 'terminal-preview', element, accept: () => true, dispatch() {} })
    element.addEventListener('paste', suppress, true)
    element.addEventListener('drop', suppress, true)
    return () => {
      unregister()
      element.removeEventListener('paste', suppress, true)
      element.removeEventListener('drop', suppress, true)
    }
  }

  function dismiss() {
    if (!closing) dismissTerminalPreview(terminal)
  }

  async function close(button: HTMLButtonElement) {
    if (closing) return
    closing = true
    error = ''
    try {
      await closePreviewedRun(terminal)
    } catch (cause) {
      error = getErrorMessage(cause)
      closing = false
      // Disabling Close dropped its focus. Wait for the button to be enabled again.
      await tick()
      button.focus()
    }
  }
</script>

<!-- Block dismissal before Bits UI changes its internal open state, not just in onOpenChange. -->
<WindowDialog
  open
  label="Finished terminal"
  onOpenChange={(open) => !open && dismiss()}
  aria-busy={closing}
  escapeKeydownBehavior={closing ? 'ignore' : 'close'}
  interactOutsideBehavior={closing ? 'ignore' : 'close'}
>
  <div class="flex min-w-0 flex-1 flex-col" {@attach blockInput}>
    <div class="flex items-center gap-2.5 border-b border-edge bg-surface px-3 py-2">
      <span class="truncate text-base font-semibold text-bright">{terminal.label}</span>
      <span class="truncate font-mono text-sm text-muted" title={terminal.folderPath}>
        {displayLocation(terminal.folderPath)}
      </span>
    </div>
    <TerminalSurface preview={terminal} />
    {#if error}
      <p role="alert" class="bg-danger-bg px-3 py-2 text-base text-danger">Close failed: {error}</p>
    {/if}
    <div class="flex items-center gap-2.5 border-t border-edge bg-surface px-3 py-2">
      <span class="flex-1 text-sm text-muted">Folder not found. Output is read-only. Close discards the run.</span>
      <Button variant="ghost" disabled={closing} onclick={dismiss}>Dismiss</Button>
      <Button variant="destructive" disabled={closing} onclick={(event) => close(event.currentTarget)}
        >{closing ? 'Closing…' : 'Close'}</Button
      >
    </div>
  </div>
</WindowDialog>
