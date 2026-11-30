import { backend } from '$lib/api/backend'

/** One lookup for the selected chat folder. `undefined` means not yet loaded. */
export function useFolderMemoryBank(getFolder: () => string | null): () => string | null | undefined {
  const folder = $derived(getFolder())
  let loaded = $state.raw<{ folder: string; bank: string | null } | null>(null)

  $effect(() => {
    const path = folder
    loaded = null
    if (path === null) return

    let stale = false
    const finish = (bank: string | null) => {
      if (!stale && folder === path) loaded = { folder: path, bank }
    }
    void backend.memory.folder(path).then(finish, () => finish(null))
    return () => {
      stale = true
    }
  })

  return () => (loaded?.folder === folder ? loaded?.bank : undefined)
}
