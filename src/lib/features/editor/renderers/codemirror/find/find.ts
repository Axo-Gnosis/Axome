// Find, Replace and Go to Line: @codemirror/search's engine behind Axome's own panels.
import {
  closeSearchPanel,
  findNext,
  findPrevious,
  getSearchQuery,
  openSearchPanel,
  search,
  searchPanelOpen,
  setSearchQuery,
  type SearchQuery
} from '@codemirror/search'
import { type EditorState, type Extension, Prec, StateEffect, StateField } from '@codemirror/state'
import { type EditorView, keymap, showPanel } from '@codemirror/view'
import type { EditorCommand } from '../core/keymap'
import { sveltePanel } from '../core/panel'
import FindPanel from './FindPanel.svelte'
import GoToLinePanel from './GoToLinePanel.svelte'

/** Shows or hides the Replace row of the find panel. */
export const setReplaceOpen = StateEffect.define<boolean>()

export const replaceOpen = StateField.define<boolean>({
  create: () => false,
  update: (open, tr) => tr.effects.reduce((value, effect) => (effect.is(setReplaceOpen) ? effect.value : value), open)
})

export const setGoToLineOpen = StateEffect.define<boolean>()

const goToLineOpen = StateField.define<boolean>({
  create: () => false,
  update: (open, tr) => tr.effects.reduce((value, effect) => (effect.is(setGoToLineOpen) ? effect.value : value), open),
  provide: (field) =>
    showPanel.from(field, (open) =>
      open ? sveltePanel(GoToLinePanel, (view) => ({ view, close: () => closeGoToLine(view) })) : null
    )
})

function closeGoToLine(view: EditorView): boolean {
  if (!view.state.field(goToLineOpen, false)) return false
  view.dispatch({ effects: setGoToLineOpen.of(false) })
  view.focus()
  return true
}

function openFind(view: EditorView, replace: boolean): boolean {
  const { state } = view
  const previous = getSearchQuery(state)
  view.dispatch({ effects: [setGoToLineOpen.of(false), setReplaceOpen.of(replace && !state.readOnly)] })
  openSearchPanel(view)
  // Only a single-line selection prefills the query, as in Monaco.
  const selection = view.state.selection.main
  const { doc } = view.state
  if (doc.lineAt(selection.from).number !== doc.lineAt(selection.to).number) {
    view.dispatch({ effects: setSearchQuery.of(previous) })
  }
  return true
}

function openGoToLine(view: EditorView): boolean {
  if (searchPanelOpen(view.state)) closeSearchPanel(view)
  view.dispatch({ effects: setGoToLineOpen.of(true) })
  return true
}

export function findSupport(): Extension {
  return [
    search({ top: true, createPanel: sveltePanel(FindPanel, (view, updates) => ({ view, updates })) }),
    replaceOpen,
    goToLineOpen,
    // Esc in the text closes whichever panel is open.
    Prec.low(keymap.of([{ key: 'Escape', run: (view) => closeSearchPanel(view) || closeGoToLine(view) }]))
  ]
}

export const findCommands: EditorCommand[] = [
  { id: 'actions.find', label: 'Find', defaultKeybindings: ['Ctrl+F'], run: (view) => openFind(view, false) },
  {
    id: 'editor.action.startFindReplaceAction',
    label: 'Replace',
    defaultKeybindings: ['Ctrl+H'],
    run: (view) => openFind(view, true)
  },
  { id: 'editor.action.nextMatchFindAction', label: 'Find Next', defaultKeybindings: ['F3'], run: findNext },
  {
    id: 'editor.action.previousMatchFindAction',
    label: 'Find Previous',
    defaultKeybindings: ['Shift+F3'],
    run: findPrevious
  },
  { id: 'editor.action.gotoLine', label: 'Go to Line', defaultKeybindings: ['Ctrl+G'], run: openGoToLine }
]

/** Start offsets of the query's matches, stopping at `limit`. */
export function countMatches(state: EditorState, query: SearchQuery, limit = 9999): number[] {
  const starts: number[] = []
  if (!query.valid) return starts
  const cursor = query.getCursor(state)
  for (let next = cursor.next(); !next.done && starts.length < limit; next = cursor.next()) {
    starts.push(next.value.from)
  }
  return starts
}
