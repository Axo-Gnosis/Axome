import { backend } from '$lib/api/backend'

interface PrefsRead<T> {
  loaded: boolean
  pending?: Promise<boolean>
  edits?: Partial<T>
}

/** Load one snapshot per folder lifetime, leaving failed reads eligible for retry. */
export function createGitPrefs<T extends object>(
  keyFor: (folderPath: string) => string,
  decode: (value: unknown) => T,
  apply: (folderPath: string, prefs: T) => void
) {
  const reads = new Map<string, PrefsRead<T>>()

  function readFor(folderPath: string): PrefsRead<T> {
    let read = reads.get(folderPath)
    if (!read) {
      read = { loaded: false }
      reads.set(folderPath, read)
    }
    return read
  }

  async function persist(folderPath: string, prefs: T): Promise<void> {
    try {
      await backend.app.statePut(keyFor(folderPath), JSON.stringify(prefs))
    } catch (error) {
      console.error('Failed to persist Git preferences:', error)
    }
  }

  function load(folderPath: string): Promise<boolean> {
    const read = readFor(folderPath)
    if (read.loaded) return Promise.resolve(true)
    return (read.pending ??= (async () => {
      const raw = await backend.app.stateGet(keyFor(folderPath))
      if (reads.get(folderPath) !== read) return false
      let value: unknown = null
      if (raw !== null) {
        try {
          value = JSON.parse(raw)
        } catch {
          // A successful read of invalid data uses defaults, just like an absent value.
        }
      }
      const prefs = { ...decode(value), ...read.edits }
      apply(folderPath, prefs)
      read.loaded = true
      if (read.edits) {
        read.edits = undefined
        void persist(folderPath, prefs)
      }
      return true
    })().finally(() => {
      read.pending = undefined
    }))
  }

  return {
    load,
    retry(folderPath: string): Promise<boolean> | undefined {
      if (reads.has(folderPath)) return load(folderPath)
    },
    edit(folderPath: string, patch: Partial<T>, current: T): void {
      const read = readFor(folderPath)
      if (read.loaded) void persist(folderPath, current)
      // Until the first successful read, writing the full snapshot would overwrite untouched settings with defaults.
      else read.edits = { ...read.edits, ...patch }
    },
    release(folderPath: string): void {
      reads.delete(folderPath)
    }
  }
}
