// How Markdown files open: Writing or Source, and the Writing width. Remembered per machine.
import type { MarkdownWidth } from '$lib/features/editor/renderers/codemirror/markdown/view'

export type MarkdownSurfaceMode = 'writing' | 'source'

const STORAGE_KEY = 'axome:markdown-editor:v1'
const MODES: readonly MarkdownSurfaceMode[] = ['writing', 'source']
const WIDTHS: readonly MarkdownWidth[] = ['narrow', 'wide', 'full']

interface Prefs {
  mode: MarkdownSurfaceMode
  /** `.mdx` keeps its own mode; JSX reads poorly as prose. */
  mdxMode: MarkdownSurfaceMode
  width: MarkdownWidth
}

function oneOf<T extends string>(value: unknown, options: readonly T[], fallback: T): T {
  return options.includes(value as T) ? (value as T) : fallback
}

function load(): Prefs {
  const defaults: Prefs = { mode: 'writing', mdxMode: 'source', width: 'wide' }
  try {
    const raw = globalThis.localStorage?.getItem(STORAGE_KEY)
    if (!raw) return defaults
    const stored = JSON.parse(raw) as Partial<Record<keyof Prefs, unknown>> | null
    return {
      mode: oneOf(stored?.mode, MODES, defaults.mode),
      mdxMode: oneOf(stored?.mdxMode, MODES, defaults.mdxMode),
      width: oneOf(stored?.width, WIDTHS, defaults.width)
    }
  } catch {
    // Storage is optional.
    return defaults
  }
}

const prefs = $state<Prefs>(load())

function save(): void {
  try {
    globalThis.localStorage?.setItem(STORAGE_KEY, JSON.stringify(prefs))
  } catch {
    // The editor still works without storage.
  }
}

export function getMarkdownMode(mdx: boolean): MarkdownSurfaceMode {
  return mdx ? prefs.mdxMode : prefs.mode
}

export function setMarkdownMode(mdx: boolean, mode: MarkdownSurfaceMode): void {
  if (mdx) prefs.mdxMode = mode
  else prefs.mode = mode
  save()
}

export function getMarkdownWidth(): MarkdownWidth {
  return prefs.width
}

export function setMarkdownWidth(width: MarkdownWidth): void {
  prefs.width = width
  save()
}
