// Monaco's editor actions as palette entries.

import type { editor } from 'monaco-editor'
import type { EditorAction } from '$lib/features/editor/actions.svelte'
import { getMonacoDefaultKeybindings } from '$lib/features/editor/renderers/monaco/core/keybindings'

const HIDDEN_ACTIONS = new Set([
  'editor.action.quickCommand',
  'editor.action.quickOutline',
  'editor.action.selectAll',
  'editor.action.clipboardCopyAction',
  'editor.action.clipboardCutAction',
  'editor.action.clipboardPasteAction',
  'undo',
  'redo',
  'cursorUndo',
  'cursorRedo',
  'editor.action.setSelectionAnchor',
  'editor.action.webvieweditor.showFind'
])

const HIDDEN_PREFIXES = ['_', 'deleteWord', 'cursor', 'lineBreak', 'tab', 'outdent', 'type']

export function monacoEditorActions(editorInstance: editor.IStandaloneCodeEditor): EditorAction[] {
  return editorInstance
    .getSupportedActions()
    .filter((action) => {
      if (HIDDEN_ACTIONS.has(action.id)) return false
      return !HIDDEN_PREFIXES.some((prefix) => action.id.startsWith(prefix))
    })
    .map((action) => ({
      id: action.id,
      label: action.label,
      defaultKeybindings: getMonacoDefaultKeybindings(action.id),
      run: () => action.run()
    }))
}
