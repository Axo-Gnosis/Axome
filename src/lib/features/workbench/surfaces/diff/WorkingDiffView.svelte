<script lang="ts">
  // Working-tree (staged or unstaged) diff. The file list is the git store's summary, so it is
  // already loaded and already current; only the bodies are fetched here.
  import { workingDiffFiles } from '$lib/features/git/gitStatus'
  import { getGitRevision, getGitSummary } from '$lib/features/git/state.svelte'
  import DiffStack from '$lib/features/workbench/surfaces/diff/DiffStack.svelte'
  import { gitDiffSource } from '$lib/features/workbench/surfaces/diff/diffSource'

  let {
    folderPath,
    staged,
    scopePath = null,
    revealNonce = 0,
    initialFile = null
  }: {
    folderPath: string
    staged: boolean
    scopePath?: string | null
    revealNonce?: number
    initialFile?: string | null
  } = $props()

  const summary = $derived(getGitSummary(folderPath))
  const files = $derived(workingDiffFiles(summary, staged, scopePath))
  const source = $derived(gitDiffSource(folderPath, { kind: 'working', staged }, scopePath))
  // The revision catches edits that leave every count unchanged.
  const refreshKey = $derived(String(getGitRevision(folderPath)))
</script>

<DiffStack
  {files}
  {source}
  {refreshKey}
  loading={summary === null}
  {initialFile}
  scrollNonce={revealNonce}
  label={scopePath ? scopePath : staged ? 'Staged' : 'Changes'}
  {folderPath}
  workingStaged={staged}
/>
