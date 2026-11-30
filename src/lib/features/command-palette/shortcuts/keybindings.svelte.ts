// One capture-phase listener dispatches effective app command bindings.

import {
  canRunAppCommand,
  getAppCommandDefinitions,
  type AppCommandDefinition
} from '$lib/features/command-palette/commands/registry.svelte'
import {
  getEffectiveBindings,
  loadShortcutOverrides,
  onOverridesChange
} from '$lib/features/command-palette/shortcuts/overrides.svelte'
import { eventStroke, normalizeShortcut } from '$lib/features/command-palette/shortcuts/spec'
import { closeTransientModals } from '$lib/utils/modalRegistry.svelte'

type AppBinding = Pick<AppCommandDefinition, 'run' | 'terminalPolicy' | 'canRun'>
const bindings = new Map<string, AppBinding>()

let suspendCount = 0
let pendingChord: { sequence: string; timer: ReturnType<typeof setTimeout> } | null = null

export function suspendKeybindings(): () => void {
  suspendCount += 1
  let released = false
  return () => {
    if (released) return
    released = true
    suspendCount = Math.max(0, suspendCount - 1)
  }
}

function clearPendingChord(): void {
  if (!pendingChord) return
  clearTimeout(pendingChord.timer)
  pendingChord = null
}

function hasChordPrefix(sequence: string): boolean {
  const prefix = `${sequence} `
  for (const [key, binding] of bindings) {
    if (key.startsWith(prefix) && canRunAppCommand(binding)) return true
  }
  return false
}

function isTerminalFocused(): boolean {
  const el = document.activeElement as HTMLElement | null
  return !!el?.closest('[data-terminal-focus-scope]')
}

function dispatchBinding(entry: AppBinding, event: KeyboardEvent): void {
  event.preventDefault()
  event.stopPropagation()
  clearPendingChord()
  const keepsModals = entry.terminalPolicy === 'skip-shell-keeps-modals'
  if (!keepsModals) closeTransientModals()
  void entry.run()
}

function installKeybindingListener(): () => void {
  function onKeyDown(e: KeyboardEvent) {
    if (suspendCount > 0) return
    const stroke = eventStroke(e)
    if (!stroke) return

    const sequence = pendingChord ? `${pendingChord.sequence} ${stroke}` : stroke
    const binding = bindings.get(sequence)
    const entry = binding && canRunAppCommand(binding) ? binding : undefined
    const hasPrefix = hasChordPrefix(sequence)

    if (!entry && !hasPrefix) {
      if (pendingChord) {
        e.preventDefault()
        e.stopPropagation()
        clearPendingChord()
      }
      return
    }

    const skipShell = !!entry?.terminalPolicy
    if (isTerminalFocused() && !skipShell) {
      if (!pendingChord) return
      e.preventDefault()
      e.stopPropagation()
      clearPendingChord()
      return
    }

    if (entry && !hasPrefix) {
      dispatchBinding(entry, e)
      return
    }

    if (!entry && hasPrefix) {
      e.preventDefault()
      e.stopPropagation()
      clearPendingChord()
      pendingChord = {
        sequence,
        timer: setTimeout(clearPendingChord, 5000)
      }
      return
    }

    if (entry) {
      dispatchBinding(entry, e)
    }
  }

  window.addEventListener('keydown', onKeyDown, { capture: true })
  return () => {
    clearPendingChord()
    window.removeEventListener('keydown', onKeyDown, { capture: true })
  }
}

function rebuild(): void {
  clearPendingChord()
  bindings.clear()
  for (const { id, defaultKeybindings, canRun, terminalPolicy, run } of getAppCommandDefinitions()) {
    for (const spec of getEffectiveBindings(id, defaultKeybindings ?? [])) {
      const key = normalizeShortcut(spec)
      if (key) bindings.set(key, { canRun, terminalPolicy, run })
    }
  }
}

export function setupGlobalShortcuts(): () => void {
  void loadShortcutOverrides()
  rebuild()
  const unsubscribe = onOverridesChange(rebuild)
  const uninstall = installKeybindingListener()
  return () => {
    uninstall()
    unsubscribe()
    bindings.clear()
  }
}
