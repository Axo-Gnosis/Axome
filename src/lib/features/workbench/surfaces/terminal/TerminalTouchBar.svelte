<!--
  @component
  TerminalTouchBar — compact touch key strip for mobile terminals (Esc, Tab, sticky Ctrl, ^C, arrows, shell symbols).
-->

<script lang="ts">
  import { cn } from '$lib/utils/cn'

  let {
    ctrlArmed,
    onToggleCtrl,
    onSend
  }: {
    ctrlArmed: boolean
    onToggleCtrl: () => void
    onSend: (sequence: string) => void
  } = $props()

  type TouchKey =
    { kind: 'ctrl'; label: string; ariaLabel: string } | { kind: 'send'; label: string; ariaLabel: string; seq: string }

  const KEYS: readonly TouchKey[] = [
    { kind: 'send', label: 'Esc', ariaLabel: 'Escape', seq: '\x1b' },
    { kind: 'send', label: 'Tab', ariaLabel: 'Tab', seq: '\t' },
    { kind: 'ctrl', label: 'Ctrl', ariaLabel: 'Control modifier' },
    { kind: 'send', label: '^C', ariaLabel: 'Interrupt (Ctrl+C)', seq: '\x03' },
    { kind: 'send', label: '↑', ariaLabel: 'Arrow Up', seq: '\x1b[A' },
    { kind: 'send', label: '↓', ariaLabel: 'Arrow Down', seq: '\x1b[B' },
    { kind: 'send', label: '←', ariaLabel: 'Arrow Left', seq: '\x1b[D' },
    { kind: 'send', label: '→', ariaLabel: 'Arrow Right', seq: '\x1b[C' },
    { kind: 'send', label: '|', ariaLabel: 'Pipe', seq: '|' },
    { kind: 'send', label: '/', ariaLabel: 'Slash', seq: '/' },
    { kind: 'send', label: '~', ariaLabel: 'Tilde', seq: '~' }
  ]

  const keyBaseClass =
    'inline-flex h-7 min-w-8 shrink-0 cursor-pointer items-center justify-center rounded-md border px-2 font-mono text-xs font-medium shadow-kbd-inset transition-colors select-none focus-visible:shadow-focus-ring focus-visible:outline-none'
</script>

<div
  data-slot="terminal-touch-bar"
  role="toolbar"
  aria-label="Terminal touch keys"
  class="flex h-9 shrink-0 scrollbar-none items-center gap-1 overflow-x-auto border-t border-edge bg-surface px-1.5"
>
  {#each KEYS as key (key.label)}
    {@const isCtrl = key.kind === 'ctrl'}
    <button
      type="button"
      aria-label={key.ariaLabel}
      aria-pressed={isCtrl ? ctrlArmed : undefined}
      class={cn(
        keyBaseClass,
        isCtrl && ctrlArmed
          ? 'border-accent-dim bg-accent-dim text-on-accent'
          : 'border-edge bg-raised text-fg hover:text-bright'
      )}
      onpointerdown={(event) => event.preventDefault()}
      onclick={() => (isCtrl ? onToggleCtrl() : onSend(key.seq))}
    >
      {key.label}
    </button>
  {/each}
</div>
