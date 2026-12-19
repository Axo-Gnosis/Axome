export function storage(): Storage {
  const entries = new Map<string, string>()
  return {
    get length() {
      return entries.size
    },
    key: (index) => [...entries.keys()][index] ?? null,
    getItem: (key) => entries.get(key) ?? null,
    setItem: (key, value) => void entries.set(key, value),
    removeItem: (key) => void entries.delete(key),
    clear: () => entries.clear()
  }
}

const storageNames = ['localStorage', 'sessionStorage'] as const

export function useStorage(name: (typeof storageNames)[number], value: Storage): void {
  Object.defineProperty(globalThis, name, { configurable: true, value })
}

/** Install a fresh window for one test and return its cleanup. */
export function useScratchStorage(): () => void {
  const descriptors = storageNames.map((name) => Object.getOwnPropertyDescriptor(globalThis, name))
  for (const name of storageNames) useStorage(name, storage())
  return () =>
    storageNames.forEach((name, index) => {
      const descriptor = descriptors[index]
      if (descriptor) Object.defineProperty(globalThis, name, descriptor)
      else Reflect.deleteProperty(globalThis, name)
    })
}
