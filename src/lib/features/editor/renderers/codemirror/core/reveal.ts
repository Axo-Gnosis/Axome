import { EditorSelection } from '@codemirror/state'
import { EditorView } from '@codemirror/view'
import type { TextRevealTarget } from '$lib/features/workbench/surfaces/text/buffers.svelte'

/** 1-based line and column to a document offset, clamped to the document. */
function offset(view: EditorView, lineNumber: number, column: number): number {
  const { doc } = view.state
  const line = doc.line(Math.min(Math.max(1, Math.floor(lineNumber) || 1), doc.lines))
  return line.from + Math.min(Math.max(0, Math.floor(column) - 1 || 0), line.length)
}

export function revealTarget(view: EditorView, target: TextRevealTarget): void {
  const selection =
    target.kind === 'range'
      ? EditorSelection.range(
          offset(view, target.startLineNumber, target.startColumn),
          offset(view, target.endLineNumber, target.endColumn)
        )
      : EditorSelection.cursor(offset(view, target.lineNumber, target.column))
  view.dispatch({ selection, effects: EditorView.scrollIntoView(selection.head, { y: 'center' }) })
}
