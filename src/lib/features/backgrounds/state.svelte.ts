import { backend } from '$lib/api/backend'
import { getDesktopSettings, patchWindowSettings } from '$lib/features/settings/state/settings.svelte'
import type { BackgroundEntry } from '$lib/types/backend'
import {
  DEFAULT_BACKGROUND,
  NONE_BACKGROUND,
  RANDOM_BACKGROUND,
  clampBackgroundOpacity,
  pickRandomBackground
} from './sandbox'

const BOOT_GUARD_KEY = 'axome:bg-guard:v1'

let items = $state.raw<readonly BackgroundEntry[]>([])
let loaded = $state(false)
let loadGeneration = 0
let errors = $state.raw<Record<string, string>>({})
const htmlCache = new Map<string, { version: string; html: string }>()

function readBootGuard(): { id: string; armedAt: number } | null {
  if (typeof localStorage === 'undefined') return null
  try {
    const raw = localStorage.getItem(BOOT_GUARD_KEY)
    if (!raw) return null
    const parsed = JSON.parse(raw) as { id?: unknown; armedAt?: unknown }
    if (typeof parsed.id === 'string' && typeof parsed.armedAt === 'number') {
      return { id: parsed.id, armedAt: parsed.armedAt }
    }
  } catch {
    // Ignore storage read errors.
  }
  return null
}

function removeBootGuard(): void {
  if (typeof localStorage === 'undefined') return
  try {
    localStorage.removeItem(BOOT_GUARD_KEY)
  } catch {
    // Ignore storage write errors.
  }
}

// Check on boot: if a previous session froze or crashed while initializing a custom background,
// mark it broken for this run so Axome falls back to Tidal Stipple instead of locking the user out.
const crashed = readBootGuard()
if (crashed) {
  removeBootGuard()
  errors = {
    [crashed.id]:
      'Previous launch did not finish loading this background, so Axome fell back to Tidal Stipple. Edit the file or re-select it to retry.'
  }
}

export function armBackgroundBootGuard(id: string): void {
  if (typeof localStorage === 'undefined') return
  try {
    localStorage.setItem(BOOT_GUARD_KEY, JSON.stringify({ id, armedAt: Date.now() }))
  } catch {
    // Ignore storage write errors.
  }
}

export function clearBackgroundBootGuard(id: string): void {
  const current = readBootGuard()
  if (current?.id === id) removeBootGuard()
}

export function isBackgroundsLoaded(): boolean {
  return loaded
}

export function getBackgroundEntries(): readonly BackgroundEntry[] {
  return items
}

export function getBackgroundVersion(id: string): string | null {
  return items.find((entry) => entry.id === id)?.version ?? null
}

export function getBackgroundError(id: string): string | null {
  return errors[id] ?? null
}

export function getBackgroundErrors(): Readonly<Record<string, string>> {
  return errors
}

export function reportBackgroundError(id: string, message: string): void {
  if (errors[id] === message) return
  errors = { ...errors, [id]: message }
}

export function clearBackgroundError(id: string): void {
  if (!(id in errors)) return
  const next = { ...errors }
  delete next[id]
  errors = next
}

export function getBackgroundSetting(): string {
  return getDesktopSettings()?.window.background ?? DEFAULT_BACKGROUND
}

export function getBackgroundOpacity(): number {
  return clampBackgroundOpacity(getDesktopSettings()?.window.backgroundOpacity)
}

export function setBackgroundSetting(background: string): Promise<void> {
  clearBackgroundError(background)
  return patchWindowSettings({ background })
}

export function setBackgroundOpacity(opacity: number): Promise<void> {
  return patchWindowSettings({ backgroundOpacity: clampBackgroundOpacity(opacity) })
}

export async function loadBackgrounds(): Promise<readonly BackgroundEntry[]> {
  const request = ++loadGeneration
  const wasLoaded = loaded
  const next = await backend.backgrounds.list()
  if (request !== loadGeneration) return items

  const previousVersions = new Map(items.map((entry) => [entry.id, entry.version]))
  const nextVersions = new Map(next.map((entry) => [entry.id, entry.version]))

  // Invalidate cache and errors only for files that were removed or changed on disk.
  for (const id of [...htmlCache.keys()]) {
    if (nextVersions.get(id) !== previousVersions.get(id)) {
      htmlCache.delete(id)
    }
  }
  if (wasLoaded && Object.keys(errors).length > 0) {
    let nextErrors: Record<string, string> | null = null
    for (const id of Object.keys(errors)) {
      const nextVersion = nextVersions.get(id)
      const prevVersion = previousVersions.get(id)
      if (nextVersion !== prevVersion) {
        nextErrors ??= { ...errors }
        delete nextErrors[id]
      }
    }
    if (nextErrors) errors = nextErrors
  }

  items = next
  loaded = true
  return next
}

export function getCachedBackgroundHtml(id: string, expectedVersion?: string | null): string | null {
  const requestVersion = expectedVersion ?? getBackgroundVersion(id)
  const cached = htmlCache.get(id)
  if (cached && requestVersion !== null && cached.version === requestVersion) return cached.html
  return null
}

export async function readBackgroundHtml(id: string, expectedVersion?: string | null): Promise<string> {
  const requestVersion = expectedVersion ?? getBackgroundVersion(id)
  const cached = getCachedBackgroundHtml(id, requestVersion)
  if (cached !== null) return cached
  const content = await backend.backgrounds.read(id)
  if (requestVersion !== null && getBackgroundVersion(id) === requestVersion) {
    htmlCache.set(id, { version: requestVersion, html: content.html })
  }
  return content.html
}

/**
 * Resolves the active background ID for a chat given the user's setting, discovered files,
 * error state, and the chat's stable seed key (for per-chat Random mode).
 */
export function resolveBackgroundForChat(seedKey: string | null): string {
  const setting = getBackgroundSetting()
  if (setting === NONE_BACKGROUND || setting === DEFAULT_BACKGROUND) return setting
  if (setting === RANDOM_BACKGROUND) {
    if (!seedKey) return NONE_BACKGROUND
    if (!loaded) return NONE_BACKGROUND
    const validIds = items.map((item) => item.id).filter((id) => !errors[id])
    return pickRandomBackground(seedKey, validIds)
  }
  if (!loaded) return NONE_BACKGROUND
  if (errors[setting] || !items.some((item) => item.id === setting)) {
    return DEFAULT_BACKGROUND
  }
  return setting
}
