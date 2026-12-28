import { backend } from '$lib/api/backend'
import { getDesktopSettings, patchWindowSettings } from '$lib/features/settings/state/settings.svelte'
import type { ThemeFile, ThemeFilePayload, ThemeMode, ThemePalette } from '$lib/types/backend'
import { deriveTheme, type DerivedTheme } from './derive'
import { defaultPresetForPolarity, presetToPalette, type ThemePolarity } from './presets'

export const THEME_CACHE_KEY = 'axome:theme-cache:v1'

interface CachedTheme {
  polarity: ThemePolarity
  cssVars: Record<string, string>
}

function defaultThemeFile(): ThemeFile {
  return {
    light: presetToPalette(defaultPresetForPolarity('light')),
    dark: presetToPalette(defaultPresetForPolarity('dark'))
  }
}

function detectSystemDark(): boolean {
  if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return true
  return window.matchMedia('(prefers-color-scheme: dark)').matches
}

let systemDark = $state(detectSystemDark())
let themeHydrated = $state(false)
let persistedPayload = $state<ThemeFilePayload>({
  path: '',
  loaded: false,
  readOnly: false,
  theme: defaultThemeFile()
})
let themeLoadGeneration = 0
let saveGenBySlot: Record<ThemePolarity, number> = { light: 0, dark: 0 }
let themeSaves: Promise<unknown> = Promise.resolve()

/** Live override while the user is dragging a color picker in AppearanceView (never persisted directly). */
let previewBySlot = $state<Partial<Record<ThemePolarity, ThemePalette>>>({})
/** Latest saved-but-not-yet-acknowledged palette per slot so debounced/in-flight writes never snap back. */
let inFlightBySlot = $state<Partial<Record<ThemePolarity, ThemePalette>>>({})

export function initSystemColorSchemeListener(): () => void {
  if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return () => {}
  const query = window.matchMedia('(prefers-color-scheme: dark)')
  systemDark = query.matches
  const onChange = (event: MediaQueryListEvent) => {
    systemDark = event.matches
  }
  query.addEventListener('change', onChange)
  return () => query.removeEventListener('change', onChange)
}

export async function loadThemeFile(): Promise<ThemeFilePayload> {
  const request = ++themeLoadGeneration
  try {
    const loaded = await backend.theme.getGlobal()
    if (request === themeLoadGeneration) {
      persistedPayload = loaded
    }
    return loaded
  } finally {
    themeHydrated = true
  }
}

/** True once both desktop settings (for `window.theme` mode) and `theme.jsonc` have resolved. */
export function isThemeReady(): boolean {
  return themeHydrated && getDesktopSettings() !== null
}

export function getThemeFilePayload(): ThemeFilePayload {
  return persistedPayload
}

export function getPersistedThemePalette(slot: ThemePolarity): ThemePalette {
  return persistedPayload.theme[slot]
}

export function getThemePalette(slot: ThemePolarity): ThemePalette {
  return previewBySlot[slot] ?? inFlightBySlot[slot] ?? persistedPayload.theme[slot]
}

export function hasThemePreview(slot: ThemePolarity): boolean {
  return previewBySlot[slot] !== undefined
}

export function getThemeMode(): ThemeMode {
  return getDesktopSettings()?.window.theme ?? 'system'
}

export function setThemeMode(mode: ThemeMode): Promise<void> {
  return patchWindowSettings({ theme: mode })
}

export function setThemePreview(polarity: ThemePolarity, palette: ThemePalette | null): void {
  if (palette) {
    previewBySlot = { ...previewBySlot, [polarity]: palette }
  } else if (previewBySlot[polarity] !== undefined) {
    const next = { ...previewBySlot }
    delete next[polarity]
    previewBySlot = next
  }
}

/** Saves an updated palette slot to `~/.config/axome/theme.jsonc`, serializing concurrent writes. */
export function saveThemePalette(polarity: ThemePolarity, palette: ThemePalette): Promise<ThemeFilePayload> {
  const slotGen = ++saveGenBySlot[polarity]
  themeLoadGeneration++
  inFlightBySlot = { ...inFlightBySlot, [polarity]: palette }
  const save = themeSaves.then(async () => {
    const next: ThemeFile = {
      ...persistedPayload.theme,
      [polarity]: palette
    }
    try {
      const saved = await backend.theme.setGlobal(next)
      // Always advance persistedPayload inside the serialized chain so queued saves
      // for the other slot build on top of the latest disk truth.
      persistedPayload = saved
      return saved
    } catch (error) {
      void loadThemeFile().catch(() => {})
      throw error
    } finally {
      if (slotGen === saveGenBySlot[polarity]) {
        const nextInFlight = { ...inFlightBySlot }
        delete nextInFlight[polarity]
        inFlightBySlot = nextInFlight
      }
    }
  })
  themeSaves = save.catch(() => {})
  return save
}

/** Selected slot (`light` or `dark`) from `window.theme` + OS preference. */
const activeSlot = $derived.by<ThemePolarity>(() => {
  const mode = getThemeMode()
  if (mode === 'light' || mode === 'dark') return mode
  return systemDark ? 'dark' : 'light'
})

const activePalette = $derived<ThemePalette>(getThemePalette(activeSlot))

const derivedTheme = $derived<DerivedTheme>(deriveTheme(activePalette, activeSlot))

export const getActiveThemeSlot = () => activeSlot
/** Actual luminance polarity of the active theme (always matches `:root[data-theme]`). */
export const getActivePolarity = (): ThemePolarity => derivedTheme.polarity
export const getDerivedTheme = () => derivedTheme

/** Applies the derived CSS variables + color-scheme onto `document.documentElement` and caches for boot paint. */
export function applyDocumentTheme(theme: DerivedTheme): void {
  if (typeof document === 'undefined') return
  const root = document.documentElement
  root.dataset.theme = theme.polarity
  root.style.colorScheme = theme.polarity
  for (const [name, value] of Object.entries(theme.cssVars)) {
    root.style.setProperty(name, value)
  }
  try {
    const cached: CachedTheme = { polarity: theme.polarity, cssVars: theme.cssVars }
    globalThis.localStorage?.setItem(THEME_CACHE_KEY, JSON.stringify(cached))
  } catch {
    // Ignore private/unavailable storage.
  }
}
