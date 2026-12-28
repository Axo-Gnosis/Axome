import { getTerminalFontFamily, getTerminalFontSize } from '$lib/features/settings/state/typography.svelte'
import { getDerivedTheme } from '$lib/features/theme/state.svelte'
import type { IDisposable, ITerminalOptions, ITheme, Terminal } from '@xterm/xterm'

const BASE_OPTIONS: ITerminalOptions = {
  cursorBlink: true,
  scrollback: 3000,
  // Rescues low-contrast text (e.g. white on light ground) without flattening dimmed `brightBlack` hints.
  minimumContrastRatio: 3.0,
  vtExtensions: { kittyKeyboard: true }
}

/** Options for a new terminal on the current settings font and theme; await `loadTerminalFont()` first. */
export function terminalOptions(): ITerminalOptions {
  return {
    ...BASE_OPTIONS,
    theme: getDerivedTheme().xterm,
    fontFamily: getTerminalFontFamily(),
    fontSize: getTerminalFontSize()
  }
}

/**
 * xterm measures its cell size when the font changes; measuring before the
 * face loads keeps the fallback's metrics. Unknown names reject, and xterm
 * then renders with the fallback chain.
 */
export async function loadTerminalFont(family = getTerminalFontFamily(), size = getTerminalFontSize()): Promise<void> {
  await document.fonts.load(`${size}px ${family}`).catch(() => {})
}

const liveTerminals = new Map<Terminal, () => void>()
let fontRequest = 0

/** Keeps `term` on the settings font and active theme; `refit` resyncs cols/rows after a remeasure. */
export function followTerminalFont(term: Terminal, refit: () => void): IDisposable {
  liveTerminals.set(term, refit)
  return { dispose: () => liveTerminals.delete(term) }
}

/** Moves every live terminal to a font once its face has loaded; a newer call supersedes it. */
export async function applyTerminalFont(family: string, size: number): Promise<void> {
  const request = ++fontRequest
  await loadTerminalFont(family, size)
  if (request !== fontRequest) return
  for (const [term, refit] of liveTerminals) {
    term.options.fontFamily = family
    term.options.fontSize = size
    refit()
  }
}

/** Updates the color theme on every live terminal immediately. */
export function applyTerminalTheme(theme: ITheme): void {
  for (const term of liveTerminals.keys()) {
    term.options.theme = theme
  }
}
