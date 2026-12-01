// Shiki layer: highlights fenced code with Axome's existing Shiki setup (codeTokens).
import { syntaxTree } from '@codemirror/language'
import { MapMode, type Range, StateEffect, StateField } from '@codemirror/state'
import { Decoration, type DecorationSet, EditorView, ViewPlugin, type ViewUpdate } from '@codemirror/view'
import { codeTokens } from '$lib/utils/syntaxHighlight'

/** Token marks for one block: replaces every mark in [from, to] with `ranges`. */
const setTokens = StateEffect.define<{ from: number; to: number; ranges: Range<Decoration>[] }>()

const tokenField = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(value, tr) {
    value = value.map(tr.changes)
    for (const effect of tr.effects) {
      if (!effect.is(setTokens)) continue
      const { from, to, ranges } = effect.value
      // Drop the block's stale marks before applying the new ones.
      value = value.update({
        filter: (f, t) => t <= from || f >= to,
        filterFrom: from,
        filterTo: to,
        add: ranges,
        sort: true
      })
    }
    return value
  },
  provide: (field) => EditorView.decorations.from(field)
})

const markCache = new Map<string, Decoration>()
function colorMark(color: string): Decoration {
  let mark = markCache.get(color)
  if (!mark) markCache.set(color, (mark = Decoration.mark({ attributes: { style: `color: ${color}` } })))
  return mark
}

/** A block whose tokens were requested; `from` is the CodeText start, mapped through every change. */
interface Request {
  from: number
  code: string
  key: string
}

class FencePlugin {
  /** Requested blocks by current CodeText start; an entry with the same key means "applied or in flight". */
  requests = new Map<number, Request>()
  timer: ReturnType<typeof setTimeout> | null = null
  destroyed = false

  constructor(readonly view: EditorView) {
    this.scan()
  }

  update(update: ViewUpdate) {
    if (update.docChanged) {
      const mapped = new Map<number, Request>()
      for (const request of this.requests.values()) {
        const from = update.changes.mapPos(request.from, 1, MapMode.TrackDel)
        if (from == null) continue
        request.from = from
        mapped.set(from, request)
      }
      this.requests = mapped
      this.schedule(100)
    } else if (update.viewportChanged || syntaxTree(update.startState) !== syntaxTree(update.state)) {
      if (!this.timer) this.schedule(0)
    }
  }

  schedule(delay: number) {
    if (this.timer) clearTimeout(this.timer)
    this.timer = setTimeout(() => {
      this.timer = null
      this.scan()
    }, delay)
  }

  scan() {
    const { state } = this.view
    for (const { from, to } of this.view.visibleRanges) {
      syntaxTree(state).iterate({
        from,
        to,
        enter: (ref) => {
          if (ref.name !== 'FencedCode') return
          const info = ref.node.getChild('CodeInfo')
          const text = ref.node.getChild('CodeText')
          if (!info || !text) return false
          const language = state.sliceDoc(info.from, info.to).trim().split(/\s/)[0].toLowerCase()
          const code = state.sliceDoc(text.from, text.to)
          const key = `${language}\0${code}`
          if (this.requests.get(text.from)?.key === key) return false
          const request: Request = { from: text.from, code, key }
          this.requests.set(text.from, request)
          void codeTokens(code, language).then(
            (lines) => this.apply(request, lines),
            () => this.apply(request, null)
          )
          return false
        }
      })
    }
  }

  apply(request: Request, lines: Awaited<ReturnType<typeof codeTokens>>) {
    if (this.destroyed || this.requests.get(request.from) !== request) return
    const { from, code } = request
    // The block may have changed while Shiki worked; a later scan requests the new text.
    if (this.view.state.sliceDoc(from, from + code.length) !== code) return
    const ranges: Range<Decoration>[] = []
    for (const line of lines ?? []) {
      for (const token of line) {
        if (!token.color || !token.content) continue
        const start = from + token.offset
        ranges.push(colorMark(token.color).range(start, start + token.content.length))
      }
    }
    this.view.dispatch({ effects: setTokens.of({ from, to: from + code.length, ranges }) })
  }

  destroy() {
    this.destroyed = true
    if (this.timer) clearTimeout(this.timer)
  }
}

export const fences = [tokenField, ViewPlugin.fromClass(FencePlugin)]
