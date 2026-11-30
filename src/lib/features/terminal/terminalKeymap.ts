import { logicalKey } from '$lib/utils/keyboardEvent'

// Terminal keymap — single source of truth for keys consumed inside a
// session terminal.
//
// The keyboard model in Axome is layered:
//
//   Tier 1 — App shortcuts        keybindings.svelte.ts (window capture)
//   Tier 2 — Surface keymaps      this file + (future) editorKeymap.ts
//   Tier 3 — Component-local      inline onkeydown in dialogs / inputs
//
// Tier 1 fires first via a capture-phase window listener but yields to
// the shell whenever a terminal has DOM focus, unless the binding is
// tagged `skipShell` (palette, zoom, reload). Anything
// Tier 1 doesn't claim continues into the focused surface, where xterm's
// `attachCustomKeyEventHandler` calls `resolveTerminalKey()`. The
// returned `KeyAction` tells `TerminalManager` exactly what to
// do — never split the decision between the keymap and the manager.

/**
 * Outcome of inspecting a single keydown event. The terminal manager
 * is a switch over this discriminated union — no other branching.
 */
export type KeyAction =
  | { kind: 'pass' }
  | { kind: 'browser' }
  | { kind: 'send-pty'; bytes: string }
  | { kind: 'paste-text-or-image' }
  | { kind: 'paste-text-only' }
  | { kind: 'copy-or-sigint' }

const PASS: KeyAction = { kind: 'pass' }
const BROWSER: KeyAction = { kind: 'browser' }

/**
 * Decide what should happen with a keydown delivered to xterm.
 *
 * Rules, in order:
 *   1. Non-keydown events pass through.
 *   2. Ctrl/Cmd+Shift+C → browser copy (so OS clipboard gets the
 *      selection instead of the agent receiving Ctrl+C).
 *   3. Ctrl/Cmd+C (no shift) → copy if a selection exists, otherwise
 *      let xterm send SIGINT. Manager inspects the terminal state.
 *   4. Ctrl/Cmd+V        → clipboard paste, with image-fallback.
 *      Ctrl/Cmd+Shift+V  → clipboard paste, text only.
 *   5. Shift+Tab / Shift+Enter → `\x1b[Z` / `\x1b\r`.
 *   6. Anything else passes through to xterm's default handling.
 *
 * Tier 1 skipShell shortcuts (Ctrl+Shift+P, zoom, …) never reach this
 * function — the global capture listener claims them first. Tier 1
 * non-skipShell shortcuts (Ctrl+N, Ctrl+T) DO reach here when
 * the terminal is focused, fall through to `PASS`, and xterm forwards
 * the native bytes to the PTY so readline/tmux see them.
 */
export function resolveTerminalKey(ev: KeyboardEvent): KeyAction {
  if (ev.type !== 'keydown') return PASS

  // Match on `ev.code` (physical key) instead of `ev.key` (produced
  // character) so non-QWERTY layouts (Dvorak, AZERTY, Colemak) still
  // see the same Ctrl+C / Ctrl+V the user expects. `ev.key` would
  // change with the layout and silently break clipboard shortcuts.
  // Alt is excluded everywhere so Ctrl+Alt+V stays free for OS-level
  // bindings and matches the Tab/Enter checks below.
  const ctrlOrMeta = (ev.ctrlKey || ev.metaKey) && !ev.altKey

  if (ctrlOrMeta && ev.code === 'KeyC' && ev.shiftKey) {
    return BROWSER
  }

  if (ctrlOrMeta && ev.code === 'KeyC' && !ev.shiftKey) {
    return { kind: 'copy-or-sigint' }
  }

  if (ctrlOrMeta && ev.code === 'KeyV') {
    return ev.shiftKey ? { kind: 'paste-text-only' } : { kind: 'paste-text-or-image' }
  }

  // Match Shift+Tab / Shift+Enter via `logicalKey`: WebKitGTK regresses
  // `event.key` to `'Unidentified'` when Shift is held with non-character
  // keys, so a naive `ev.key === 'Tab'` check whiffs and the keystroke
  // falls through to xterm without preventDefault, letting WebKit's
  // default focus-traversal yank focus out of the terminal.
  const key = logicalKey(ev)

  if (key === 'Tab' && ev.shiftKey && !ev.ctrlKey && !ev.altKey && !ev.metaKey) {
    return { kind: 'send-pty', bytes: '\x1b[Z' }
  }

  if (key === 'Enter' && ev.shiftKey && !ev.ctrlKey && !ev.altKey && !ev.metaKey) {
    return { kind: 'send-pty', bytes: '\x1b\r' }
  }

  return PASS
}
