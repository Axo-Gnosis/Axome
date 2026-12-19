import { snapshotFileTree, warmFileTree } from '$lib/features/files/explorer.svelte'
import { byFolder as branches, restoreBranches } from '$lib/features/git/branches.svelte'
import { activateGitFolder, snapshotGit } from '$lib/features/git/state.svelte'
import { byFolder as worktrees, restoreWorktrees } from '$lib/features/git/worktrees.svelte'
import { getNotes, warmNotes } from '$lib/features/notes/state.svelte'

// Last results only. Never hold a claim, watcher, poller, draft, pending RPC
// or mounted component for an inactive project. Keys include the remote host.
const MAX_RECENT = 8
const recent = new Map<string, ReturnType<typeof snapshot>>()

function snapshot(path: string) {
  return {
    files: snapshotFileTree(path),
    git: snapshotGit(path),
    branches: branches.get(path),
    worktrees: worktrees.get(path)?.inventory,
    notes: getNotes(path)
  }
}

export function rememberSidebar(path: string): void {
  recent.delete(path)
  recent.set(path, snapshot(path))
  if (recent.size > MAX_RECENT) recent.delete(recent.keys().next().value!)
}

export function forgetSidebars(matches: (path: string) => boolean): void {
  for (const path of recent.keys()) if (matches(path)) recent.delete(path)
}

/** Called before panel mount, only after this client has claimed the project. */
export function activateSidebar(path: string): () => void {
  const cached = recent.get(path)
  recent.delete(path)
  // Replay Git previews first: activation's warm pass is the only reader of these lists.
  if (cached?.branches) restoreBranches(path, cached.branches)
  if (cached?.worktrees) restoreWorktrees(path, cached.worktrees)
  const deactivate = activateGitFolder(path, cached?.git)
  warmFileTree(path, cached?.files)
  if (cached?.notes.length) warmNotes(path, cached.notes)
  return deactivate
}
