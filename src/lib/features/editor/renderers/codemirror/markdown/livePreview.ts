// Inline Writing layer: hides Markdown syntax except on lines the selection touches.
import { syntaxTree } from '@codemirror/language'
import { type EditorState, type Range, StateEffect } from '@codemirror/state'
import { Decoration, type DecorationSet, EditorView, ViewPlugin, type ViewUpdate, WidgetType } from '@codemirror/view'
import type { SyntaxNode } from '@lezer/common'
import { imageParagraphImage } from './blocks'
import { openMarkdownHref } from './links'

/** Selection line spans (1-based line numbers) that reveal raw syntax. */
type RevealLines = { from: number; to: number }[]

const pointerReleased = StateEffect.define<null>()

const hidden = Decoration.replace({})

class BulletWidget extends WidgetType {
  eq() {
    return true
  }

  toDOM() {
    const span = document.createElement('span')
    span.className = 'cm-md-bullet'
    span.textContent = '•'
    return span
  }
}

const bullet = Decoration.replace({ widget: new BulletWidget() })

class CheckboxWidget extends WidgetType {
  constructor(readonly checked: boolean) {
    super()
  }

  eq(other: CheckboxWidget) {
    return other.checked === this.checked
  }

  toDOM(view: EditorView) {
    const input = document.createElement('input')
    input.type = 'checkbox'
    input.className = 'cm-md-task'
    input.checked = this.checked
    input.disabled = view.state.readOnly
    // Keep the editor selection where it is; the click itself toggles.
    input.addEventListener('mousedown', (event) => event.preventDefault())
    input.addEventListener('click', (event) => {
      if (view.state.readOnly) {
        event.preventDefault()
        return
      }
      // The widget replaces `[ ]` / `[x]`; the state character sits one past its start.
      const at = view.posAtDOM(input) + 1
      const checked = /[xX]/.test(view.state.sliceDoc(at, at + 1))
      view.dispatch({ changes: { from: at, to: at + 1, insert: checked ? ' ' : 'x' }, userEvent: 'input.toggle' })
    })
    return input
  }

  // Let clicks reach the checkbox instead of the editor.
  ignoreEvent() {
    return true
  }
}

const ALERT_TYPES = ['note', 'tip', 'important', 'warning', 'caution'] as const
type AlertType = (typeof ALERT_TYPES)[number]
// The same marker rule as the preview's remark-github-blockquote-alert: text may follow it.
const ALERT_LINE = /^>\s*\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\]/i

class AlertTitleWidget extends WidgetType {
  constructor(readonly type: AlertType) {
    super()
  }

  eq(other: AlertTitleWidget) {
    return other.type === this.type
  }

  toDOM() {
    const span = document.createElement('span')
    span.className = 'cm-md-alert-title'
    span.textContent = this.type[0].toUpperCase() + this.type.slice(1)
    return span
  }
}

const lineClass = (className: string) => Decoration.line({ class: className })
const markClass = (className: string) => Decoration.mark({ class: className })

const STYLE_MARKS: Record<string, { mark: Decoration; child: string }> = {
  StrongEmphasis: { mark: markClass('cm-md-strong'), child: 'EmphasisMark' },
  Emphasis: { mark: markClass('cm-md-em'), child: 'EmphasisMark' },
  Strikethrough: { mark: markClass('cm-md-strike'), child: 'StrikethroughMark' }
}
const inlineCode = markClass('cm-md-code')
const link = markClass('cm-md-link')
const ordinal = markClass('cm-md-ordinal')
const quoteLine = lineClass('cm-md-quote')
const hrLine = lineClass('cm-md-hr')
const fenceLine = lineClass('cm-md-fence')
const fenceFirst = lineClass('cm-md-fence cm-md-fence-first')
const fenceLast = lineClass('cm-md-fence cm-md-fence-last')
const fenceOnly = lineClass('cm-md-fence cm-md-fence-first cm-md-fence-last')
const fenceMark = markClass('cm-md-fence-mark')
const frontmatterLine = lineClass('cm-md-frontmatter')
const htmlLine = lineClass('cm-md-html')
const imageSource = markClass('cm-md-image-source')
const headingLines = [1, 2, 3, 4, 5, 6].map((level) => lineClass(`cm-md-h${level}`))
const alertLines = Object.fromEntries(
  ALERT_TYPES.map((type) => [type, lineClass(`cm-md-alert cm-md-alert-${type}`)])
) as Record<AlertType, Decoration>
const alertTitles = Object.fromEntries(
  ALERT_TYPES.map((type) => [type, Decoration.replace({ widget: new AlertTitleWidget(type) })])
) as Record<AlertType, Decoration>

function revealLines(state: EditorState, focused: boolean): RevealLines {
  if (!focused) return []
  return state.selection.ranges.map((range) => ({
    from: state.doc.lineAt(range.from).number,
    to: state.doc.lineAt(range.to).number
  }))
}

function build(view: EditorView, reveal: RevealLines): { decorations: DecorationSet; atomic: DecorationSet } {
  const { state } = view
  const { doc } = state
  const ranges: Range<Decoration>[] = []
  const atomic: Range<Decoration>[] = []
  // Nodes spanning several visible ranges are entered once per range; skip repeats.
  const seen = new Set<string>()

  const add = (deco: Decoration, from: number, to = from) => {
    const key = `${from}:${to}:${(deco.spec.class as string | undefined) ?? (deco.spec.widget ? 'w' : 'r')}`
    if (seen.has(key)) return
    seen.add(key)
    ranges.push(deco.range(from, to))
    if (from < to && (deco === hidden || deco.spec.widget)) atomic.push(deco.range(from, to))
  }
  const hide = (from: number, to: number) => {
    if (from < to) add(hidden, from, to)
  }
  /** Hides `node` and one space after it. */
  const hideWithSpace = (node: SyntaxNode) =>
    hide(node.from, node.to + (doc.sliceString(node.to, node.to + 1) === ' ' ? 1 : 0))
  const revealed = (node: SyntaxNode) => {
    const first = doc.lineAt(node.from).number
    const last = doc.lineAt(node.to).number
    return reveal.some((lines) => lines.from <= last && lines.to >= first)
  }
  const hideChildren = (node: SyntaxNode, name: string) => {
    for (const child of node.getChildren(name)) hide(child.from, child.to)
  }
  /** Line decorations for the lines of [start, end] inside the visible range [from, to]. */
  const eachLine = (
    start: number,
    end: number,
    from: number,
    to: number,
    decorate: (line: number, pos: number) => void
  ) => {
    const first = doc.lineAt(Math.max(start, from)).number
    const last = doc.lineAt(Math.min(end, to)).number
    for (let line = first; line <= last; line++) decorate(line, doc.line(line).from)
  }
  const nodeLines = (node: SyntaxNode, from: number, to: number, decorate: (line: number, pos: number) => void) =>
    eachLine(node.from, node.to, from, to, decorate)

  for (const { from, to } of view.visibleRanges) {
    syntaxTree(state).iterate({
      from,
      to,
      enter: (ref) => {
        const node = ref.node
        const name = ref.name

        const heading = /^ATXHeading([1-6])$/.exec(name)
        if (heading) {
          add(headingLines[Number(heading[1]) - 1], doc.lineAt(node.from).from)
          if (!revealed(node)) for (const mark of node.getChildren('HeaderMark')) hideWithSpace(mark)
          return
        }

        const setext = /^SetextHeading([12])$/.exec(name)
        if (setext) {
          // The underline stays visible; only the text lines take the heading style.
          const underline = node.getChild('HeaderMark')
          const textEnd = underline ? doc.lineAt(underline.from).from - 1 : node.to
          if (textEnd >= node.from) {
            eachLine(node.from, textEnd, from, to, (_, pos) => add(headingLines[Number(setext[1]) - 1], pos))
          }
          return
        }

        const style = STYLE_MARKS[name]
        if (style) {
          add(style.mark, node.from, node.to)
          if (!revealed(node)) hideChildren(node, style.child)
          return
        }

        switch (name) {
          // The YAML inside is a mounted tree; style the whole block from its outer node.
          case 'Frontmatter': {
            // The closing `---` includes its line break, so the node ends at the start of the body's first line.
            const end = doc.sliceString(node.to - 1, node.to) === '\n' ? node.to - 1 : node.to
            eachLine(node.from, end, from, to, (_, pos) => add(frontmatterLine, pos))
            return false
          }

          case 'InlineCode':
            add(inlineCode, node.from, node.to)
            if (!revealed(node)) hideChildren(node, 'CodeMark')
            return false

          case 'Link': {
            const marks = node.getChildren('LinkMark')
            if (marks.length < 2 || doc.sliceString(marks[0].from, marks[0].to) !== '[') return
            const [open, close] = marks
            if (open.to < close.from) add(link, open.to, close.from)
            if (!revealed(node)) {
              hide(node.from, open.to)
              hide(close.from, node.to)
            }
            return
          }

          case 'Autolink':
            add(link, node.from, node.to)
            return false

          case 'URL':
            // Bare URLs only; a Link's or Image's destination is not a link of its own.
            if (node.parent?.name !== 'Link' && node.parent?.name !== 'Image') add(link, node.from, node.to)
            return

          case 'Blockquote': {
            const firstLine = doc.lineAt(node.from)
            const alert = ALERT_LINE.exec(firstLine.text)
            if (alert) {
              const type = alert[1].toLowerCase() as AlertType
              nodeLines(node, from, to, (_, pos) => add(alertLines[type], pos))
              if (!revealed(node)) {
                const start = firstLine.text.indexOf('[!')
                const end = firstLine.text.indexOf(']', start) + 1
                add(alertTitles[type], firstLine.from + start, firstLine.from + end)
              }
              return
            }
            nodeLines(node, from, to, (_, pos) => add(quoteLine, pos))
            return
          }

          case 'QuoteMark': {
            // Continuation-line marks sit inside the quoted paragraph; the construct is the Blockquote.
            let quote = node.parent
            while (quote && quote.name !== 'Blockquote') quote = quote.parent
            if (quote && !revealed(quote)) hideWithSpace(node)
            return
          }

          case 'ListMark': {
            if (node.nextSibling?.name === 'Task') {
              // The checkbox stands alone: no bullet or number before it.
              if (!revealed(node)) hideWithSpace(node)
              return
            }
            const list = node.parent?.parent?.name
            if (list === 'BulletList' && !revealed(node)) add(bullet, node.from, node.to)
            else if (list === 'OrderedList') add(ordinal, node.from, node.to)
            return
          }

          case 'TaskMarker':
            if (node.parent && !revealed(node.parent)) {
              const checked = /[xX]/.test(doc.sliceString(node.from + 1, node.from + 2))
              add(Decoration.replace({ widget: new CheckboxWidget(checked) }), node.from, node.to)
            }
            return

          case 'HorizontalRule':
            if (!revealed(node)) {
              add(hrLine, doc.lineAt(node.from).from)
              hide(node.from, node.to)
            }
            return

          case 'Paragraph': {
            const image = imageParagraphImage(state, node)
            if (image && !revealed(node)) add(imageSource, node.from, node.to)
            return
          }

          case 'FencedCode': {
            const first = doc.lineAt(node.from).number
            const last = doc.lineAt(node.to).number
            nodeLines(node, from, to, (line, pos) =>
              add(first === last ? fenceOnly : line === first ? fenceFirst : line === last ? fenceLast : fenceLine, pos)
            )
            for (let child = node.firstChild; child; child = child.nextSibling) {
              if (child.name === 'CodeMark' || child.name === 'CodeInfo') add(fenceMark, child.from, child.to)
            }
            return false
          }

          case 'HTMLBlock':
          case 'CommentBlock':
            nodeLines(node, from, to, (_, pos) => add(htmlLine, pos))
            return false
        }
      }
    })
  }

  return { decorations: Decoration.set(ranges, true), atomic: Decoration.set(atomic, true) }
}

/** The link target at a syntax node: a Link's URL or label, an Autolink's URL, or a bare URL. */
export function linkTarget(state: EditorState, start: SyntaxNode | null): string | null {
  for (let node = start; node; node = node.parent) {
    if (node.name === 'Link') {
      const target = node.getChild('URL') ?? node.getChild('LinkLabel')
      return target ? state.sliceDoc(target.from, target.to) : null
    }
    if (node.name === 'Autolink') {
      const url = node.getChild('URL')
      return url ? state.sliceDoc(url.from, url.to) : null
    }
    if (node.name === 'URL' && node.parent?.name !== 'Link' && node.parent?.name !== 'Image') {
      const url = state.sliceDoc(node.from, node.to)
      // GFM autolinks `www.` addresses without a scheme.
      return /^www\./i.test(url) ? `https://${url}` : url
    }
  }
  return null
}

/** Ctrl/Cmd+click target under the pointer. */
function linkUrlAt(view: EditorView, event: MouseEvent): string | null {
  if (!(event.target instanceof Element) || !event.target.closest('.cm-md-link')) return null
  const pos = view.posAtCoords({ x: event.clientX, y: event.clientY })
  if (pos == null) return null
  return linkTarget(view.state, syntaxTree(view.state).resolveInner(pos, 1))
}

class LivePreview {
  decorations: DecorationSet
  atomic: DecorationSet
  /** Reveal state captured at mousedown; held until the button is released so text does not shift under a drag. */
  frozen: RevealLines | null = null
  /** Composition mapped decorations instead of rebuilding; rebuild on the first update after it ends. */
  stale = false

  constructor(readonly view: EditorView) {
    const built = build(view, revealLines(view.state, view.hasFocus))
    this.decorations = built.decorations
    this.atomic = built.atomic
    document.addEventListener('mouseup', this.release)
    document.addEventListener('pointerup', this.release)
  }

  update(update: ViewUpdate) {
    if (update.view.composing) {
      this.decorations = this.decorations.map(update.changes)
      this.atomic = this.atomic.map(update.changes)
      this.stale = true
      return
    }
    if (
      this.stale ||
      update.docChanged ||
      update.viewportChanged ||
      update.selectionSet ||
      // Nothing is revealed without focus.
      update.focusChanged ||
      update.startState.readOnly !== update.state.readOnly ||
      syntaxTree(update.startState) !== syntaxTree(update.state) ||
      update.transactions.some((tr) => tr.effects.some((effect) => effect.is(pointerReleased)))
    ) {
      this.stale = false
      const built = build(update.view, this.frozen ?? revealLines(update.state, update.view.hasFocus))
      this.decorations = built.decorations
      this.atomic = built.atomic
    }
  }

  release = () => {
    if (!this.frozen) return
    this.frozen = null
    this.view.dispatch({ effects: pointerReleased.of(null) })
  }

  destroy() {
    document.removeEventListener('mouseup', this.release)
    document.removeEventListener('pointerup', this.release)
  }
}

const livePreviewPlugin = ViewPlugin.fromClass(LivePreview, {
  decorations: (plugin) => plugin.decorations,
  provide: (plugin) => EditorView.atomicRanges.of((view) => view.plugin(plugin)?.atomic ?? Decoration.none),
  eventHandlers: {
    // Plugin handlers run before CodeMirror's own mousedown handling, so the reveal state is captured
    // before the click moves the selection.
    mousedown(event, view) {
      if (event.ctrlKey || event.metaKey) {
        const url = linkUrlAt(view, event)
        if (url != null) {
          openMarkdownHref(view, url)
          event.preventDefault()
          return true
        }
      }
      this.frozen = revealLines(view.state, view.hasFocus)
      return false
    }
  }
})

// The preview's alert colours (markdown.css).
const ALERT_COLORS: Record<AlertType, string> = {
  note: 'var(--color-accent)',
  important: 'var(--color-pink)',
  warning: 'var(--color-warning)',
  tip: 'var(--color-success)',
  caution: 'var(--color-danger)'
}

const livePreviewTheme = EditorView.baseTheme({
  '.cm-md-h1, .cm-md-h2, .cm-md-h3, .cm-md-h4, .cm-md-h5, .cm-md-h6': {
    fontWeight: '700',
    color: 'var(--color-bright)'
  },
  '.cm-md-h1': { fontSize: '1.7em' },
  '.cm-md-h2': { fontSize: '1.45em' },
  '.cm-md-h3': { fontSize: '1.25em' },
  '.cm-md-h4': { fontSize: '1.1em' },
  '.cm-md-h5, .cm-md-h6': { fontSize: '1em' },
  '.cm-md-strong': { fontWeight: '700' },
  '.cm-md-em': { fontStyle: 'italic' },
  '.cm-md-strike': { textDecoration: 'line-through' },
  '.cm-md-code': {
    fontFamily: 'var(--font-mono)',
    backgroundColor: 'var(--color-surface)',
    borderRadius: '3px',
    padding: '0 3px'
  },
  // Descendants too: a bare URL's highlight span would otherwise keep its own colour.
  '.cm-md-link, .cm-md-link *': { color: 'var(--color-accent)', textDecoration: 'underline' },
  '.cm-md-quote': {
    borderLeft: '2px solid var(--color-edge-strong)',
    paddingLeft: '12px',
    color: 'var(--color-muted)'
  },
  '.cm-md-alert': { borderLeft: '0.25em solid var(--cm-md-alert-color)', paddingLeft: '12px' },
  '.cm-md-alert-title': { color: 'var(--cm-md-alert-color)', fontWeight: '600' },
  ...Object.fromEntries(
    ALERT_TYPES.map((type) => [`.cm-md-alert-${type}`, { '--cm-md-alert-color': ALERT_COLORS[type] }])
  ),
  '.cm-md-bullet': { color: 'var(--color-muted)' },
  '.cm-md-ordinal': { color: 'var(--color-muted)' },
  '.cm-md-task': { accentColor: 'var(--color-accent)', margin: '0 2px', verticalAlign: 'middle', cursor: 'pointer' },
  '.cm-md-task:disabled': { cursor: 'default' },
  '.cm-md-hr': {
    background: 'linear-gradient(var(--color-edge), var(--color-edge)) center / 100% 1px no-repeat'
  },
  '.cm-md-fence': { backgroundColor: 'var(--color-surface)', fontFamily: 'var(--font-mono)' },
  '.cm-md-fence-first': { borderTopLeftRadius: '4px', borderTopRightRadius: '4px' },
  '.cm-md-fence-last': { borderBottomLeftRadius: '4px', borderBottomRightRadius: '4px' },
  '.cm-md-fence-mark': { color: 'var(--color-subtle)' },
  '.cm-md-frontmatter': { fontFamily: 'var(--font-mono)', backgroundColor: 'var(--color-surface)' },
  '.cm-md-html': { color: 'var(--color-subtle)' },
  // Descendants too: syntax-highlight spans inside would otherwise keep their own colours.
  '.cm-md-image-source, .cm-md-image-source *': { color: 'var(--color-subtle)' }
})

export const livePreview = [livePreviewPlugin, livePreviewTheme]
