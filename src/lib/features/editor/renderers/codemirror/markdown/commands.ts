// Markdown formatting and insert commands. Each edits only the text it formats.
import { startCompletion } from '@codemirror/autocomplete'
import { toggleComment } from '@codemirror/commands'
import { EditorSelection, type ChangeSpec, type EditorState } from '@codemirror/state'
import type { EditorView } from '@codemirror/view'
import type { EditorCommand } from '../core/keymap'

type Command = (view: EditorView) => boolean

const USER_EVENT = 'input.format'

/** Wraps each selection in `marker`, or unwraps it when the marker already surrounds it. */
export function toggleInline(marker: string): Command {
  const size = marker.length
  return (view) => {
    const { state } = view
    if (state.readOnly) return false
    const transaction = state.changeByRange((range) => {
      const text = state.sliceDoc(range.from, range.to)
      // The selection itself includes the markers.
      if (text.length >= size * 2 && text.startsWith(marker) && text.endsWith(marker)) {
        return {
          changes: [
            { from: range.from, to: range.from + size },
            { from: range.to - size, to: range.to }
          ],
          range: EditorSelection.range(range.from, range.to - size * 2)
        }
      }
      // The markers sit just outside the selection.
      if (
        state.sliceDoc(range.from - size, range.from) === marker &&
        state.sliceDoc(range.to, range.to + size) === marker
      ) {
        return {
          changes: [
            { from: range.from - size, to: range.from },
            { from: range.to, to: range.to + size }
          ],
          range: EditorSelection.range(range.from - size, range.to - size)
        }
      }
      return {
        changes: [
          { from: range.from, insert: marker },
          { from: range.to, insert: marker }
        ],
        range: EditorSelection.range(range.from + size, range.to + size)
      }
    })
    view.dispatch(state.update(transaction, { scrollIntoView: true, userEvent: USER_EVENT }))
    return true
  }
}

/** Line numbers touched by the selection, each once, in order. */
function selectedLines(state: EditorState): number[] {
  const lines = new Set<number>()
  for (const range of state.selection.ranges) {
    const last = state.doc.lineAt(range.to).number
    for (let line = state.doc.lineAt(range.from).number; line <= last; line++) lines.add(line)
  }
  return [...lines].sort((a, b) => a - b)
}

function editLines(view: EditorView, edit: (text: string) => { from: number; to: number; insert: string } | null) {
  const { state } = view
  if (state.readOnly) return false
  const changes: ChangeSpec[] = []
  for (const number of selectedLines(state)) {
    const line = state.doc.line(number)
    const change = edit(line.text)
    if (change) changes.push({ from: line.from + change.from, to: line.from + change.to, insert: change.insert })
  }
  if (changes.length > 0) view.dispatch({ changes, scrollIntoView: true, userEvent: USER_EVENT })
  return true
}

const HEADING = /^#{1,6}\s+/

/** Sets each selected line's heading level; 0 makes it body text. */
export function setHeading(level: 0 | 1 | 2 | 3 | 4 | 5 | 6): Command {
  const prefix = level === 0 ? '' : `${'#'.repeat(level)} `
  return (view) =>
    editLines(view, (text) => {
      const current = HEADING.exec(text)?.[0] ?? ''
      if (current === prefix) return null
      return { from: 0, to: current.length, insert: prefix }
    })
}

type LinePrefix = 'bullet' | 'ordered' | 'task' | 'quote'

const PREFIXES: Record<LinePrefix, { insert: string; match: RegExp }> = {
  task: { insert: '- [ ] ', match: /^[-*+]\s+\[[ xX]\]\s+/ },
  bullet: { insert: '- ', match: /^[-*+]\s+(?!\[[ xX]\]\s)/ },
  ordered: { insert: '1. ', match: /^\d+[.)]\s+/ },
  quote: { insert: '> ', match: /^>\s?/ }
}
const LIST_PREFIX = /^(?:[-*+]\s+\[[ xX]\]\s+|[-*+]\s+|\d+[.)]\s+)/

/** Toggles a list or quote prefix on the selected lines, replacing another list prefix when present. */
export function toggleLinePrefix(kind: LinePrefix): Command {
  const { insert, match } = PREFIXES[kind]
  return (view) => {
    const { state } = view
    const lines = selectedLines(state).map((number) => state.doc.line(number).text)
    const filled = lines.filter((text) => text.trim() !== '')
    const remove = filled.length > 0 && filled.every((text) => match.test(text.trimStart()))
    return editLines(view, (text) => {
      if (text.trim() === '') return null
      const indent = text.length - text.trimStart().length
      const body = text.slice(indent)
      if (remove) return { from: indent, to: indent + (match.exec(body)?.[0].length ?? 0), insert: '' }
      const existing = kind === 'quote' ? '' : (LIST_PREFIX.exec(body)?.[0] ?? '')
      return { from: indent, to: indent + existing.length, insert }
    })
  }
}

/** `[text]()` or `![text]()` around the selection, cursor between the parentheses, then path completion. */
function insertLinkLike(prefix: string): Command {
  return (view) => {
    const { state } = view
    if (state.readOnly) return false
    const range = state.selection.main
    const text = state.sliceDoc(range.from, range.to)
    const insert = `${prefix}[${text}]()`
    view.dispatch({
      changes: { from: range.from, to: range.to, insert },
      selection: { anchor: range.from + insert.length - 1 },
      scrollIntoView: true,
      userEvent: USER_EVENT
    })
    startCompletion(view)
    return true
  }
}

/**
 * Inserts a block on its own lines: in place of the selected lines or a blank cursor line, otherwise
 * after the cursor line. A blank line is added before and after when the neighbours are not blank.
 */
function insertBlock(block: (selected: string) => { text: string; cursor: number }): Command {
  return (view) => {
    const { state } = view
    const { doc } = state
    if (state.readOnly) return false
    const range = state.selection.main
    const first = doc.lineAt(range.from)
    const last = doc.lineAt(range.to)
    const afterLine = range.empty && first.text.trim() !== ''
    const from = afterLine ? first.to : first.from
    const to = last.to
    const { text, cursor } = block(range.empty ? '' : doc.sliceString(first.from, last.to))
    const before = afterLine ? '\n\n' : first.number > 1 && doc.line(first.number - 1).text.trim() !== '' ? '\n' : ''
    const after = last.number < doc.lines && doc.line(last.number + 1).text.trim() !== '' ? '\n' : ''
    view.dispatch({
      changes: { from, to, insert: before + text + after },
      selection: { anchor: from + before.length + cursor },
      scrollIntoView: true,
      userEvent: USER_EVENT
    })
    return true
  }
}

const fixed = (text: string, cursor: number) => insertBlock(() => ({ text, cursor }))

const TABLE = '| Column | Column |\n| --- | --- |\n|  |  |'
const ALERT = '> [!NOTE]\n> '

const codeBlock = insertBlock((selected) => ({ text: `\`\`\`\n${selected}${selected ? '\n' : ''}\`\`\``, cursor: 3 }))

export const markdownCommands: EditorCommand[] = [
  { id: 'markdown.bold', label: 'Bold', defaultKeybindings: ['Ctrl+B'], run: toggleInline('**') },
  { id: 'markdown.italic', label: 'Italic', defaultKeybindings: ['Ctrl+I'], run: toggleInline('*') },
  { id: 'markdown.strikethrough', label: 'Strikethrough', defaultKeybindings: [], run: toggleInline('~~') },
  { id: 'markdown.inlineCode', label: 'Inline Code', defaultKeybindings: [], run: toggleInline('`') },
  ...([1, 2, 3, 4, 5, 6] as const).map((level) => ({
    id: `markdown.heading${level}`,
    label: `Heading ${level}`,
    defaultKeybindings: [],
    run: setHeading(level)
  })),
  { id: 'markdown.body', label: 'Body Text', defaultKeybindings: [], run: setHeading(0) },
  { id: 'markdown.bulletList', label: 'Bullet List', defaultKeybindings: [], run: toggleLinePrefix('bullet') },
  { id: 'markdown.numberedList', label: 'Numbered List', defaultKeybindings: [], run: toggleLinePrefix('ordered') },
  { id: 'markdown.taskList', label: 'Task List', defaultKeybindings: [], run: toggleLinePrefix('task') },
  { id: 'markdown.quote', label: 'Quote', defaultKeybindings: [], run: toggleLinePrefix('quote') },
  { id: 'markdown.insertLink', label: 'Insert Link', defaultKeybindings: [], run: insertLinkLike('') },
  { id: 'markdown.insertImage', label: 'Insert Image', defaultKeybindings: [], run: insertLinkLike('!') },
  { id: 'markdown.insertTable', label: 'Insert Table', defaultKeybindings: [], run: fixed(TABLE, 2) },
  { id: 'markdown.insertCodeBlock', label: 'Insert Code Block', defaultKeybindings: [], run: codeBlock },
  // The blank line before a rule matters: `---` directly under text is a heading underline.
  { id: 'markdown.insertRule', label: 'Insert Horizontal Rule', defaultKeybindings: [], run: fixed('---', 3) },
  { id: 'markdown.insertAlert', label: 'Insert Alert', defaultKeybindings: [], run: fixed(ALERT, ALERT.length) },
  {
    id: 'editor.action.commentLine',
    label: 'Toggle Line Comment',
    defaultKeybindings: ['Ctrl+/'],
    run: (view) => !view.state.readOnly && toggleComment(view)
  }
]
