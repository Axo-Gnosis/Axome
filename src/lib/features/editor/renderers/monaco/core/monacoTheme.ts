// Axome Monaco theme — derived dynamically from the active 3-color theme.
//
// `AXOME_SHIKI_THEME` keeps distinct static placeholder colors so `shikiToMonaco`
// maps every TextMate scope uniquely to a Monaco rule name; Monaco then renders
// each scope using the live colors registered via `registerAxomeTheme` / `applyMonacoTheme`.

import type * as Monaco from 'monaco-editor'
import type { ThemeRegistration } from 'shiki'
import { hexWithAlphaHex } from '$lib/features/theme/color'
import { deriveTheme, type DerivedTheme } from '$lib/features/theme/derive'
import { defaultPresetForPolarity } from '$lib/features/theme/presets'
import { AXOME_THEME_NAME } from '$lib/utils/syntaxHighlight'

type SyntaxRole =
  | 'comment'
  | 'keyword'
  | 'string'
  | 'stringExpression'
  | 'constant'
  | 'function'
  | 'type'
  | 'foreground'
  | 'parameter'
  | 'punctuation'
  | 'tag'
  | 'bright'
  | 'link'

interface TokenMapping {
  scopes: string[]
  monarchExtras?: string[]
  role?: SyntaxRole
  fontStyle?: string
  /** Distinct hex (no `#`) used only by `shikiToMonaco`'s scope reverse-map. */
  shikiKey?: string
}

const TOKEN_PALETTE: TokenMapping[] = [
  {
    scopes: ['comment', 'punctuation.definition.comment'],
    role: 'comment',
    fontStyle: 'italic',
    shikiKey: '6e6864'
  },
  {
    scopes: ['keyword', 'keyword.control', 'keyword.other', 'storage', 'storage.type', 'storage.modifier'],
    role: 'keyword',
    shikiKey: 'd6acff'
  },
  {
    scopes: ['string', 'string.quoted', 'string.template', 'string.interpolated'],
    role: 'string',
    shikiKey: '98ff7f'
  },
  {
    scopes: ['string.regexp', 'constant.character.escape'],
    monarchExtras: ['string.escape', 'regexp'],
    role: 'stringExpression',
    shikiKey: 'b7ffa5'
  },
  {
    scopes: ['constant.numeric', 'constant.language', 'constant.other', 'support.constant'],
    monarchExtras: ['number', 'constant'],
    role: 'constant',
    shikiKey: 'ffae57'
  },
  {
    scopes: ['entity.name.function', 'support.function', 'meta.function-call'],
    role: 'function',
    shikiKey: '7fbaff'
  },
  {
    scopes: ['entity.name.type', 'support.type', 'entity.name.class', 'support.class', 'entity.other.inherited-class'],
    monarchExtras: ['type', 'type.identifier'],
    role: 'type',
    shikiKey: 'ffc0ad'
  },
  {
    scopes: ['variable', 'variable.other'],
    role: 'foreground',
    shikiKey: 'e2e2e2'
  },
  {
    scopes: ['variable.parameter', 'meta.parameter'],
    monarchExtras: ['parameter'],
    role: 'parameter',
    shikiKey: 'ffddd3'
  },
  {
    scopes: ['punctuation', 'meta.brace', 'keyword.operator', 'keyword.operator.assignment'],
    monarchExtras: ['delimiter', 'delimiter.bracket', 'operator'],
    role: 'punctuation',
    shikiKey: 'a59c99'
  },
  {
    scopes: ['entity.name.tag'],
    monarchExtras: ['tag'],
    role: 'tag',
    shikiKey: 'ff7672'
  },
  {
    scopes: ['entity.other.attribute-name'],
    monarchExtras: ['tag.attribute.name', 'attribute.name'],
    role: 'constant',
    shikiKey: 'ffae58'
  },
  {
    scopes: [],
    monarchExtras: ['attribute.value'],
    role: 'string'
  },
  {
    scopes: ['markup.heading'],
    role: 'bright',
    fontStyle: 'bold',
    shikiKey: 'fff3ef'
  },
  {
    scopes: ['markup.bold'],
    role: 'foreground',
    fontStyle: 'bold',
    shikiKey: 'e2e2e1'
  },
  {
    scopes: ['markup.italic'],
    role: 'foreground',
    fontStyle: 'italic',
    shikiKey: 'e2e2e0'
  },
  {
    scopes: ['markup.underline.link', 'string.other.link'],
    role: 'link',
    shikiKey: '9effef'
  },
  {
    scopes: ['support.type.property-name.json', 'support.type.property-name'],
    monarchExtras: ['string.key.json'],
    role: 'function',
    shikiKey: '7fbafe'
  },
  { scopes: [], monarchExtras: ['string.value.json'], role: 'string' },
  {
    scopes: ['support.type.property-name.css', 'support.type.vendored.property-name'],
    monarchExtras: ['attribute.name.css'],
    role: 'function',
    shikiKey: '7fbafd'
  },
  {
    scopes: ['constant.numeric.css', 'keyword.other.unit'],
    monarchExtras: ['attribute.value.number.css', 'attribute.value.unit.css'],
    role: 'constant',
    shikiKey: 'ffae56'
  },
  { scopes: [], monarchExtras: ['attribute.value.css'], role: 'string' }
]

const stripHash = (hex: string) => (hex.startsWith('#') ? hex.slice(1) : hex)

function resolveRole(theme: DerivedTheme, role: SyntaxRole): string {
  if (role === 'bright') return stripHash(theme.palette.bright)
  return stripHash(theme.syntax[role])
}

function buildMonacoRules(theme: DerivedTheme): Monaco.editor.ITokenThemeRule[] {
  const rules: Monaco.editor.ITokenThemeRule[] = [
    { token: '', foreground: stripHash(theme.palette.fg), background: stripHash(theme.palette.ground) }
  ]
  for (const mapping of TOKEN_PALETTE) {
    const foreground = mapping.role ? resolveRole(theme, mapping.role) : undefined
    const tokens = [...mapping.scopes, ...(mapping.monarchExtras ?? [])]
    for (const token of tokens) {
      rules.push({
        token,
        ...(foreground ? { foreground } : {}),
        ...(mapping.fontStyle ? { fontStyle: mapping.fontStyle } : {})
      })
    }
  }
  return rules
}

function buildEditorColors(theme: DerivedTheme): Record<string, string> {
  const { palette, polarity } = theme
  const isDark = polarity === 'dark'
  const lineAlpha = isDark ? 0.08 : 0.13
  const gutterAlpha = isDark ? 0.12 : 0.18
  const inlineAlpha = isDark ? 0.22 : 0.28

  return {
    foreground: palette.fg,
    'icon.foreground': palette.muted,
    focusBorder: hexWithAlphaHex(palette.accent, 0.4),

    'editor.background': palette.ground,
    'editor.foreground': palette.fg,
    'editor.lineHighlightBackground': hexWithAlphaHex(palette.surface, isDark ? 0.65 : 0.55),
    'editor.selectionBackground': hexWithAlphaHex(palette.accent, isDark ? 0.28 : 0.22),
    'editor.inactiveSelectionBackground': hexWithAlphaHex(palette.accent, isDark ? 0.16 : 0.13),
    'editor.selectionHighlightBackground': hexWithAlphaHex(palette.accent, isDark ? 0.14 : 0.11),
    'editorCursor.foreground': palette.accent,
    'editorWhitespace.foreground': hexWithAlphaHex(palette.subtle, 0.45),
    'editorGhostText.foreground': palette.subtle,
    'editor.placeholder.foreground': palette.subtle,
    'editorCodeLens.foreground': palette.muted,

    'editorLineNumber.foreground': palette.subtle,
    'editorLineNumber.activeForeground': palette.muted,
    'editorGutter.background': palette.ground,

    'editorIndentGuide.background1': hexWithAlphaHex(palette.edge, 0.45),
    'editorIndentGuide.activeBackground1': hexWithAlphaHex(palette.edgeStrong, 0.8),

    'editorBracketMatch.background': hexWithAlphaHex(palette.accent, 0.16),
    'editorBracketMatch.border': hexWithAlphaHex(palette.accent, 0.48),

    'editorError.foreground': palette.danger,
    'editorWarning.foreground': palette.warning,
    'editorInfo.foreground': palette.info,

    // Floating widgets, suggest list, hover, menus, inputs
    'editorWidget.background': palette.raised,
    'editorWidget.foreground': palette.fg,
    'editorWidget.border': palette.edge,
    'editorSuggestWidget.background': palette.raised,
    'editorSuggestWidget.foreground': palette.fg,
    'editorSuggestWidget.border': palette.edge,
    'editorSuggestWidget.selectedBackground': palette.surface,
    'editorSuggestWidget.selectedForeground': palette.bright,
    'editorSuggestWidget.highlightForeground': palette.accent,
    'editorSuggestWidget.focusHighlightForeground': palette.accent,
    'editorHoverWidget.background': palette.raised,
    'editorHoverWidget.foreground': palette.fg,
    'editorHoverWidget.border': palette.edge,

    'list.activeSelectionBackground': palette.surface,
    'list.activeSelectionForeground': palette.bright,
    'list.inactiveSelectionBackground': palette.surface,
    'list.inactiveSelectionForeground': palette.fg,
    'list.hoverBackground': hexWithAlphaHex(palette.surface, 0.7),
    'list.hoverForeground': palette.bright,
    'list.highlightForeground': palette.accent,

    'menu.background': palette.raised,
    'menu.foreground': palette.fg,
    'menu.border': palette.edge,
    'menu.separatorBackground': palette.edge,
    'menu.selectionBackground': palette.surface,
    'menu.selectionForeground': palette.bright,

    'input.background': palette.surface,
    'input.foreground': palette.fg,
    'input.border': palette.edge,
    'input.placeholderForeground': palette.subtle,
    'inputOption.activeBorder': palette.accent,
    'inputOption.activeBackground': hexWithAlphaHex(palette.accent, 0.16),
    'inputOption.activeForeground': palette.bright,
    'inputValidation.errorBackground': palette.surface,
    'inputValidation.errorBorder': palette.danger,
    'inputValidation.errorForeground': palette.dangerBright,

    'toolbar.hoverBackground': palette.surface,
    'toolbar.activeBackground': palette.edge,

    // Peek view (LSP references / definitions)
    'peekView.border': palette.accent,
    'peekViewTitle.background': palette.surface,
    'peekViewTitleLabel.foreground': palette.bright,
    'peekViewTitleDescription.foreground': palette.muted,
    'peekViewEditor.background': palette.ground,
    'peekViewEditorGutter.background': palette.ground,
    'peekViewEditor.matchHighlightBackground': hexWithAlphaHex(palette.accent, 0.25),
    'peekViewResult.background': palette.surface,
    'peekViewResult.fileForeground': palette.bright,
    'peekViewResult.lineForeground': palette.fg,
    'peekViewResult.selectionBackground': palette.raised,
    'peekViewResult.selectionForeground': palette.bright,
    'peekViewResult.matchHighlightBackground': hexWithAlphaHex(palette.accent, 0.25),

    'editor.findMatchBackground': hexWithAlphaHex(palette.accent, 0.3),
    'editor.findMatchHighlightBackground': hexWithAlphaHex(palette.accent, 0.15),

    'scrollbar.shadow': '#00000000',
    'scrollbarSlider.background': hexWithAlphaHex(palette.edge, 0.6),
    'scrollbarSlider.hoverBackground': hexWithAlphaHex(palette.edgeStrong, 0.7),
    'scrollbarSlider.activeBackground': hexWithAlphaHex(palette.edgeStrong, 0.85),

    'minimap.background': palette.ground,
    'editorOverviewRuler.border': '#00000000',

    // Diff editor
    'diffEditor.insertedLineBackground': hexWithAlphaHex(palette.success, lineAlpha),
    'diffEditor.removedLineBackground': hexWithAlphaHex(palette.danger, lineAlpha),
    'diffEditor.insertedTextBackground': hexWithAlphaHex(palette.success, inlineAlpha),
    'diffEditor.removedTextBackground': hexWithAlphaHex(palette.danger, inlineAlpha),
    'diffEditor.insertedTextBorder': '#00000000',
    'diffEditor.removedTextBorder': '#00000000',
    'diffEditorGutter.insertedLineBackground': hexWithAlphaHex(palette.success, gutterAlpha),
    'diffEditorGutter.removedLineBackground': hexWithAlphaHex(palette.danger, gutterAlpha),
    'diffEditorOverview.insertedForeground': hexWithAlphaHex(palette.success, 0.55),
    'diffEditorOverview.removedForeground': hexWithAlphaHex(palette.danger, 0.55),
    'diffEditor.border': palette.edge,
    'diffEditor.diagonalFill': hexWithAlphaHex(palette.edge, 0.45),
    'diffEditor.unchangedRegionBackground': palette.surface,
    'diffEditor.unchangedRegionForeground': palette.muted,
    'diffEditor.unchangedCodeBackground': '#00000000'
  }
}

function buildMonacoThemeData(theme: DerivedTheme): Monaco.editor.IStandaloneThemeData {
  return {
    base: theme.polarity === 'light' ? 'vs' : 'vs-dark',
    inherit: false,
    rules: buildMonacoRules(theme),
    colors: buildEditorColors(theme)
  }
}

let activeTheme: DerivedTheme | null = null
let loadedMonaco: typeof Monaco | null = null

/** Static scope-keyed Shiki registration for `shikiToMonaco` (Monaco owns the live rendered colors). */
export const AXOME_SHIKI_THEME: ThemeRegistration = {
  name: AXOME_THEME_NAME,
  type: 'dark',
  colors: { 'editor.foreground': '#e2e2e2' },
  tokenColors: TOKEN_PALETTE.filter((m) => m.scopes.length > 0).map((m) => ({
    scope: m.scopes,
    settings: {
      ...(m.shikiKey ? { foreground: `#${m.shikiKey}` } : {}),
      ...(m.fontStyle ? { fontStyle: m.fontStyle } : {})
    }
  }))
}

/** Register the live Axome theme with Monaco (called on Monaco boot and after `shikiToMonaco`). */
export function registerAxomeTheme(monaco: typeof Monaco, theme?: DerivedTheme) {
  loadedMonaco = monaco
  const resolved = theme ?? (activeTheme ??= deriveTheme(defaultPresetForPolarity('dark'), 'dark'))
  activeTheme = resolved
  monaco.editor.defineTheme(AXOME_THEME_NAME, buildMonacoThemeData(resolved))
}

/** Repaint all mounted Monaco editors immediately when the theme changes. */
export function applyMonacoTheme(theme: DerivedTheme) {
  activeTheme = theme
  if (!loadedMonaco) return
  // `defineTheme` immediately refreshes the currently active `'axome'` theme in Monaco's
  // StandaloneThemeService without re-invoking `shikiToMonaco`'s wrapped `setTheme`.
  loadedMonaco.editor.defineTheme(AXOME_THEME_NAME, buildMonacoThemeData(theme))
}
