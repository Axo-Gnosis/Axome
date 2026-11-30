const STORAGE_KEY = 'axome:sidebar:v1'
const DEFAULT_WIDTH = 260
const MIN_WIDTH = 200
const MAX_WIDTH = 480

function clampWidth(width: unknown): number {
  if (typeof width !== 'number' || !Number.isFinite(width)) return DEFAULT_WIDTH
  return Math.round(Math.max(MIN_WIDTH, Math.min(MAX_WIDTH, width)))
}

function load(): { pinned: boolean; width: number } {
  try {
    const raw = globalThis.localStorage?.getItem(STORAGE_KEY)
    if (raw) {
      const stored = JSON.parse(raw) as { pinned?: unknown; width?: unknown } | null
      return {
        pinned: typeof stored?.pinned === 'boolean' ? stored.pinned : true,
        width: clampWidth(stored?.width)
      }
    }
  } catch {
    // Storage is optional.
  }
  return { pinned: true, width: DEFAULT_WIDTH }
}

const initial = load()
let pinned = $state(initial.pinned)
let width = $state(initial.width)
let revealSessions: ((folderPath: string) => void) | undefined

function save(): void {
  try {
    globalThis.localStorage?.setItem(STORAGE_KEY, JSON.stringify({ pinned, width }))
  } catch {
    // The drawer still works without storage.
  }
}

export function isLeftSidebarPinned(): boolean {
  return pinned
}

export function setLeftSidebarPinned(next: boolean): void {
  if (next === pinned) return
  pinned = next
  save()
}

export function bindProjectSessionsReveal(reveal: (folderPath: string) => void): () => void {
  revealSessions = reveal
  return () => {
    if (revealSessions === reveal) revealSessions = undefined
  }
}

export function revealProjectSessions(folderPath: string): void {
  setLeftSidebarPinned(true)
  revealSessions?.(folderPath)
}

export function toggleLeftSidebarPinned(): void {
  setLeftSidebarPinned(!pinned)
}

export function getLeftSidebarWidth(): number {
  return width
}

export function setLeftSidebarWidth(value: number): void {
  const next = clampWidth(value)
  if (next === width) return
  width = next
  save()
}
