// Binds a CodeMirror view to a Monaco text model. The model is the buffer and owns the undo
// history, so undo is the same in Writing, in Source, and in every pane showing the file.
import { Annotation, ChangeSet, type ChangeSpec, type Extension, type Text, type Transaction } from '@codemirror/state'
import { EditorView, keymap, ViewPlugin, type ViewUpdate } from '@codemirror/view'
// Type-only: Monaco is already loaded by whoever created the model.
import type { editor, IDisposable } from 'monaco-editor'

/** Marks a transaction that mirrors a Monaco change. */
const fromModel = Annotation.define<boolean>()

/** A pause this long starts a new undo step, as CodeMirror's own history does. */
const GROUP_DELAY_MS = 500

type EditKind = 'type' | 'delete' | null

/** Runs of typing or of deleting share an undo step; every other edit is a step of its own. */
function editKind(tr: Transaction): EditKind {
  if (tr.isUserEvent('input.type')) return 'type'
  if (tr.isUserEvent('delete.backward') || tr.isUserEvent('delete.forward')) return 'delete'
  return null
}

function position(doc: Text, offset: number) {
  const line = doc.lineAt(offset)
  return { lineNumber: line.number, column: offset - line.from + 1 }
}

/** Monaco edits for a CodeMirror change set, in the coordinates of `startDoc`. */
function modelEdits(changes: ChangeSet, startDoc: Text): editor.IIdentifiedSingleEditOperation[] {
  const edits: editor.IIdentifiedSingleEditOperation[] = []
  changes.iterChanges((fromA, toA, _fromB, _toB, inserted) => {
    const start = position(startDoc, fromA)
    const end = position(startDoc, toA)
    edits.push({
      range: {
        startLineNumber: start.lineNumber,
        startColumn: start.column,
        endLineNumber: end.lineNumber,
        endColumn: end.column
      },
      // Monaco converts line breaks to the model's own.
      text: inserted.sliceString(0, inserted.length, '\n')
    })
  })
  return edits
}

/** The CodeMirror changes for a Monaco content event; null when the whole text must be replaced. */
function viewChanges(doc: Text, event: editor.IModelContentChangedEvent): ChangeSpec[] | null {
  if (event.isFlush) return null
  const changes: ChangeSpec[] = []
  for (const change of event.changes) {
    const { startLineNumber, startColumn, endLineNumber, endColumn } = change.range
    if (endLineNumber > doc.lines) return null
    changes.push({
      from: doc.line(startLineNumber).from + startColumn - 1,
      to: doc.line(endLineNumber).from + endColumn - 1,
      insert: change.text
    })
  }
  return changes
}

/** Binds the view to `model`; the view must start with the model's text. */
export function syncWithModel(model: editor.ITextModel): Extension {
  const step = (kind: 'undo' | 'redo') => (view: EditorView) => {
    if (view.state.readOnly) return false
    void model[kind]()
    return true
  }

  const plugin = ViewPlugin.define((view) => {
    // Set while this view's own edit runs through the model, so its echo is ignored.
    let applying = false
    let lastKind: EditKind = null
    let lastTime = 0
    // Keeps this view's first edit out of the step another editor left open.
    model.pushStackElement()

    const subscription: IDisposable = model.onDidChangeContent((event) => {
      if (applying) return
      lastKind = null
      const doc = view.state.doc
      let changes: ChangeSet | null = null
      try {
        const specs = viewChanges(doc, event)
        if (specs) changes = ChangeSet.of(specs, doc.length)
      } catch {
        // Out of step (should not happen): fall back to replacing the text.
      }
      if (!changes) {
        view.dispatch({
          changes: { from: 0, to: doc.length, insert: model.getValue() },
          annotations: fromModel.of(true)
        })
        return
      }
      if (!(event.isUndoing || event.isRedoing)) {
        view.dispatch({ changes, annotations: fromModel.of(true) })
        return
      }
      // Undo and redo put the cursor at the text they changed.
      let end = 0
      changes.iterChangedRanges((_fromA, _toA, _fromB, toB) => (end = toB))
      view.dispatch({ changes, selection: { anchor: end }, scrollIntoView: true, annotations: fromModel.of(true) })
    })

    return {
      update(update: ViewUpdate) {
        if (!update.docChanged) {
          // Moving the cursor ends a typing run.
          if (update.selectionSet) lastKind = null
          return
        }
        for (const tr of update.transactions) {
          if (!tr.docChanged || tr.annotation(fromModel)) continue
          const kind = editKind(tr)
          const now = Date.now()
          if (kind === null || kind !== lastKind || now - lastTime > GROUP_DELAY_MS) model.pushStackElement()
          lastKind = kind
          lastTime = now
          applying = true
          try {
            model.pushEditOperations([], modelEdits(tr.changes, tr.startState.doc), () => null)
          } finally {
            applying = false
          }
          if (kind === null) model.pushStackElement()
        }
      },
      destroy() {
        model.pushStackElement()
        subscription.dispose()
      }
    }
  })

  return [
    plugin,
    keymap.of([
      { key: 'Mod-z', run: step('undo'), preventDefault: true },
      { key: 'Mod-y', mac: 'Mod-Shift-z', run: step('redo'), preventDefault: true },
      { linux: 'Ctrl-Shift-z', run: step('redo'), preventDefault: true }
    ]),
    // The webview's own Undo (menu, gesture) would edit the DOM behind CodeMirror.
    EditorView.domEventHandlers({
      beforeinput(event, view) {
        const kind = event.inputType === 'historyUndo' ? 'undo' : event.inputType === 'historyRedo' ? 'redo' : null
        if (!kind) return false
        event.preventDefault()
        return step(kind)(view)
      }
    })
  ]
}
