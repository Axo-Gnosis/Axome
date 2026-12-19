<script lang="ts">
  import { Button } from '$lib/components/ui/button'
  import { DisclosureChevron } from '$lib/components/ui/disclosure-chevron'
  import { NetLineChange } from '$lib/components/ui/net-line-change'
  import { changeDisplayPath, changeOpens, chatDiffFiles, summarizeChanges } from '$lib/features/chat/changes'
  import { ChangeNotes } from '$lib/features/chat/elements/change-notes'
  import { formatCount } from '$lib/features/chat/format'
  import { partsText } from '$lib/features/chat/parts/parts'
  import type { Turn } from '$lib/features/chat/turns'
  import GitStatusBadge from '$lib/features/git/GitStatusBadge.svelte'
  import { openOwnedPath } from '$lib/features/workbench/links/openLink'
  import { openChatDiff } from '$lib/features/workbench/surfaces/diff/service.svelte'
  import FileIcon from '$lib/icons/FileIcon.svelte'
  import type { ChatFileChange } from '$lib/types/backend'
  import { disclose } from './disclose'
  import { getTranscriptRowMemory } from './rowMemory.svelte'

  let {
    turn,
    files,
    folderPath,
    sessionId
  }: {
    turn: Turn
    /** Net per-file changes the turn caused anywhere in the session tree. */
    files: ChatFileChange[]
    folderPath: string
    sessionId: string | null
  } = $props()

  const label = $derived.by(() => {
    const prompt = turn.user ? partsText(turn.user.body.parts).replace(/\s+/g, ' ').trim() : ''
    if (!prompt) return 'Turn Changes'
    return prompt.length > 28 ? `${prompt.slice(0, 27)}…` : prompt
  })
  const summary = $derived(summarizeChanges(files))

  const memory = getTranscriptRowMemory()
  const openKey = $derived(`turn-changes:${turn.id}`)
  const open = $derived(memory.get(openKey, false))

  function review(initialFile: string | null) {
    if (!sessionId) return
    openChatDiff(folderPath, sessionId, turn.id, label, chatDiffFiles(files, folderPath, sessionId), initialFile)
  }

  /** The diff at this file, or the file itself when there is nothing to diff. */
  function openFile(file: ChatFileChange) {
    if (!sessionId) return
    const opens = changeOpens(file)
    if (opens === 'diff') review(changeDisplayPath(file, folderPath, sessionId))
    else if (opens === 'file') void openOwnedPath(file.path, undefined, { folderPath, sessionId })
  }
</script>

{#if files.length > 0}
  <div data-slot="turn-changes-card" class="overflow-hidden rounded-lg border border-edge bg-surface">
    <div class="flex min-w-0 items-center gap-2 px-3 py-1.5">
      <button
        type="button"
        aria-expanded={open}
        onclick={() => memory.set(openKey, !open, false)}
        class="flex min-w-0 flex-1 cursor-pointer items-center gap-2 rounded text-left text-sm text-fg transition-colors hover:text-bright focus-visible:shadow-focus-ring focus-visible:outline-none"
      >
        <DisclosureChevron {open} size={14} class="text-muted" />
        <span class="truncate font-medium">{formatCount(files.length, 'file')} changed</span>
        <span class="flex shrink-0 items-center gap-1.5 font-mono text-xs tabular-nums">
          {#if summary.additions > 0}<span class="text-success">+{summary.additions}</span>{/if}
          {#if summary.deletions > 0}<span class="text-danger">−{summary.deletions}</span>{/if}
          {#if summary.hasUnknownCounts}<span class="text-subtle">…</span>{/if}
        </span>
      </button>
      {#if sessionId}
        <Button type="button" variant="outline" size="xs" onclick={() => review(null)}>Review</Button>
      {/if}
    </div>
    {#if summary.unfinished > 0}
      <p class="px-3 pb-2 text-xs text-warning">
        {summary.unfinished === 1 ? '1 from an unfinished call' : `${summary.unfinished} from unfinished calls`}
      </p>
    {/if}
    {#if open}
      <div
        data-disclose
        transition:disclose
        class="flex flex-col divide-y divide-edge/50 border-t border-edge bg-ground"
      >
        {#each files as file (file.key)}
          {@const displayPath = changeDisplayPath(file, folderPath, sessionId)}
          <button
            type="button"
            disabled={!sessionId || changeOpens(file) === null}
            onclick={() => openFile(file)}
            class="flex w-full min-w-0 cursor-pointer items-center gap-2 px-3 py-1.5 text-left hover:bg-surface focus-visible:shadow-focus-ring focus-visible:outline-none disabled:cursor-default"
          >
            <GitStatusBadge status={file.status} class="pr-0 text-2xs" />
            <FileIcon filename={displayPath} size={13} />
            <span class="min-w-0 flex-1 truncate font-mono text-xs text-fg" title={displayPath}>{displayPath}</span>
            <ChangeNotes {file} />
            {#if file.additions !== null && file.deletions !== null}
              <NetLineChange added={file.additions} removed={file.deletions} split class="text-2xs" />
            {/if}
          </button>
        {/each}
      </div>
    {/if}
  </div>
{/if}
