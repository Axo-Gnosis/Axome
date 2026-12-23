// How diffs render: unified or split, wrapped or scrolled. Remembered per machine.
const STORAGE_KEY = 'axome:diff-view:v1'

interface Prefs {
  sideBySide: boolean
  wrap: boolean
}

function load(): Prefs {
  const defaults: Prefs = { sideBySide: false, wrap: true }
  try {
    const raw = globalThis.localStorage?.getItem(STORAGE_KEY)
    if (!raw) return defaults
    const stored = JSON.parse(raw) as Partial<Record<keyof Prefs, unknown>> | null
    return {
      sideBySide: typeof stored?.sideBySide === 'boolean' ? stored.sideBySide : defaults.sideBySide,
      wrap: typeof stored?.wrap === 'boolean' ? stored.wrap : defaults.wrap
    }
  } catch {
    // Storage is optional.
    return defaults
  }
}

const prefs = $state<Prefs>(load())

function save(): void {
  try {
    globalThis.localStorage?.setItem(STORAGE_KEY, JSON.stringify(prefs))
  } catch {
    // Diffs still work without storage.
  }
}

export function isDiffSideBySide(): boolean {
  return prefs.sideBySide
}

export function setDiffSideBySide(value: boolean): void {
  prefs.sideBySide = value
  save()
}

export function isDiffWrapped(): boolean {
  return prefs.wrap
}

export function setDiffWrapped(value: boolean): void {
  prefs.wrap = value
  save()
}
