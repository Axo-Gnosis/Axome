import { backend } from '$lib/api/backend'
import { ResultCache } from './resultCache.svelte'

/** Recheck on each selection without dropping a known bank from the rail. */
export function useFolderMemoryBank(getFolder: () => string | null): () => string | null | undefined {
  const folder = $derived(getFolder())
  const banks = new ResultCache<string | null>(32)
  $effect(() => {
    const path = folder
    if (path !== null) void banks.load(path, () => backend.memory.folder(path).catch(() => null))
  })
  return () => (folder === null ? undefined : banks.get(folder))
}
