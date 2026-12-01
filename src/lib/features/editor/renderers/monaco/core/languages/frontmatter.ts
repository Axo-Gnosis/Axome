// Monaco completion, hover and diagnostics for the YAML frontmatter of axo agent,
// mode, keyword and skill files. The schema and scanning live in editor/frontmatter.

import type * as MonacoModule from 'monaco-editor'
import {
  completeFrontmatter,
  diagnoseFrontmatter,
  frontmatterBlock,
  frontmatterKind,
  hoverFrontmatter,
  type FrontmatterKind
} from '$lib/features/editor/frontmatter/schema'
import { modelHostPath } from '$lib/features/editor/renderers/monaco/text/modelCache'

type Monaco = typeof MonacoModule
type Model = MonacoModule.editor.ITextModel

function modelKind(model: Model): FrontmatterKind | null {
  const path = modelHostPath(model.uri)
  return path ? frontmatterKind(path) : null
}

function modelBlock(model: Model): string[] | null {
  return frontmatterBlock((n) => model.getLineContent(n), model.getLineCount())
}

const MARKER_OWNER = 'axo-frontmatter'
const DIAGNOSTIC_DELAY_MS = 300
let registered = false

/** Register frontmatter support for markdown models once per Monaco instance. */
export function registerFrontmatterSupport(monaco: Monaco): void {
  if (registered) return
  registered = true

  monaco.languages.registerCompletionItemProvider('markdown', {
    triggerCharacters: [':', ' '],
    provideCompletionItems(model, position) {
      const kind = modelKind(model)
      const lines = kind ? modelBlock(model) : null
      if (!kind || !lines) return { suggestions: [] }
      const items = completeFrontmatter(kind, lines, position.lineNumber - 1, position.column - 1)
      return {
        suggestions: items.map((item) => ({
          label: item.label,
          kind: item.detail
            ? monaco.languages.CompletionItemKind.Property
            : monaco.languages.CompletionItemKind.EnumMember,
          insertText: item.insert,
          documentation: item.detail ? { value: item.detail } : undefined,
          range: {
            startLineNumber: position.lineNumber,
            endLineNumber: position.lineNumber,
            startColumn: item.from + 1,
            endColumn: item.to + 1
          },
          command: item.suggestValues ? { id: 'editor.action.triggerSuggest', title: 'Suggest values' } : undefined
        }))
      }
    }
  })

  monaco.languages.registerHoverProvider('markdown', {
    provideHover(model, position) {
      const kind = modelKind(model)
      const lines = kind ? modelBlock(model) : null
      if (!kind || !lines) return null
      const hover = hoverFrontmatter(kind, lines, position.lineNumber - 1, position.column - 1)
      if (!hover) return null
      return {
        range: {
          startLineNumber: position.lineNumber,
          endLineNumber: position.lineNumber,
          startColumn: hover.from + 1,
          endColumn: hover.to + 1
        },
        contents: [{ value: hover.text }]
      }
    }
  })

  for (const model of monaco.editor.getModels()) watchModel(monaco, model)
  monaco.editor.onDidCreateModel((model) => watchModel(monaco, model))
}

function watchModel(monaco: Monaco, model: Model): void {
  const kind = modelKind(model)
  if (!kind) return
  let timer: ReturnType<typeof setTimeout> | undefined

  const validate = () => {
    timer = undefined
    const lines = model.getLanguageId() === 'markdown' ? modelBlock(model) : null
    const problems = lines ? diagnoseFrontmatter(kind, lines) : []
    monaco.editor.setModelMarkers(
      model,
      MARKER_OWNER,
      problems.map((problem) => ({
        severity: problem.severity === 'error' ? monaco.MarkerSeverity.Error : monaco.MarkerSeverity.Warning,
        message: problem.message,
        startLineNumber: problem.line + 1,
        endLineNumber: problem.line + 1,
        startColumn: problem.start + 1,
        endColumn: problem.end + 1
      }))
    )
  }

  const content = model.onDidChangeContent(() => {
    clearTimeout(timer)
    timer = setTimeout(validate, DIAGNOSTIC_DELAY_MS)
  })
  const language = model.onDidChangeLanguage(validate)
  model.onWillDispose(() => {
    clearTimeout(timer)
    content.dispose()
    language.dispose()
    monaco.editor.setModelMarkers(model, MARKER_OWNER, [])
  })
  validate()
}
