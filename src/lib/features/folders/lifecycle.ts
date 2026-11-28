// Cross-feature teardown for a folder that lost its last workbench tab.
// Every step is a no-op for folders that never populated its cache, and
// caches repopulate lazily when the folder is reopened.

import { backend } from '$lib/api/backend'
import { releaseChatModelsFolder } from '$lib/features/chat/models.svelte'
import { releaseChatSummariesFolder } from '$lib/features/chat/summaries.svelte'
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
import { releaseHarnessFolder } from '$lib/features/sessions/harnesses/state.svelte'
import { releaseSessionsFolder } from '$lib/features/sessions/state.svelte'
import { releaseShellFolder } from '$lib/features/shells/state.svelte'
import { releaseNixFolder } from '$lib/features/settings/state/nix.svelte'

/** Shared teardown; destructive operations propagate shutdown/release failures. */
export async function releaseFolder(folderPath: string, strict = false): Promise<void> {
  releaseGitFolder(folderPath)
  releaseGitTreeReveal(folderPath)
  releaseCommitFolder(folderPath)
  releaseBranchFolder(folderPath)
  releaseWorktreeFolder(folderPath)
  releaseNixFolder(folderPath)
  releaseNoteFolder(folderPath)
  releaseNotesNavigation(folderPath)
  releaseHarnessFolder(folderPath)
  releaseChatModelsFolder(folderPath)
  releaseChatSummariesFolder(folderPath)
  releaseSessionsFolder(folderPath)
  releaseShellFolder(folderPath)
  releaseFileTree(folderPath)
  releaseProjectFiles(folderPath)
  if (strict) {
    await releaseLspFolder(folderPath, true)
    await backend.folders.release(folderPath)
  } else {
    void releaseLspFolder(folderPath)
    await backend.folders.release(folderPath).catch((error) => console.warn('Folder release failed:', error))
  }
}
