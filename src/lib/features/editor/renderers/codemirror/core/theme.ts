// Axome styling for CodeMirror editors. Colours are CSS variables from app.css.
import { HighlightStyle } from '@codemirror/language'
import type { Extension } from '@codemirror/state'
import { EditorView } from '@codemirror/view'
import { tags as t } from '@lezer/highlight'

const BASE_SPEC = {
  '&': {
    height: '100%',
    backgroundColor: 'var(--color-ground)',
    color: 'var(--color-fg)',
    fontSize: 'var(--text-base)'
  },
  '&.cm-focused': { outline: 'none' },
  '.cm-content': { caretColor: 'var(--color-accent)', paddingBlock: '16px' },
  '.cm-cursor, .cm-dropCursor': { borderLeftColor: 'var(--color-accent)' },
  '&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection':
    { backgroundColor: 'var(--color-selection)' },
  '.cm-searchMatch': { backgroundColor: 'var(--color-accent-bg)', outline: '1px solid var(--color-edge-strong)' },
  '.cm-searchMatch.cm-searchMatch-selected': { backgroundColor: 'var(--color-selection)' },
  '.cm-tooltip': {
    backgroundColor: 'var(--color-raised)',
    border: '1px solid var(--color-edge)',
    borderRadius: '8px',
    boxShadow: 'var(--shadow-popover)',
    color: 'var(--color-fg)',
    fontSize: 'var(--text-sm)'
  },
  '.cm-tooltip-autocomplete > ul > li[aria-selected]': {
    backgroundColor: 'var(--color-surface)',
    color: 'var(--color-bright)'
  },
  '.cm-lintRange-error': {
    backgroundImage: 'none',
    textDecoration: 'underline wavy var(--color-danger)',
    textUnderlineOffset: '3px'
  },
  '.cm-lintRange-warning': {
    backgroundImage: 'none',
    textDecoration: 'underline wavy var(--color-warning)',
    textUnderlineOffset: '3px'
  },
  // Find and Go to Line float over the text, anchored top right.
  '.cm-panels.cm-panels-top': {
    position: 'absolute',
    top: '0',
    right: '18px',
    left: 'auto',
    zIndex: '5',
    background: 'var(--color-raised)',
    border: '1px solid var(--color-edge)',
    borderTop: 'none',
    borderRadius: '0 0 8px 8px',
    boxShadow: 'var(--shadow-popover)',
    color: 'var(--color-fg)',
    maxWidth: 'calc(100% - 36px)',
    overflow: 'hidden'
  }
}

export const baseTheme = EditorView.theme(BASE_SPEC)

export function polarityTheme(polarity: 'light' | 'dark'): Extension {
  return EditorView.darkTheme.of(polarity === 'dark')
}

// Colours the Markdown syntax Writing reveals around the cursor.
export const revealedSyntax = HighlightStyle.define([
  { tag: t.heading, color: 'var(--color-bright)', fontWeight: '700' },
  { tag: t.strong, fontWeight: '700' },
  { tag: t.emphasis, fontStyle: 'italic' },
  { tag: t.strikethrough, textDecoration: 'line-through' },
  { tag: t.link, color: 'var(--color-accent)' },
  { tag: t.url, color: 'var(--color-subtle)' },
  { tag: t.monospace, fontFamily: 'var(--font-mono)' },
  { tag: t.quote, color: 'var(--color-muted)' },
  { tag: [t.processingInstruction, t.meta, t.contentSeparator], color: 'var(--color-subtle)' },
  { tag: t.labelName, color: 'var(--color-muted)' }
])

export const writingTheme = EditorView.theme({
  '.cm-scroller': { fontFamily: 'var(--font-sans)' },
  '.cm-content': { lineHeight: '1.6' }
})

const MAX_WIDTH = { narrow: '88ch', wide: '120ch', full: 'none' } as const

export const widthTheme = Object.fromEntries(
  Object.entries(MAX_WIDTH).map(([key, maxWidth]) => [
    key,
    EditorView.theme({ '.cm-content': { maxWidth, marginInline: 'auto', paddingInline: '24px' } })
  ])
) as Record<keyof typeof MAX_WIDTH, Extension>
