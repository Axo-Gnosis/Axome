import { backend } from '$lib/api/backend'
import { onRepoRefresh, onRepoWarm, refreshLoadedRepositories } from '$lib/features/git/state.svelte'
import { createFolderKeyedStore } from '$lib/state/folderKeyedStore.svelte'
import type { GitWorktreeList } from '$lib/types/backend'
import { getErrorMessage } from '$lib/utils/client-error'
import { isPathWithin } from '$lib/utils/paths'

interface WorktreeEntry {
  inventory: GitWorktreeList | null
  loading: boolean
  error: string | null
  preview?: boolean
}

const store = createFolderKeyedStore<WorktreeEntry>()
const inFlight = new Map<string, Promise<GitWorktreeList | null>>()
const requests = new Map<string, number>()

export const byFolder = { get: store.get }

export function releaseWorktreeFolder(folderPath: string): void {
  store.delete(folderPath)
  inFlight.delete(folderPath)
  requests.delete(folderPath)
}

/** Show the last inventory as a preview; activation's warm pass reads the fresh one. */
export function restoreWorktrees(folderPath: string, inventory: GitWorktreeList) {
  store.set(folderPath, { inventory, loading: true, error: null, preview: true })
}

/** Join a read in flight; otherwise read unless a fresh inventory is loaded. */
export async function loadFor(folderPath: string): Promise<void> {
  const pending = inFlight.get(folderPath)
  if (pending) await pending
  else if (!store.has(folderPath) || store.get(folderPath)?.preview) await refreshWorktrees(folderPath)
}

/** Latest request wins, including a refresh that overtakes an older inventory read. */
export function refreshWorktrees(folderPath: string): Promise<GitWorktreeList | null> {
  const generation = store.generation(folderPath)
  const request = (requests.get(folderPath) ?? 0) + 1
  requests.set(folderPath, request)
  const current = store.get(folderPath)
  store.set(folderPath, {
    inventory: current?.inventory ?? null,
    loading: true,
    error: null,
    preview: current?.preview
  })
  let pending: Promise<GitWorktreeList | null>
  pending = backend.git
    .listWorktrees(folderPath)
    .then(
      (inventory) => {
        if (store.generation(folderPath) !== generation || requests.get(folderPath) !== request) return null
        store.set(folderPath, { inventory, loading: false, error: null })
        return inventory
      },
      (error: unknown) => {
        if (store.generation(folderPath) === generation && requests.get(folderPath) === request) {
          store.set(folderPath, {
            inventory: current?.preview ? null : (current?.inventory ?? null),
            loading: false,
            error: getErrorMessage(error)
          })
        }
        return null
      }
    )
    .finally(() => {
      if (inFlight.get(folderPath) === pending) inFlight.delete(folderPath)
    })
  inFlight.set(folderPath, pending)
  return pending
}

onRepoRefresh((folderPath) => (store.has(folderPath) ? refreshWorktrees(folderPath).then(() => {}) : undefined))
onRepoWarm(loadFor)

/** Resolves once every loaded view of this repository has a current inventory,
 * so a removed worktree's row is gone before the caller reports success. */
export async function refreshWorktreeRepository(inventory: GitWorktreeList): Promise<void> {
  const affects = (folderPath: string) =>
    inventory.worktrees.some((worktree) => isPathWithin(worktree.path, folderPath)) ||
    store.get(folderPath)?.inventory?.commonDir === inventory.commonDir
  // Loaded repositories re-read their inventory through the hook above; read the rest here.
  const repos = refreshLoadedRepositories(affects)
  await Promise.all([
    ...repos.values(),
    ...[...store.keys()].filter((folderPath) => affects(folderPath) && !repos.has(folderPath)).map(refreshWorktrees)
  ])
}

export function forgetWorktree(rootPath: string): void {
  for (const folderPath of store.keys()) {
    if (isPathWithin(rootPath, folderPath)) {
      releaseWorktreeFolder(folderPath)
      continue
    }
    const inventory = store.get(folderPath)?.inventory
    if (!inventory?.worktrees.some((row) => row.path === rootPath)) continue
    // An older read or a failed follow-up must not bring back the removed checkout.
    requests.set(folderPath, (requests.get(folderPath) ?? 0) + 1)
    inFlight.delete(folderPath)
    const worktrees = inventory.worktrees.filter((row) => row.path !== rootPath)
    store.patch(folderPath, { inventory: { ...inventory, worktrees }, loading: false })
  }
}
