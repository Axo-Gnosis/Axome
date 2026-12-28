// The Writing editor: a CodeMirror view over a file's Monaco text model.
import { autocompletion, type CompletionSource } from '@codemirror/autocomplete'
import { defaultKeymap, indentWithTab } from '@codemirror/commands'
import { syntaxHighlighting, syntaxTree } from '@codemirror/language'
import { Compartment, EditorState, type Extension, Prec } from '@codemirror/state'
import { drawSelection, EditorView, keymap } from '@codemirror/view'
import type { editor } from 'monaco-editor'
import type { TextRevealTarget } from '$lib/features/workbench/surfaces/text/buffers.svelte'
import { commandKeymap, type EditorCommand } from '../core/keymap'
import { svelteContext } from '../core/panel'
import { baseTheme, polarityTheme, revealedSyntax, widthTheme, writingTheme } from '../core/theme'
import { findCommands, findSupport } from '../find/find'
import { revealTarget } from '../core/reveal'
import { blocks } from './blocks'
import { markdownCommands } from './commands'
import { markdownContext, type MarkdownContext } from './context'
import { fences } from './fences'
import { frontmatterSupport } from './frontmatter'
import { markdownSupport } from './language'
import { linkCompletion, openMarkdownHref } from './links'
import { linkTarget, livePreview } from './livePreview'
import { syncWithModel } from './modelSync'

// Re-exported so the editor component loads CodeMirror through this one dynamic import.
export { commandActions } from '../core/keymap'

export type MarkdownWidth = 'narrow' | 'wide' | 'full'

/** What a tab keeps of its Writing editor while unmounted. */
export interface WritingViewState {
  anchor: number
  head: number
  scrollTop: number
}

export interface MarkdownViewOptions {
  parent: HTMLElement
  model: editor.ITextModel
  /** Where this tab's Writing editor last was. */
  restored: WritingViewState | null
  readonly: boolean
  width: MarkdownWidth
  polarity: 'light' | 'dark'
  context: MarkdownContext
  onChange: () => void
  onFocus: () => void
  onBlur: () => void
  /** Svelte contexts for panels (Find, Go to Line). */
  svelteContext: Map<unknown, unknown>
}

export interface MarkdownView {
  view: EditorView
  commands: readonly EditorCommand[]
  setWidth(width: MarkdownWidth): void
  setPolarity(polarity: 'light' | 'dark'): void
  refreshKeymap(): void
  reveal(target: TextRevealTarget): void
  /** Prepares a right-click at client coordinates: moves the cursor there unless it hits the selection; returns the link under it. */
  contextMenuAt(x: number, y: number): string | null
  openLink(href: string): void
  viewState(): WritingViewState
  destroy(): void
}

const COMMANDS: readonly EditorCommand[] = [...markdownCommands, ...findCommands]

export function createMarkdownView(options: MarkdownViewOptions): MarkdownView {
  const { model, context } = options
  let widthValue = options.width
  let polarityValue = options.polarity
  const keys = new Compartment()
  const width = new Compartment()
  const theme = new Compartment()

  const frontmatter = frontmatterSupport(context)
  const sources: CompletionSource[] = [...(frontmatter.source ? [frontmatter.source] : []), linkCompletion]

  const listener = EditorView.updateListener.of((update) => {
    if (update.docChanged) options.onChange()
    if (update.focusChanged) {
      if (update.view.hasFocus) options.onFocus()
      else options.onBlur()
    }
  })

  const extensions: Extension = [
    keys.of(Prec.high(keymap.of(commandKeymap(COMMANDS)))),
    keymap.of([...defaultKeymap, indentWithTab]),
    drawSelection(),
    EditorView.lineWrapping,
    EditorState.readOnly.of(options.readonly),
    markdownSupport,
    syntaxHighlighting(revealedSyntax),
    baseTheme,
    theme.of(polarityTheme(polarityValue)),
    writingTheme,
    markdownContext.of(context),
    svelteContext.of(options.svelteContext),
    livePreview,
    blocks,
    fences,
    frontmatter.extension,
    autocompletion({ override: sources, activateOnTyping: true, icons: false }),
    findSupport(),
    width.of(widthTheme[widthValue]),
    syncWithModel(model),
    listener
  ]

  const view = new EditorView({
    state: EditorState.create({ doc: model.getValue(), extensions }),
    parent: options.parent
  })
  const restored = options.restored
  if (restored) {
    // The text may have changed since; a clamped position is still a sensible place to land.
    const max = view.state.doc.length
    view.dispatch({ selection: { anchor: Math.min(restored.anchor, max), head: Math.min(restored.head, max) } })
    view.scrollDOM.scrollTop = restored.scrollTop
  }

  return {
    view,
    commands: COMMANDS,
    setWidth(next) {
      if (next === widthValue) return
      widthValue = next
      view.dispatch({ effects: width.reconfigure(widthTheme[next]) })
    },
    setPolarity(next) {
      if (next === polarityValue) return
      polarityValue = next
      view.dispatch({ effects: theme.reconfigure(polarityTheme(next)) })
    },
    refreshKeymap() {
      view.dispatch({ effects: keys.reconfigure(Prec.high(keymap.of(commandKeymap(COMMANDS)))) })
    },
    reveal(target) {
      revealTarget(view, target)
    },
    contextMenuAt(x, y) {
      const pos = view.posAtCoords({ x, y })
      if (pos == null) return null
      if (!view.state.selection.ranges.some((range) => range.from <= pos && pos <= range.to)) {
        view.dispatch({ selection: { anchor: pos } })
      }
      return linkTarget(view.state, syntaxTree(view.state).resolveInner(pos, 1))
    },
    openLink(href) {
      openMarkdownHref(view, href)
    },
    viewState() {
      const main = view.state.selection.main
      return { anchor: main.anchor, head: main.head, scrollTop: view.scrollDOM.scrollTop }
    },
    destroy() {
      view.destroy()
    }
  }
}
