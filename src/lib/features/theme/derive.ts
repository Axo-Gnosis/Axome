import type { ITheme } from '@xterm/xterm'
import {
  contrastRatio,
  ensureContrast,
  hexToOklch,
  hexWithAlpha,
  mixHex,
  mixOklch,
  normalizeHex,
  oklchToHex,
  relativeLuminance
} from './color'
import { defaultPresetForPolarity, type ThemePolarity } from './presets'

export interface ThemeSeeds {
  background: string
  foreground: string
  accent: string
}

export interface SyntaxTokens {
  foreground: string
  background: string
  constant: string
  string: string
  comment: string
  keyword: string
  parameter: string
  function: string
  type: string
  tag: string
  stringExpression: string
  punctuation: string
  link: string
}

export interface DerivedPalette {
  ground: string
  surface: string
  raised: string
  edge: string
  edgeStrong: string
  fg: string
  muted: string
  subtle: string
  bright: string
  accent: string
  accentDim: string
  accentBright: string
  onAccent: string
  scrim: string
  danger: string
  dangerBright: string
  success: string
  successBright: string
  warning: string
  warningBright: string
  selection: string
  warm: string
  pink: string
  teal: string
  purple: string
  info: string
  dangerBg: string
  successBg: string
  warningBg: string
  infoBg: string
  tealBg: string
  purpleBg: string
  accentBg: string
}

export interface DerivedTheme {
  polarity: ThemePolarity
  palette: DerivedPalette
  syntax: SyntaxTokens
  cssVars: Record<string, string>
  xterm: ITheme
}

const clamp = (value: number, min: number, max: number) => Math.max(min, Math.min(max, value))

/**
 * Derives every UI, syntax, shadow, editor, and terminal color from 3 seed hex colors.
 * Polarity is inferred from `background`'s WCAG relative luminance (`> 0.179` is light,
 * guaranteeing >= 4.58:1 contrast against either black or white for any sRGB background).
 */
export function deriveTheme(rawSeeds: ThemeSeeds, fallbackPolarity: ThemePolarity = 'dark'): DerivedTheme {
  const fallback = defaultPresetForPolarity(fallbackPolarity)
  const background = normalizeHex(rawSeeds.background) ?? fallback.background
  const foreground = normalizeHex(rawSeeds.foreground) ?? fallback.foreground
  const accent = normalizeHex(rawSeeds.accent) ?? fallback.accent

  const bgOklch = hexToOklch(background)
  const fgOklch = hexToOklch(foreground)
  const accOklch = hexToOklch(accent)

  const polarity: ThemePolarity = relativeLuminance(background) > 0.179 ? 'light' : 'dark'
  const isDark = polarity === 'dark'

  // Carry the background's hue when chromatic; borrow a subtle whisper of the accent hue when
  // the background is neutral (#131313, #ffffff) so surfaces feel cohesive with the accent.
  const bgHasHue = bgOklch.c >= 0.012
  const surfaceHue = bgHasHue ? bgOklch.h : accOklch.c >= 0.01 ? accOklch.h : fgOklch.h
  const surfaceChroma = bgHasHue ? clamp(bgOklch.c, 0.008, 0.024) : accOklch.c >= 0.01 ? (isDark ? 0.01 : 0.006) : 0

  // ── 3-surface hierarchy (ground / surface / raised) & borders ────
  const ground = background
  let surface: string
  let raised: string
  let edge: string
  let edgeStrong: string

  if (isDark) {
    surface = oklchToHex(clamp(bgOklch.l + 0.048, 0.14, 0.92), surfaceChroma * 0.9, surfaceHue)
    raised = oklchToHex(clamp(bgOklch.l + 0.095, 0.19, 0.96), surfaceChroma * 1.15, surfaceHue)
    edge = oklchToHex(clamp(bgOklch.l + 0.135, 0.24, 0.96), surfaceChroma * 1.35, surfaceHue)
    edgeStrong = oklchToHex(clamp(bgOklch.l + 0.195, 0.3, 0.98), surfaceChroma * 1.55, surfaceHue)
  } else {
    // Light mode: `surface` steps gently darker (recessed chrome, cards, chips, inputs, hovers
    // inside floating panels); `raised` lifts brighter toward white, framed by border + shadow.
    surface = oklchToHex(clamp(bgOklch.l - 0.036, 0.38, 0.962), clamp(surfaceChroma * 1.15, 0, 0.022), surfaceHue)
    raised = oklchToHex(clamp(bgOklch.l + 0.032, 0.52, 0.996), surfaceChroma * 0.45, surfaceHue)
    edge = oklchToHex(clamp(bgOklch.l - 0.115, 0.3, 0.885), clamp(surfaceChroma * 1.4, 0, 0.025), surfaceHue)
    edgeStrong = oklchToHex(clamp(bgOklch.l - 0.195, 0.22, 0.8), clamp(surfaceChroma * 1.65, 0, 0.03), surfaceHue)
  }

  // ── Foreground hierarchy ─────────────────────────────────────────
  const fgDirection = isDark ? 'lighter' : 'darker'
  const fg = ensureContrast(fgOklch.l, fgOklch.c, fgOklch.h, ground, 4.5, fgDirection)
  const fgAdjustedL = hexToOklch(fg).l

  const mutedMix = hexToOklch(mixHex(fg, ground, isDark ? 0.32 : 0.35))
  const muted = ensureContrast(
    mutedMix.l,
    Math.min(mutedMix.c + surfaceChroma * 0.4, 0.025),
    surfaceHue,
    surface,
    4.0,
    fgDirection
  )

  const subtleMix = hexToOklch(mixHex(fg, ground, isDark ? 0.54 : 0.52))
  const subtle = ensureContrast(
    subtleMix.l,
    Math.min(subtleMix.c + surfaceChroma * 0.35, 0.02),
    surfaceHue,
    ground,
    2.6,
    fgDirection
  )

  const bright = isDark
    ? oklchToHex(Math.min(1, Math.max(fgAdjustedL + 0.08, 0.965)), Math.min(surfaceChroma * 1.3, 0.018), surfaceHue)
    : oklchToHex(Math.max(0, Math.min(fgAdjustedL - 0.08, 0.16)), Math.min(surfaceChroma * 1.1, 0.016), surfaceHue)

  // ── Accent ramp & contrast ink ───────────────────────────────────
  // Comparing `#000000` vs `#ffffff` against `accent` guarantees >= 4.58:1 for every sRGB color.
  const darkInk = '#000000'
  const lightInk = '#ffffff'
  const onAccent = contrastRatio(darkInk, accent) >= contrastRatio(lightInk, accent) ? darkInk : lightInk

  const accentDimL = isDark ? clamp(accOklch.l - 0.06, 0.42, 0.86) : clamp(accOklch.l - 0.05, 0.28, 0.72)
  const accentDimC = isDark ? clamp(accOklch.c * 1.12, 0, 0.24) : clamp(accOklch.c * 1.06, 0, 0.26)
  const accentDim = ensureContrast(
    accentDimL,
    accentDimC,
    accOklch.h,
    onAccent,
    4.5,
    onAccent === darkInk ? 'lighter' : 'darker'
  )

  const accentBright = isDark
    ? oklchToHex(clamp(accOklch.l + 0.035, 0.56, 0.95), clamp(accOklch.c * 0.92, 0, 0.22), accOklch.h)
    : oklchToHex(clamp(accOklch.l - 0.09, 0.22, 0.65), clamp(accOklch.c * 1.08, 0, 0.26), accOklch.h)

  const scrim = isDark ? 'rgba(0, 0, 0, 0.62)' : 'rgba(15, 12, 10, 0.28)'
  const selection = hexWithAlpha(accent, isDark ? 0.28 : 0.22)

  // TidalStipple base dot tone derived from the accent hue.
  const warm = isDark
    ? oklchToHex(0.41, clamp(accOklch.c * 0.85, 0.05, 0.12), accOklch.h)
    : oklchToHex(0.7, clamp(accOklch.c * 0.55, 0.04, 0.1), accOklch.h)

  // ── Semantic & extended hues ─────────────────────────────────────
  const semantic = (darkL: number, darkC: number, lightL: number, lightC: number, hue: number, minContrast = 4.5) =>
    ensureContrast(isDark ? darkL : lightL, isDark ? darkC : lightC, hue, ground, minContrast, fgDirection)

  const danger = semantic(0.74, 0.18, 0.5, 0.18, 25)
  const dangerBright = semantic(0.82, 0.13, 0.41, 0.18, 25, 5.2)
  const success = semantic(0.89, 0.19, 0.47, 0.145, 142)
  const successBright = semantic(0.93, 0.14, 0.39, 0.145, 142, 5.2)
  const warning = semantic(0.91, 0.15, 0.52, 0.14, isDark ? 95 : 74)
  const warningBright = semantic(0.95, 0.1, 0.42, 0.14, isDark ? 95 : 74, 5.2)

  const info = semantic(0.77, 0.12, 0.49, 0.16, 258)
  const infoBright = semantic(0.85, 0.1, 0.39, 0.16, 258, 5.2)
  const teal = semantic(0.84, 0.1, 0.47, 0.11, 182)
  const tealBright = semantic(0.9, 0.08, 0.38, 0.11, 182, 5.2)
  const purple = semantic(0.78, 0.14, 0.48, 0.16, 295)
  const purpleBright = semantic(0.86, 0.11, 0.39, 0.16, 295, 5.2)
  const pink = semantic(0.86, 0.065, 0.52, 0.14, 15)
  const parameterTone = semantic(0.91, 0.048, 0.49, 0.11, accOklch.h)
  const orange = semantic(0.81, 0.145, 0.52, 0.15, 62)

  // Functional fills — uniform translucent tint formula across all semantic tones.
  const tintAlpha = isDark ? 0.09 : 0.12
  const dangerBg = hexWithAlpha(danger, isDark ? 0.13 : 0.11)
  const successBg = hexWithAlpha(success, tintAlpha)
  const warningBg = hexWithAlpha(warning, tintAlpha)
  const infoBg = hexWithAlpha(info, tintAlpha)
  const tealBg = hexWithAlpha(teal, tintAlpha)
  const purpleBg = hexWithAlpha(purple, tintAlpha)
  const accentBg = hexWithAlpha(accent, isDark ? 0.13 : 0.12)

  const palette: DerivedPalette = {
    ground,
    surface,
    raised,
    edge,
    edgeStrong,
    fg,
    muted,
    subtle,
    bright,
    accent,
    accentDim,
    accentBright,
    onAccent,
    scrim,
    danger,
    dangerBright,
    success,
    successBright,
    warning,
    warningBright,
    selection,
    warm,
    pink,
    teal,
    purple,
    info,
    dangerBg,
    successBg,
    warningBg,
    infoBg,
    tealBg,
    purpleBg,
    accentBg
  }

  // ── Syntax highlighting tokens ───────────────────────────────────
  const syntax: SyntaxTokens = {
    foreground: fg,
    background: ground,
    constant: orange,
    string: success,
    comment: subtle,
    keyword: purple,
    parameter: parameterTone,
    function: info,
    type: isDark ? accentBright : teal,
    tag: danger,
    stringExpression: successBright,
    punctuation: muted,
    link: teal
  }

  // ── xterm.js 16-color ANSI palette ───────────────────────────────
  // Keep `white` / `brightWhite` genuinely light even in light mode so colored badges
  // (`\x1b[97;42m`) and white-background TUIs keep readable contrast while xterm's
  // `minimumContrastRatio` handles bare white foreground text over light ground.
  const ansiBlack = isDark ? palette.ground : palette.fg
  const ansiWhite = isDark ? palette.bright : oklchToHex(0.88, surfaceChroma, surfaceHue)
  const ansiBrightWhite = '#ffffff'

  const xterm: ITheme = {
    background: palette.ground,
    foreground: palette.fg,
    cursor: palette.accent,
    cursorAccent: palette.onAccent,
    selectionBackground: palette.selection,
    selectionForeground: palette.fg,
    black: ansiBlack,
    red: palette.danger,
    green: palette.success,
    yellow: palette.warning,
    blue: palette.info,
    magenta: palette.purple,
    cyan: palette.teal,
    white: ansiWhite,
    brightBlack: palette.subtle,
    brightRed: palette.dangerBright,
    brightGreen: palette.successBright,
    brightYellow: palette.warningBright,
    brightBlue: infoBright,
    brightMagenta: purpleBright,
    brightCyan: tealBright,
    brightWhite: ansiBrightWhite
  }

  // ── 3D H3A logo palette (Accent wings + blended lower shell + grounded dark chassis) ──
  const logoNeutralHue = bgOklch.c > 0.01 ? bgOklch.h : fgOklch.c > 0.01 ? fgOklch.h : accOklch.h
  const logoNeutralChroma = clamp(Math.max(bgOklch.c * 0.7, accOklch.c * 0.16), 0.008, 0.032)
  const logoTopL = clamp(accOklch.l, 0.42, 0.86)
  const logoBaseL = isDark ? clamp(bgOklch.l + 0.15, 0.29, 0.39) : 0.3
  const logoNeutral = (dL: number, cMult = 1) =>
    oklchToHex(clamp(logoBaseL + dL, 0.15, 0.55), logoNeutralChroma * cMult, logoNeutralHue)
  const logoLowerOklch = hexToOklch(mixOklch(accent, foreground, isDark ? 0.26 : 0.32))
  const logoLowerL = clamp(isDark ? logoLowerOklch.l - 0.12 : logoLowerOklch.l + 0.06, 0.34, 0.72)

  // ── Shadows ──────────────────────────────────────────────────────
  const popoverShadow = isDark
    ? '0 16px 48px rgba(0, 0, 0, 0.5)'
    : '0 10px 30px rgba(0, 0, 0, 0.12), 0 2px 6px rgba(0, 0, 0, 0.06)'
  const focusRingShadow = `0 0 0 2px ${hexWithAlpha(accent, isDark ? 0.35 : 0.4)}`

  // ── CSS variables for `:root` ────────────────────────────────────
  const cssVars: Record<string, string> = {
    '--color-ground': palette.ground,
    '--color-surface': palette.surface,
    '--color-raised': palette.raised,
    '--color-edge': palette.edge,
    '--color-edge-strong': palette.edgeStrong,
    '--color-fg': palette.fg,
    '--color-muted': palette.muted,
    '--color-subtle': palette.subtle,
    '--color-bright': palette.bright,
    '--color-accent': palette.accent,
    '--color-accent-dim': palette.accentDim,
    '--color-accent-bright': palette.accentBright,
    '--color-on-accent': palette.onAccent,
    '--color-scrim': palette.scrim,
    '--color-danger': palette.danger,
    '--color-danger-bright': palette.dangerBright,
    '--color-success': palette.success,
    '--color-success-bright': palette.successBright,
    '--color-warning': palette.warning,
    '--color-warning-bright': palette.warningBright,
    '--color-selection': palette.selection,
    '--color-warm': palette.warm,
    '--color-pink': palette.pink,
    '--color-teal': palette.teal,
    '--color-purple': palette.purple,
    '--color-info': palette.info,
    '--color-danger-bg': palette.dangerBg,
    '--color-success-bg': palette.successBg,
    '--color-warning-bg': palette.warningBg,
    '--color-info-bg': palette.infoBg,
    '--color-teal-bg': palette.tealBg,
    '--color-purple-bg': palette.purpleBg,
    '--color-accent-bg': palette.accentBg,
    '--shadow-popover': popoverShadow,
    '--shadow-focus-ring': focusRingShadow,
    '--shiki-foreground': syntax.foreground,
    '--shiki-background': syntax.background,
    '--shiki-token-constant': syntax.constant,
    '--shiki-token-string': syntax.string,
    '--shiki-token-comment': syntax.comment,
    '--shiki-token-keyword': syntax.keyword,
    '--shiki-token-parameter': syntax.parameter,
    '--shiki-token-function': syntax.function,
    '--shiki-token-string-expression': syntax.stringExpression,
    '--shiki-token-punctuation': syntax.punctuation,
    '--shiki-token-link': syntax.link,
    '--shiki-token-inserted': palette.success,
    '--shiki-token-deleted': palette.danger,
    '--shiki-token-changed': palette.warning,
    '--shiki-ansi-black': ansiBlack,
    '--shiki-ansi-red': palette.danger,
    '--shiki-ansi-green': palette.success,
    '--shiki-ansi-yellow': palette.warning,
    '--shiki-ansi-blue': palette.info,
    '--shiki-ansi-magenta': palette.purple,
    '--shiki-ansi-cyan': palette.teal,
    '--shiki-ansi-white': ansiWhite,
    '--shiki-ansi-bright-black': palette.subtle,
    '--shiki-ansi-bright-red': palette.dangerBright,
    '--shiki-ansi-bright-green': palette.successBright,
    '--shiki-ansi-bright-yellow': palette.warningBright,
    '--shiki-ansi-bright-blue': infoBright,
    '--shiki-ansi-bright-magenta': purpleBright,
    '--shiki-ansi-bright-cyan': tealBright,
    '--shiki-ansi-bright-white': ansiBrightWhite,
    '--logo-wing-top': oklchToHex(logoTopL, accOklch.c, accOklch.h),
    '--logo-wing-front': oklchToHex(clamp(logoTopL + 0.045, 0.46, 0.92), accOklch.c * 0.92, accOklch.h),
    '--logo-wing-right': oklchToHex(clamp(logoTopL - 0.08, 0.3, 0.78), accOklch.c * 1.06, accOklch.h),
    '--logo-wing-inner': oklchToHex(clamp(logoTopL - 0.15, 0.22, 0.7), accOklch.c * 1.02, accOklch.h),
    '--logo-lower-top': oklchToHex(clamp(logoLowerL - 0.06, 0.24, 0.66), logoLowerOklch.c * 0.85, logoLowerOklch.h),
    '--logo-lower-front': oklchToHex(clamp(logoLowerL + 0.04, 0.36, 0.76), logoLowerOklch.c * 0.8, logoLowerOklch.h),
    '--logo-lower-right': oklchToHex(clamp(logoLowerL - 0.08, 0.22, 0.64), logoLowerOklch.c * 0.9, logoLowerOklch.h),
    '--logo-body-trench': logoNeutral(-0.11, 0.9),
    '--logo-body-front': logoNeutral(0.03),
    '--logo-body-right': logoNeutral(-0.06),
    '--logo-head-top': logoNeutral(0.05),
    '--logo-head-front': logoNeutral(0.14),
    '--logo-head-right': logoNeutral(-0.03),
    '--logo-leg-front': logoNeutral(0.08)
  }

  return {
    polarity,
    palette,
    syntax,
    cssVars,
    xterm
  }
}
