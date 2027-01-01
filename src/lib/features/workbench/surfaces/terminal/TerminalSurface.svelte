<script lang="ts">
  import '@xterm/xterm/css/xterm.css'
  import { Button } from '$lib/components/ui/button'
  import { StatusDot, statusToneText } from '$lib/components/ui/status-dot'
  import { isTerminalDropActive, terminalDropObserver } from '$lib/features/dnd/adapters/terminal.svelte'
  import { folderName } from '$lib/utils/paths'
  import { restartShell } from '$lib/features/shells/service.svelte'
  import { restartTaskRun } from '$lib/features/tasks/service.svelte'
  import { describeTerminalStatus } from '$lib/features/terminal/behaviors'
  import { terminalItemKey, type TerminalDescriptor } from '$lib/features/terminal/identity'
  import { TerminalManager } from '$lib/features/terminal/TerminalManager'
  import { forgetTerminalTab, stopTerminal } from '$lib/features/workbench/actions.svelte'
  import type { TerminalTab } from '$lib/features/workbench/model'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { isEditingElsewhere } from '$lib/utils/dom'
  import { isMobile, isTouch } from '$lib/utils/viewport.svelte'
  import { getTerminalManager } from './manager'
  import TerminalTouchBar from './TerminalTouchBar.svelte'

  let props: { tab: TerminalTab } | { preview: TerminalDescriptor } = $props()
  const tab = $derived('tab' in props ? props.tab : null)
  const terminal = $derived('tab' in props ? props.tab : props.preview)
  const key = $derived(terminalItemKey(terminal.folderPath, terminal.runId))
  const live = $derived(tab?.status === 'running')
  const showTouchBar = $derived(Boolean(tab && live && (isMobile() || isTouch())))

  let error = $state<string | null>(null)
  let reconnecting = $state(false)
  let activeManager = $state.raw<TerminalManager | null>(null)
  let ctrlArmed = $state(false)
  const dropActive = $derived(live && isTerminalDropActive(key))

  // Mount attaches and unmount detaches; neither stops the run.
  function attachTerminal(container: HTMLDivElement) {
    const manager = tab ? getTerminalManager(tab) : TerminalManager.preview(terminal)
    activeManager = manager
    let cancelled = false
    const onError = (cause: unknown) => {
      if (cancelled) return
      const message = getErrorMessage(cause)
      // Another client closed this run. A run started here keeps its diagnostics instead.
      if (tab && message.includes('No attachable terminal run') && !manager.launched) void forgetTerminalTab(tab)
      else error = message
    }
    error = manager.getLastError()
    const offError = manager.registerErrorListener((message) => {
      error = message
    })
    const offReconnect = manager.registerReconnectListener((value) => {
      reconnecting = value
    })
    const offCtrl = manager.registerCtrlListener((value) => {
      ctrlArmed = value
    })
    const mount = manager.attach(container)
    const disposeView = tab
      ? terminalDropObserver({
          runKey: key,
          folderPath: tab.folderPath,
          canAcceptDrop: () => live,
          onInsertText: (text) => {
            if (!cancelled) manager.sendText(text)
          }
        })(container)
      : () => manager.release()

    void mount.ready
      .then((ready) => {
        if (cancelled || !ready) return
        void mount.attachRun().catch(onError)
        requestAnimationFrame(() => {
          if (!cancelled && !isEditingElsewhere(container)) manager.focus()
        })
      })
      .catch(onError)

    return () => {
      cancelled = true
      if (activeManager === manager) activeManager = null
      ctrlArmed = false
      offError()
      offReconnect()
      offCtrl()
      mount.dispose()
      disposeView()
    }
  }

  async function act(action: () => Promise<void>) {
    error = null
    try {
      await action()
    } catch (cause) {
      error = getErrorMessage(cause)
    }
  }
</script>

<div class="relative flex min-h-0 flex-1 flex-col bg-ground">
  {#if reconnecting}
    <div
      role="status"
      class="pointer-events-none absolute top-2 right-2 z-20 flex items-center gap-1.5 rounded border border-edge bg-raised px-2 py-1 text-xs text-muted"
    >
      <StatusDot tone="waiting" size="sm" />
      Reconnecting…
    </div>
  {/if}
  {#if error}
    <div role="alert" class="border-b border-danger/40 bg-danger-bg px-2.5 py-1.5 text-base text-danger">
      {!tab && error.includes('Terminal output expired')
        ? 'Terminal output has expired. Close still removes the finished run.'
        : error}
    </div>
  {/if}
  <div class="relative min-h-0 flex-1" data-terminal-focus-scope {@attach attachTerminal}>
    {#if dropActive}
      <div class="pointer-events-none absolute inset-1 z-20 rounded-lg border border-accent/60 bg-accent/10">
        <div class="absolute inset-0 flex items-center justify-center">
          <span
            class="rounded border border-edge-strong/70 bg-raised/90 px-2 py-0.5 text-xs font-medium tracking-wide text-bright uppercase"
            >Insert Path</span
          >
        </div>
      </div>
    {/if}
  </div>

  {#if showTouchBar}
    <TerminalTouchBar
      {ctrlArmed}
      onToggleCtrl={() => {
        activeManager?.setCtrlArmed(!ctrlArmed)
        activeManager?.focus()
      }}
      onSend={(sequence) => {
        activeManager?.sendText(sequence)
        activeManager?.focus()
      }}
    />
  {/if}

  {#if tab}
    {@const terminalStatus = describeTerminalStatus(tab)}
    <div
      class="flex min-h-9 shrink-0 items-center justify-between border-t border-edge bg-surface px-3 text-xs max-md:pb-[env(safe-area-inset-bottom)]"
    >
      <div class="flex min-w-0 items-center gap-2">
        <StatusDot tone={terminalStatus.tone} size="sm" />
        <span class={statusToneText[terminalStatus.tone]}>{terminalStatus.label}</span>
        <span class="truncate font-mono text-fg">{tab.label}</span>
        <span class="text-subtle">·</span>
        <span class="shrink-0 font-mono text-muted">{folderName(tab.folderPath)}</span>
      </div>

      <div class="flex shrink-0 items-center gap-2">
        {#if live}
          <Button
            variant="ghost"
            size="xs"
            class="h-6 px-2 text-xs text-muted hover:text-danger"
            onclick={() => act(() => stopTerminal(tab))}
          >
            Stop
          </Button>
        {:else}
          <Button
            variant="default"
            size="xs"
            class="h-6 px-2 text-xs"
            onclick={() => act(() => (tab.terminalKind === 'task' ? restartTaskRun(tab) : restartShell(tab)))}
            >Restart</Button
          >
        {/if}
      </div>
    </div>
  {/if}
</div>
