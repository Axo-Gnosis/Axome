// Frontmatter completion, hover and diagnostics for axo agent, mode, keyword and skill files.
import { type Completion, type CompletionSource, startCompletion } from '@codemirror/autocomplete'
import { linter } from '@codemirror/lint'
import type { EditorState, Extension } from '@codemirror/state'
import { EditorView, hoverTooltip } from '@codemirror/view'
import {
  completeFrontmatter,
  diagnoseFrontmatter,
  frontmatterBlock,
  frontmatterKind,
  hoverFrontmatter
} from '$lib/features/editor/frontmatter/schema'
import { splitRemotePath } from '$lib/utils/paths'
import type { MarkdownContext } from './context'

const DIAGNOSTIC_DELAY_MS = 300

function block(state: EditorState): string[] | null {
  return frontmatterBlock((n) => state.doc.line(n).text, state.doc.lines)
}

const hoverTheme = EditorView.baseTheme({
  '.cm-md-frontmatter-hover': { maxWidth: '40ch', padding: '4px 8px' }
})

export function frontmatterSupport(context: MarkdownContext): {
  extension: Extension
  source: CompletionSource | null
} {
  const path = context.diskPath
  const kind = path ? frontmatterKind(splitRemotePath(path)?.path ?? path) : null
  // The path gate: ordinary Markdown gets no schema hints.
  if (!kind) return { extension: [], source: null }

  const source: CompletionSource = (completion) => {
    const { state, pos } = completion
    const lines = block(state)
    const line = state.doc.lineAt(pos)
    if (!lines || line.number >= lines.length) return null
    const items = completeFrontmatter(kind, lines, line.number - 1, pos - line.from)
    if (items.length === 0) return null
    const options: Completion[] = items.map((item) => ({
      label: item.label,
      detail: item.detail,
      apply: (view, _completion, _from, to) => {
        const start = line.from + item.from
        // Typing after the list opened extends the span CodeMirror reports.
        const end = Math.max(to, line.from + item.to)
        view.dispatch({
          changes: { from: start, to: end, insert: item.insert },
          selection: { anchor: start + item.insert.length },
          userEvent: 'input.complete'
        })
        if (item.suggestValues) startCompletion(view)
      }
    }))
    return { from: line.from + items[0].from, options, validFor: /^[\w-]*$/ }
  }

  const hover = hoverTooltip((view, pos) => {
    const lines = block(view.state)
    const line = view.state.doc.lineAt(pos)
    if (!lines || line.number >= lines.length) return null
    const found = hoverFrontmatter(kind, lines, line.number - 1, pos - line.from)
    if (!found) return null
    return {
      pos: line.from + found.from,
      end: line.from + found.to,
      above: true,
      create: () => {
        const dom = document.createElement('div')
        dom.className = 'cm-md-frontmatter-hover'
        dom.textContent = found.text
        return { dom }
      }
    }
  })

  const lint = linter(
    (view) => {
      const lines = block(view.state)
      if (!lines) return []
      return diagnoseFrontmatter(kind, lines).map((problem) => {
        const line = view.state.doc.line(problem.line + 1)
        return {
          from: line.from + problem.start,
          to: line.from + problem.end,
          severity: problem.severity,
          message: problem.message
        }
      })
    },
    { delay: DIAGNOSTIC_DELAY_MS }
  )

  return { extension: [hover, lint, hoverTheme], source }
}
