// Block layer: rendered tables and images below image-only paragraphs. Block decorations must come
// from a StateField; CodeMirror rejects them from view plugins.
import { syntaxTree } from '@codemirror/language'
import { type EditorState, Prec, type Range, StateField } from '@codemirror/state'
import {
  Decoration,
  type DecorationSet,
  EditorView,
  keymap,
  ViewPlugin,
  type ViewUpdate,
  WidgetType
} from '@codemirror/view'
import type { SyntaxNode } from '@lezer/common'
import { platform } from '$lib/platform'
import { createMarkdownImageLoader, type MarkdownImageLoader } from '$lib/utils/imageLoader'
import { isLoadableImageSrc, markdownImageSrc } from '$lib/utils/mediaAssets'
import { markdownContext } from './context'
import { renderInline } from './inline'
import { openMarkdownHref } from './links'

type Align = 'left' | 'center' | 'right' | null

/** Splits a table row on unescaped pipes, dropping the optional outer pipes; `\|` becomes `|`. */
function splitRow(text: string): string[] {
  const cells: string[] = []
  let cell = ''
  for (let i = 0; i < text.length; i++) {
    const ch = text[i]
    if (ch === '\\' && text[i + 1] === '|') {
      cell += '|'
      i++
    } else if (ch === '|') {
      cells.push(cell)
      cell = ''
    } else cell += ch
  }
  cells.push(cell)
  const trimmed = text.trim()
  if (trimmed.startsWith('|')) cells.shift()
  if (trimmed.endsWith('|') && !trimmed.endsWith('\\|')) cells.pop()
  return cells.map((c) => c.trim())
}

function alignment(cell: string): Align {
  const left = cell.startsWith(':')
  const right = cell.endsWith(':')
  return left && right ? 'center' : right ? 'right' : left ? 'left' : null
}

class TableWidget extends WidgetType {
  constructor(
    readonly source: string,
    readonly header: string[],
    readonly aligns: Align[],
    readonly rows: string[][]
  ) {
    super()
  }

  eq(other: TableWidget) {
    return other.source === this.source
  }

  get estimatedHeight() {
    return (this.rows.length + 1) * 28
  }

  toDOM(view: EditorView) {
    const wrap = document.createElement('div')
    wrap.className = 'cm-md-table'
    const table = wrap.appendChild(document.createElement('table'))
    const row = (cells: string[], tag: 'th' | 'td', parent: HTMLElement) => {
      const tr = parent.appendChild(document.createElement('tr'))
      this.header.forEach((_, i) => {
        const cell = tr.appendChild(document.createElement(tag))
        renderInline(cells[i] ?? '', cell)
        if (this.aligns[i]) cell.style.textAlign = this.aligns[i]
      })
    }
    row(this.header, 'th', table.appendChild(document.createElement('thead')))
    const body = table.appendChild(document.createElement('tbody'))
    for (const cells of this.rows) row(cells, 'td', body)
    wrap.addEventListener('mousedown', (event) => {
      event.preventDefault()
      const link =
        event.ctrlKey || event.metaKey
          ? (event.target as Element | null)?.closest<HTMLElement>('[data-href]')?.dataset.href
          : undefined
      if (link != null) {
        openMarkdownHref(view, link)
        return
      }
      // Clicking puts the cursor at the table start, which reveals the source.
      view.dispatch({ selection: { anchor: view.posAtDOM(wrap) } })
      view.focus()
    })
    return wrap
  }

  ignoreEvent() {
    return true
  }
}

function tableWidget(state: EditorState, node: SyntaxNode): TableWidget {
  let header: string[] = []
  let aligns: Align[] = []
  const rows: string[][] = []
  for (let child = node.firstChild; child; child = child.nextSibling) {
    const cells = splitRow(state.sliceDoc(child.from, child.to))
    if (child.name === 'TableHeader') header = cells
    else if (child.name === 'TableDelimiter') aligns = cells.map(alignment)
    else if (child.name === 'TableRow') rows.push(cells)
  }
  return new TableWidget(state.sliceDoc(node.from, node.to), header, aligns, rows)
}

/** One image loader per view; images no longer shown are released after each rebuild. */
class ImageLoading {
  loader: MarkdownImageLoader
  /** Resolved asset path of each shown href, filled as widgets load. */
  paths = new Map<string, string>()

  constructor(readonly view: EditorView) {
    const folder = view.state.facet(markdownContext).markdownFolder
    this.loader = createMarkdownImageLoader((path, signal) => platform.assets.load(folder, path, signal))
  }

  async resolve(href: string): Promise<string | null> {
    if (!isLoadableImageSrc(href)) return null
    const context = this.view.state.facet(markdownContext)
    const image = await markdownImageSrc(href, context.markdownFolder, context.markdownFile, (path) => {
      this.paths.set(href, path)
      return this.loader.load(path)
    })
    return image.url
  }

  update(update: ViewUpdate) {
    const blocks = update.state.field(blocksField)
    if (blocks === update.startState.field(blocksField)) return
    for (const href of this.paths.keys()) if (!blocks.images.has(href)) this.paths.delete(href)
    this.loader.prune(new Set(this.paths.values()))
  }

  destroy() {
    this.loader.dispose()
  }
}

const imageLoading = ViewPlugin.fromClass(ImageLoading)

class ImageWidget extends WidgetType {
  constructor(
    readonly href: string,
    readonly alt: string
  ) {
    super()
  }

  eq(other: ImageWidget) {
    return other.href === this.href && other.alt === this.alt
  }

  toDOM(view: EditorView) {
    const wrap = document.createElement('div')
    wrap.className = 'cm-md-image'
    const unavailable = () => {
      const missing = document.createElement('span')
      missing.className = 'cm-md-image-missing'
      missing.textContent = `Local image unavailable${this.alt ? `: ${this.alt}` : ''}`
      wrap.replaceChildren(missing)
      view.requestMeasure()
    }
    // While loading, the widget reserves no height.
    view
      .plugin(imageLoading)
      ?.resolve(this.href)
      .then((url) => {
        if (!url) return unavailable()
        const img = document.createElement('img')
        img.alt = this.alt
        img.addEventListener('load', () => view.requestMeasure())
        img.addEventListener('error', unavailable)
        img.src = url
        wrap.replaceChildren(img)
      }, unavailable)
    return wrap
  }
}

/** The single Image of a paragraph that contains nothing else, or null. */
export function imageParagraphImage(state: EditorState, paragraph: SyntaxNode): SyntaxNode | null {
  const image = paragraph.firstChild
  if (!image || image.name !== 'Image' || image.nextSibling) return null
  const outside = state.sliceDoc(paragraph.from, image.from) + state.sliceDoc(image.to, paragraph.to)
  return outside.trim() ? null : image
}

function imageWidget(state: EditorState, image: SyntaxNode): ImageWidget | null {
  const urlNode = image.getChild('URL')
  if (!urlNode) return null
  const href = state.sliceDoc(urlNode.from, urlNode.to).replace(/^<|>$/g, '')
  const marks = image.getChildren('LinkMark')
  const alt = marks.length >= 2 ? state.sliceDoc(marks[0].to, marks[1].from) : ''
  return new ImageWidget(href, alt)
}

interface Blocks {
  decorations: DecorationSet
  /** Only the rendered table replacements. */
  tables: DecorationSet
  /** Hrefs of the rendered images. */
  images: ReadonlySet<string>
  /** A table is showing its source because the selection touches it. */
  revealed: boolean
}

/** Only these hold block children; everything else is skipped so the walk costs one step per block. */
const CONTAINERS = new Set(['Document', 'BulletList', 'OrderedList', 'ListItem', 'Blockquote'])

// ponytail: walks every block of the parsed tree on each doc/tree change, and on every selection move
// while a table is revealed. Upgrade path: rebuild only the top-level blocks an edit touched.
function build(state: EditorState): Blocks {
  const decorations: Range<Decoration>[] = []
  const tables: Range<Decoration>[] = []
  const images = new Set<string>()
  let revealed = false
  const { doc, selection } = state
  syntaxTree(state).iterate({
    enter: (ref) => {
      if (ref.name === 'Table') {
        const from = doc.lineAt(ref.from).from
        const to = doc.lineAt(ref.to).to
        if (selection.ranges.some((r) => r.from <= to && r.to >= from)) {
          revealed = true
          return false
        }
        const replace = Decoration.replace({ widget: tableWidget(state, ref.node), block: true }).range(from, to)
        decorations.push(replace)
        tables.push(replace)
        return false
      }
      if (ref.name === 'Paragraph') {
        const image = imageParagraphImage(state, ref.node)
        const widget = image && imageWidget(state, image)
        if (image && widget) {
          images.add(widget.href)
          const at = doc.lineAt(image.to).to
          decorations.push(Decoration.widget({ widget, block: true, side: 1 }).range(at))
        }
        return false
      }
      if (!CONTAINERS.has(ref.name)) return false
    }
  })
  return { decorations: Decoration.set(decorations, true), tables: Decoration.set(tables, true), images, revealed }
}

function touchesTable(state: EditorState, tables: DecorationSet): boolean {
  let touched = false
  for (const range of state.selection.ranges) {
    tables.between(range.from, range.to, () => {
      touched = true
      return false
    })
    if (touched) break
  }
  return touched
}

const blocksField = StateField.define<Blocks>({
  create: build,
  update(value, tr) {
    if (tr.docChanged || syntaxTree(tr.startState) !== syntaxTree(tr.state)) return build(tr.state)
    if (tr.selection && (value.revealed || touchesTable(tr.state, value.tables))) return build(tr.state)
    return value
  },
  provide: (field) => EditorView.decorations.from(field, (value) => value.decorations)
})

/**
 * Vertical cursor motion cannot land inside a replaced block, so ArrowDown/ArrowUp step into a rendered
 * table's first/last source line explicitly; the selection then touches the table and reveals it.
 */
function enterTable(view: EditorView, forward: boolean): boolean {
  const { state } = view
  const main = state.selection.main
  if (!main.empty) return false
  const line = state.doc.lineAt(main.head)
  // Still inside a wrapped line: let the default motion handle it.
  const moved = view.moveVertically(main, forward).head
  if (moved !== main.head && moved >= line.from && moved <= line.to) return false
  const edge = forward ? line.to + 1 : line.from - 1
  if (edge < 0 || edge > state.doc.length) return false
  let target = -1
  state.field(blocksField).tables.between(edge, edge, (from, to) => {
    if (forward ? from === edge : to === edge) target = forward ? from : state.doc.lineAt(to).from
  })
  if (target < 0) return false
  view.dispatch({ selection: { anchor: target }, scrollIntoView: true, userEvent: 'select' })
  return true
}

const tableKeys = Prec.high(
  keymap.of([
    { key: 'ArrowDown', run: (view) => enterTable(view, true) },
    { key: 'ArrowUp', run: (view) => enterTable(view, false) }
  ])
)

const blocksTheme = EditorView.baseTheme({
  '.cm-md-table': { padding: '6px 0', overflowX: 'auto', cursor: 'pointer' },
  '.cm-md-table table': { borderCollapse: 'collapse' },
  '.cm-md-table th, .cm-md-table td': { border: '1px solid var(--color-edge)', padding: '4px 10px' },
  '.cm-md-table th': { color: 'var(--color-bright)', backgroundColor: 'var(--color-surface)', fontWeight: '700' },
  '.cm-md-image': { padding: '6px 0' },
  '.cm-md-image:empty': { padding: '0' },
  '.cm-md-image img': { display: 'block', maxWidth: '100%', maxHeight: '480px' },
  '.cm-md-image-missing': { color: 'var(--color-muted)' }
})

export const blocks = [blocksField, imageLoading, tableKeys, blocksTheme]
