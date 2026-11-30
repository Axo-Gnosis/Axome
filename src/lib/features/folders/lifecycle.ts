// Drop this client's folder claim and feature caches on focus release or worktree teardown.
// This does not close retained items or stop host-owned work.

import { backend } from '$lib/api/backend'
import { releaseChatModelsFolder } from '$lib/features/chat/models.svelte'
import { releaseLspFolder } from '$lib/features/editor/lsp/registry'
import { releaseFileTree } from '$lib/features/files/explorer.svelte'
import { releaseProjectFiles } from '$lib/features/files/projectFiles.svelte'
import { releaseBranchFolder } from '$lib/features/git/branches.svelte'
import { releaseCommitFolder } from '$lib/features/git/commit.svelte'
import { releaseGitFolder } from '$lib/features/git/state.svelte'
import { releaseGitTreeReveal } from '$lib/features/git/treeReveal.svelte'
import { releaseWorktreeFolder } from '$lib/features/git/worktrees.svelte'
import { releaseNoteFolder } from '$lib/features/notes/state.svelte'
import { releaseNotesNavigation } from '$lib/features/notes/navigation.svelte'
import { releaseShellFolder } from '$lib/features/shells/state.svelte'
import { releaseNixFolder } from '$lib/features/settings/state/nix.svelte'

export async function releaseFolder(folderPath: string): Promise<void> {
  releaseGitFolder(folderPath)
  releaseGitTreeReveal(folderPath)
  releaseCommitFolder(folderPath)
  releaseBranchFolder(folderPath)
  releaseWorktreeFolder(folderPath)
  releaseNixFolder(folderPath)
  releaseNoteFolder(folderPath)
  releaseNotesNavigation(folderPath)
  releaseChatModelsFolder(folderPath)
  releaseShellFolder(folderPath)
  releaseFileTree(folderPath)
  releaseProjectFiles(folderPath)
  void releaseLspFolder(folderPath).catch((error) => console.warn('LSP release failed:', error))
  await backend.folders.release(folderPath)
}
