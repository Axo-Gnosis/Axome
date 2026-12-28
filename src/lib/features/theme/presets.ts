import type { ThemePalette } from '$lib/types/backend'
import { normalizeHex } from './color'

export type ThemePolarity = 'light' | 'dark'

export interface ThemePreset {
  id: string
  label: string
  polarity: ThemePolarity
  background: string
  foreground: string
  accent: string
}

export const LIGHT_PRESETS: readonly ThemePreset[] = [
  {
    id: 'default-light',
    label: 'Default Light',
    polarity: 'light',
    background: '#f4efeb',
    foreground: '#1e1815',
    accent: '#a64b2a'
  },
  {
    id: 'warm-parchment',
    label: 'Warm Parchment',
    polarity: 'light',
    background: '#ebe4e1',
    foreground: '#170c04',
    accent: '#784000'
  },
  {
    id: 'paper',
    label: 'Paper',
    polarity: 'light',
    background: '#ffffff',
    foreground: '#18181b',
    accent: '#2563eb'
  },
  {
    id: 'catppuccin-latte',
    label: 'Catppuccin Latte',
    polarity: 'light',
    background: '#eff1f5',
    foreground: '#4c4f69',
    accent: '#8839ef'
  },
  {
    id: 'rose-pine-dawn',
    label: 'Rosé Pine Dawn',
    polarity: 'light',
    background: '#faf4ed',
    foreground: '#575279',
    accent: '#b4637a'
  }
]

export const DARK_PRESETS: readonly ThemePreset[] = [
  {
    id: 'default-dark',
    label: 'Default Dark',
    polarity: 'dark',
    background: '#131313',
    foreground: '#e2e2e2',
    accent: '#ffb59f'
  },
  {
    id: 'warm-espresso',
    label: 'Warm Espresso',
    polarity: 'dark',
    background: '#0e0501',
    foreground: '#e2caba',
    accent: '#eba563'
  },
  {
    id: 'catppuccin-mocha',
    label: 'Catppuccin Mocha',
    polarity: 'dark',
    background: '#1e1e2e',
    foreground: '#cdd6f4',
    accent: '#cba6f7'
  },
  {
    id: 'tokyo-night',
    label: 'Tokyo Night',
    polarity: 'dark',
    background: '#1a1b26',
    foreground: '#c0caf5',
    accent: '#7aa2f7'
  },
  {
    id: 'nord',
    label: 'Nord',
    polarity: 'dark',
    background: '#2e3440',
    foreground: '#eceff4',
    accent: '#88c0d0'
  },
  {
    id: 'gruvbox-dark',
    label: 'Gruvbox Dark',
    polarity: 'dark',
    background: '#1d2021',
    foreground: '#ebdbb2',
    accent: '#fe8019'
  }
]

export function presetsForPolarity(polarity: ThemePolarity): readonly ThemePreset[] {
  return polarity === 'light' ? LIGHT_PRESETS : DARK_PRESETS
}

export function defaultPresetForPolarity(polarity: ThemePolarity): ThemePreset {
  return polarity === 'light' ? LIGHT_PRESETS[0] : DARK_PRESETS[0]
}

export function findPresetById(polarity: ThemePolarity, id: string | null | undefined): ThemePreset | null {
  if (!id) return null
  return presetsForPolarity(polarity).find((preset) => preset.id === id) ?? null
}

export function matchPresetByColors(polarity: ThemePolarity, palette: ThemePalette): ThemePreset | null {
  const bg = normalizeHex(palette.background)
  const fg = normalizeHex(palette.foreground)
  const acc = normalizeHex(palette.accent)
  if (!bg || !fg || !acc) return null
  return (
    presetsForPolarity(polarity).find(
      (preset) => preset.background === bg && preset.foreground === fg && preset.accent === acc
    ) ?? null
  )
}

export function presetToPalette(preset: ThemePreset): ThemePalette {
  return {
    background: preset.background,
    foreground: preset.foreground,
    accent: preset.accent
  }
}
