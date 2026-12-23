// How SVG files open: Preview or Source. Remembered per machine.
export type SvgSurfaceMode = 'preview' | 'source'

const STORAGE_KEY = 'axome:svg-view:v1'

function load(): SvgSurfaceMode {
  try {
    return globalThis.localStorage?.getItem(STORAGE_KEY) === 'source' ? 'source' : 'preview'
  } catch {
    // Storage is optional.
    return 'preview'
  }
}

let mode = $state<SvgSurfaceMode>(load())

export function getSvgMode(): SvgSurfaceMode {
  return mode
}

export function setSvgMode(value: SvgSurfaceMode): void {
  mode = value
  try {
    globalThis.localStorage?.setItem(STORAGE_KEY, value)
  } catch {
    // The toggle still works without storage.
  }
}
