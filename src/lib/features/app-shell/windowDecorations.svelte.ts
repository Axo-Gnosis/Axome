import { platform } from '$lib/platform'

const STORAGE_KEY = 'axome:window-controls'

function loadSystemDecorations(): boolean {
  try {
    const raw = globalThis.localStorage?.getItem(STORAGE_KEY)
    if (raw) {
      const stored = JSON.parse(raw) as { useSystemDecorations?: unknown } | null
      return typeof stored?.useSystemDecorations === 'boolean' ? stored.useSystemDecorations : true
    }
  } catch {
    // Ignore unavailable or corrupt storage.
  }
  return true
}

let systemDecorations = $state(loadSystemDecorations())

function applyDecorations(on: boolean): void {
  const native = platform.native
  if (!native) return
  void native.window.setDecorations(on).catch((error) => {
    console.warn('Failed to set window decorations:', error)
  })
}

export function usesSystemDecorations(): boolean {
  return systemDecorations
}

export function setSystemDecorations(on: boolean): void {
  systemDecorations = on
  globalThis.localStorage?.setItem(STORAGE_KEY, JSON.stringify({ useSystemDecorations: on }))
  applyDecorations(on)
}

export function initWindowDecorations(): () => void {
  if (!platform.native) return () => {}
  systemDecorations = loadSystemDecorations()
  applyDecorations(systemDecorations)
  const onStorage = (event: StorageEvent) => {
    if (event.key !== STORAGE_KEY && event.key !== null) return
    systemDecorations = loadSystemDecorations()
    applyDecorations(systemDecorations)
  }
  window.addEventListener('storage', onStorage)
  return () => window.removeEventListener('storage', onStorage)
}
