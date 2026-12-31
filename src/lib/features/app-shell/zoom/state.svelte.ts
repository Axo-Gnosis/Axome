import { requireNative } from '$lib/platform'

let zoomLevel = $state(1.0)
let appliedZoomLevel = $state(1.0)
let zoomTimer: ReturnType<typeof setTimeout> | undefined

export function getZoomLevel(): number {
  return zoomLevel
}

/** Last zoom level confirmed applied to the native webview, avoiding mismatched bounds during debounce. */
export function getAppliedZoomLevel(): number {
  return appliedZoomLevel
}

export function setZoomLevel(level: number) {
  const zoom = requireNative().zoom
  zoomLevel = Math.round(Math.max(0.5, Math.min(2.0, level)) * 10) / 10
  const target = zoomLevel
  clearTimeout(zoomTimer)
  zoomTimer = setTimeout(() => {
    void zoom
      .setZoom(target)
      .then(() => {
        appliedZoomLevel = target
      })
      .catch(() => {})
  }, 80)
}

export function zoomIn() {
  setZoomLevel(zoomLevel + 0.1)
}

export function zoomOut() {
  setZoomLevel(zoomLevel - 0.1)
}

export function zoomReset() {
  setZoomLevel(1.0)
}
