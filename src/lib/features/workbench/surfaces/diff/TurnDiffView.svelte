<script lang="ts">
  import { backend } from '$lib/api/backend'
  import type { TurnDiffSource } from '$lib/features/workbench/model'
  import DiffStack from '$lib/features/workbench/surfaces/diff/DiffStack.svelte'
  import { contentsBody, mapLimit, type DiffStackSource } from '$lib/features/workbench/surfaces/diff/diffSource'
  import type { DiffFileContent, FileDiff } from '$lib/types/backend'

  let {
    source,
    folderPath,
    initialFile = null
  }: {
    source: TurnDiffSource
    folderPath: string
    initialFile?: string | null
  } = $props()

  const files: FileDiff[] = $derived(
    source.files.map((file) => ({
      path: file.path,
      oldPath: null,
      status: file.created ? 'added' : 'modified',
      additions: file.additions,
      deletions: file.deletions
    }))
  )
  const unfinished = $derived(source.files.filter((file) => file.unfinished).length)

  async function loadContents(entry: FileDiff): Promise<DiffFileContent> {
    const file = source.files.find((candidate) => candidate.path === entry.path)
    if (!file || file.binary || file.omitted) {
      return { oldContent: null, newContent: null, binary: true }
    }
    return backend.chat.turnDiffFile(folderPath, source.sessionId, file.beforeSha, file.afterSha)
  }

  // ponytail: one RPC per file up front; a batched turn-patch call belongs in axo's snapshot surface.
  const stackSource: DiffStackSource = {
    loadContents,
    loadBodies: async (list) =>
      new Map((await mapLimit(list, loadContents)).map((content, index) => [list[index].path, contentsBody(content)]))
  }
</script>

{#if unfinished > 0}
  <p class="px-3 py-2 text-xs text-warning">
    {unfinished === 1 ? '1 from an unfinished call' : `${unfinished} from unfinished calls`}
  </p>
{/if}
<DiffStack
  {files}
  source={stackSource}
  refreshKey={source.files.map((file) => `${file.beforeSha}:${file.afterSha}`).join('|')}
  {initialFile}
  scrollNonce={source.revealNonce}
  label={source.label}
  {folderPath}
  sessionId={source.sessionId}
/>
