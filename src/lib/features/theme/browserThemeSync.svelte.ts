import { backend } from '$lib/api/backend'
import { getMachines, isMachineConnected } from '$lib/features/machines/state.svelte'
import { platform } from '$lib/platform'
import type { BrowserThemeSlot, BrowserThemeSync } from '$lib/types/backend'
import { deriveTheme, type DerivedTheme } from './derive'
import { getActivePolarity, getThemePalette, hasThemePreview, isThemeReady } from './state.svelte'

const EXPOSED_CSS_VARS = [
  '--color-ground',
  '--color-surface',
  '--color-raised',
  '--color-edge',
  '--color-edge-strong',
  '--color-fg',
  '--color-muted',
  '--color-subtle',
  '--color-bright',
  '--color-accent',
  '--color-accent-dim',
  '--color-accent-bright',
  '--color-on-accent',
  '--color-accent-bg',
  '--color-selection',
  '--color-scrim',
  '--color-warm',
  '--color-danger',
  '--color-danger-bright',
  '--color-danger-bg',
  '--color-success',
  '--color-success-bright',
  '--color-success-bg',
  '--color-warning',
  '--color-warning-bright',
  '--color-warning-bg',
  '--color-info',
  '--color-info-bg',
  '--color-teal',
  '--color-teal-bg',
  '--color-purple',
  '--color-purple-bg',
  '--color-pink',
  '--shadow-popover',
  '--shadow-focus-ring'
] as const

function toSlot(theme: DerivedTheme): BrowserThemeSlot {
  const cssVars: Record<string, string> = {}
  for (const key of EXPOSED_CSS_VARS) {
    const value = theme.cssVars[key]
    if (value) cssVars[key] = value
  }
  const p = theme.palette
  cssVars['--shadow-kbd-inset'] = `inset 0 -1px 0 ${p.edge}`
  return {
    polarity: theme.polarity,
    cssVars,
    colors: {
      ground: p.ground,
      surface: p.surface,
      raised: p.raised,
      edge: p.edge,
      edgeStrong: p.edgeStrong,
      fg: p.fg,
      muted: p.muted,
      subtle: p.subtle,
      bright: p.bright,
      accent: p.accent,
      accentDim: p.accentDim,
      accentBright: p.accentBright,
      onAccent: p.onAccent,
      accentBg: p.accentBg,
      warm: p.warm,
      danger: p.danger,
      dangerBright: p.dangerBright,
      dangerBg: p.dangerBg,
      success: p.success,
      successBright: p.successBright,
      successBg: p.successBg,
      warning: p.warning,
      warningBright: p.warningBright,
      warningBg: p.warningBg,
      info: p.info,
      infoBg: p.infoBg,
      teal: p.teal,
      tealBg: p.tealBg,
      purple: p.purple,
      purpleBg: p.purpleBg,
      pink: p.pink
    }
  }
}

export function buildBrowserThemeSlot(polarity: 'dark' | 'light'): BrowserThemeSlot {
  return toSlot(deriveTheme(getThemePalette(polarity), polarity))
}

export function buildBrowserThemeSync(): BrowserThemeSync {
  return {
    activePolarity: getActivePolarity(),
    dark: buildBrowserThemeSlot('dark'),
    light: buildBrowserThemeSlot('light')
  }
}

/**
 * Watches the active dark/light palettes and connected machines, pushing debounced theme updates
 * to the local host, connected remote hosts (for agent Playwright screenshots of local HTML
 * mockups), and native desktop `BrowserViews` (for live WebKitGTK panes).
 */
export function startBrowserThemeSync(): () => void {
  let timer: ReturnType<typeof setTimeout> | undefined
  let syncedOnce = false
  const lastSentByTarget = new Map<string, string>()

  const cleanup = $effect.root(() => {
    $effect(() => {
      if (!isThemeReady()) return
      // Track lightweight reactive inputs before debouncing so color-picker drags don't derive on every tick.
      void getActivePolarity()
      void getThemePalette('dark')
      void getThemePalette('light')
      const connectedRemoteIds = getMachines()
        .filter((m) => isMachineConnected(m.id))
        .map((m) => m.id)

      // Prune disconnected remote targets so reconnecting re-syncs automatically.
      const activeRemoteKeys = new Set(connectedRemoteIds.map((id) => `host:${id}`))
      for (const key of lastSentByTarget.keys()) {
        if (key.startsWith('host:') && key !== 'host:local' && !activeRemoteKeys.has(key)) {
          lastSentByTarget.delete(key)
        }
      }

      clearTimeout(timer)
      const send = () => {
        timer = undefined
        syncedOnce = true
        const payload = buildBrowserThemeSync()
        const json = JSON.stringify(payload)

        const dispatch = (targetKey: string, run: () => Promise<void>) => {
          if (lastSentByTarget.get(targetKey) === json) return
          lastSentByTarget.set(targetKey, json)
          void run().catch(() => {
            if (lastSentByTarget.get(targetKey) === json) lastSentByTarget.delete(targetKey)
          })
        }

        if (isMachineConnected(null)) {
          dispatch('host:local', () => backend.browser.syncTheme(payload, null))
        }
        for (const hostId of connectedRemoteIds) {
          dispatch(`host:${hostId}`, () => backend.browser.syncTheme(payload, hostId))
        }
        const nativeBrowser = platform.native?.browser
        if (nativeBrowser) {
          dispatch('native', () => nativeBrowser.syncTheme(payload))
        }
      }

      const dragging = hasThemePreview('light') || hasThemePreview('dark')
      if (!syncedOnce || !dragging) send()
      else timer = setTimeout(send, 100)
    })
  })

  return () => {
    clearTimeout(timer)
    cleanup()
  }
}
