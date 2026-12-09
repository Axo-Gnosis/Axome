<script lang="ts">
  import { backend } from '$lib/api/backend'
  import type { ChatDiffSource } from '$lib/features/workbench/model'
  import DiffStack from '$lib/features/workbench/surfaces/diff/DiffStack.svelte'
  import {
    contentsBody,
    mapLimit,
    type DiffBody,
    type DiffStackSource
  } from '$lib/features/workbench/surfaces/diff/diffSource'
  import type { DiffFileContent, FileDiff } from '$lib/types/backend'

  let {
    source,
    folderPath,
    initialFile = null
  }: {
    source: ChatDiffSource
    folderPath: string
    initialFile?: string | null
  } = $props()

  const files: FileDiff[] = $derived(
    source.files.map((file) => ({
      path: file.path,
      oldPath: null,
      status: file.status,
      additions: file.additions,
      deletions: file.deletions
    }))
  )
  const unfinished = $derived(source.files.filter((file) => file.unfinished).length)

  const REASONS = { binary: 'binary', tooLarge: 'too_large', noDiff: 'missing' } as const

  const byPath = $derived(new Map(source.files.map((file) => [file.path, file])))

  async function loadContents(entry: FileDiff): Promise<DiffFileContent> {
    const file = byPath.get(entry.path)
    // Rows with a note never reach here through loadBodies; a stale row has nothing to load.
    if (!file || file.note) return { oldContent: null, newContent: null, binary: true }
    return backend.chat.changeDiff(folderPath, file.before, file.after)
  }

  async function loadBody(entry: FileDiff): Promise<DiffBody> {
    const note = byPath.get(entry.path)?.note
    return note ? { kind: 'unavailable', reason: REASONS[note] } : contentsBody(await loadContents(entry))
  }

  // ponytail: one RPC per file up front; batch the blob reads if a large chat diff opens slowly
  const stackSource: DiffStackSource = {
    loadContents,
    loadBodies: async (list) => new Map((await mapLimit(list, loadBody)).map((body, index) => [list[index].path, body]))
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
  refreshKey={source.files.map((file) => `${file.before?.sha}:${file.after?.sha}`).join('|')}
  {initialFile}
  scrollNonce={source.revealNonce}
  label={source.label}
  {folderPath}
  sessionId={source.sessionId}
/>
