<script lang="ts">
  import '@xterm/xterm/css/xterm.css'
  import { Button } from '$lib/components/ui/button'
  import { StatusDot, statusToneText } from '$lib/components/ui/status-dot'
  import { isTerminalDropActive, terminalDropObserver } from '$lib/features/dnd/adapters/terminal.svelte'
  import { projectName } from '$lib/features/projects/state.svelte'
  import { describeTerminalStatus } from '$lib/features/sessions/items'
  import type { OpenTerminalItem } from '$lib/features/sessions/openItem'
  import { restartShell } from '$lib/features/shells/service.svelte'
  import { restartTaskRun } from '$lib/features/tasks/service.svelte'
  import { focus } from '$lib/features/terminal/registry'
  import { stopTerminalRun } from '$lib/features/workbench/actions.svelte'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { getTerminalManager } from './manager'

  let { item }: { item: OpenTerminalItem } = $props()
  const { key, runId, folderPath, terminalKind, label, preset, taskId, status } = $derived(item)
  const live = $derived(status === 'running')
  const terminalStatus = $derived(describeTerminalStatus(item))

  let error = $state<string | null>(null)
  let reconnecting = $state(false)
  const dropActive = $derived(live && isTerminalDropActive(key))

  function attachTerminal(container: HTMLDivElement) {
    const manager = getTerminalManager(
      terminalKind === 'task'
        ? { kind: 'task', runId, folderPath, taskId: taskId ?? '' }
        : { kind: 'shell', runId, folderPath, preset }
    )
    let mounted = $state(false)
    let cancelled = false
    const onError = (cause: unknown) => {
      if (!cancelled) error = getErrorMessage(cause)
    }
    error = manager.getLastError()
    const offError = manager.registerErrorListener((message) => {
      error = message
    })
    const offReconnect = manager.registerReconnectListener((value) => {
      reconnecting = value
    })
    const mount = manager.attach(container)
    const attachRun = () => void mount.attachRun().catch(onError)
    const offDrop = terminalDropObserver({
      runKey: key,
      folderPath,
      canAcceptDrop: () => live,
      onInsertText: (text) => {
        if (!cancelled) manager.sendText(text)
      }
    })(container)

    void mount.ready
      .then((ready) => {
        if (cancelled || !ready) return
        mounted = true
        if (!live && status !== 'failed') attachRun() // Replay any available output for a retained run.
        requestAnimationFrame(() => {
          if (!cancelled) manager.focus()
        })
      })
      .catch(onError)

    $effect(() => {
      if (mounted && live) attachRun()
    })

    return () => {
      cancelled = true
      offDrop()
      offError()
      offReconnect()
      mount.dispose()
    }
  }

  async function restart() {
    error = null
    try {
      if (terminalKind === 'task') await restartTaskRun(folderPath, runId, taskId ?? '')
      else {
        await restartShell(folderPath, runId, preset)
        requestAnimationFrame(() => focus(folderPath, runId))
      }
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
    <div class="border-b border-danger-border bg-danger-bg px-2.5 py-1.5 text-base text-danger">{error}</div>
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

  <!-- Bottom status bar -->
  <div class="flex h-8 shrink-0 items-center justify-between border-t border-edge bg-surface px-3 text-xs">
    <div class="flex min-w-0 items-center gap-2">
      <StatusDot tone={terminalStatus.tone} size="sm" />
      <span class={statusToneText[terminalStatus.tone]}>{terminalStatus.label}</span>
      <span class="truncate font-mono text-fg">{label}</span>
      <span class="text-subtle">·</span>
      <span class="shrink-0 font-mono text-muted">{projectName(folderPath)}</span>
    </div>

    <div class="flex shrink-0 items-center gap-2">
      {#if live}
        <Button
          variant="ghost"
          size="xs"
          class="h-6 px-2 text-xs text-muted hover:text-danger"
          onclick={() => void stopTerminalRun(folderPath, runId, terminalKind)}
        >
          Stop
        </Button>
      {:else}
        <Button variant="default" size="xs" class="h-6 px-2 text-xs" onclick={restart}>Restart</Button>
      {/if}
    </div>
  </div>
</div>
