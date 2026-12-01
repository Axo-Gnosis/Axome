// Editor commands shared by the CodeMirror keymap and the command palette.
import type { EditorView, KeyBinding } from '@codemirror/view'
import type { EditorAction } from '$lib/features/editor/actions.svelte'
import { getEffectiveBindings } from '$lib/features/command-palette/shortcuts/overrides.svelte'
import { parseShortcut } from '$lib/features/command-palette/shortcuts/spec'

export interface EditorCommand {
  /** Without the `editor:` prefix. */
  id: string
  label: string
  defaultKeybindings: string[]
  run: (view: EditorView) => boolean
}

const NAMED_KEYS: Record<string, string> = {
  enter: 'Enter',
  escape: 'Escape',
  space: 'Space',
  tab: 'Tab',
  backspace: 'Backspace',
  delete: 'Delete',
  home: 'Home',
  end: 'End',
  pageup: 'PageUp',
  pagedown: 'PageDown',
  arrowup: 'ArrowUp',
  arrowdown: 'ArrowDown',
  arrowleft: 'ArrowLeft',
  arrowright: 'ArrowRight'
}

function keyName(key: string): string | null {
  if (key.length === 1) return key
  const lower = key.toLowerCase()
  if (/^f([1-9]|1[0-2])$/.test(lower)) return lower.toUpperCase()
  return NAMED_KEYS[lower] ?? null
}

/** An Axome shortcut spec (`Ctrl+Shift+K`, chords space-separated) as a CodeMirror key; null when unsupported. */
export function toCodeMirrorKey(spec: string): string | null {
  const strokes = parseShortcut(spec)
  if (strokes.length === 0) return null
  const keys: string[] = []
  for (const stroke of strokes) {
    const name = keyName(stroke.key)
    if (!name) return null
    keys.push((stroke.alt ? 'Alt-' : '') + (stroke.ctrl ? 'Mod-' : '') + (stroke.shift ? 'Shift-' : '') + name)
  }
  return keys.join(' ')
}

/** Bindings from the user's effective shortcuts, so rebinding and unbinding apply. */
export function commandKeymap(commands: readonly EditorCommand[]): KeyBinding[] {
  const bindings: KeyBinding[] = []
  for (const command of commands) {
    for (const spec of getEffectiveBindings(`editor:${command.id}`, command.defaultKeybindings)) {
      const key = toCodeMirrorKey(spec)
      if (key) bindings.push({ key, run: command.run, preventDefault: true })
    }
  }
  return bindings
}

export function commandActions(view: EditorView, commands: readonly EditorCommand[]): EditorAction[] {
  return commands.map(({ id, label, defaultKeybindings, run }) => ({
    id,
    label,
    defaultKeybindings,
    run: () => {
      // Focus first: a command that opens a panel moves focus there.
      view.focus()
      run(view)
    }
  }))
}
