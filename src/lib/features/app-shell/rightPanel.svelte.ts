import type { RightPanelView } from './sidebar/panelViews'

const STORAGE_KEY = 'axome:right-sidebar:v1'
const DEFAULT_WIDTH = 320
const MIN_WIDTH = 240
const MAX_WIDTH = 600

function clampWidth(width: unknown): number {
  if (typeof width !== 'number' || !Number.isFinite(width)) return DEFAULT_WIDTH
  return Math.round(Math.max(MIN_WIDTH, Math.min(MAX_WIDTH, width)))
}

function loadWidth(): number {
  try {
    const raw = globalThis.localStorage?.getItem(STORAGE_KEY)
    if (raw) {
      const stored = JSON.parse(raw) as { width?: unknown } | null
      return clampWidth(stored?.width)
    }
  } catch {
    // Storage is optional.
  }
  return DEFAULT_WIDTH
}

let width = $state(loadWidth())
let open = $state(false)
let view = $state<RightPanelView>('files')

export function getRightPanelWidth(): number {
  return width
}

export function setRightPanelWidth(value: number): void {
  const next = clampWidth(value)
  if (next === width) return
  width = next
  try {
    globalThis.localStorage?.setItem(STORAGE_KEY, JSON.stringify({ width }))
  } catch {
    // The panel still works without storage.
  }
}

export function isRightPanelOpen(): boolean {
  return open
}

export function getRightPanelView(): RightPanelView {
  return view
}

export function openRightPanel(next: RightPanelView): void {
  view = next
  open = true
}

export function toggleRightPanel(next: RightPanelView): void {
  if (open && view === next) open = false
  else openRightPanel(next)
}

export function toggleRightPanelOpen(): void {
  open = !open
}

export function closeRightPanel(): void {
  open = false
}
