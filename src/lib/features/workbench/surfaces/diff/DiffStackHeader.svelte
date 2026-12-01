<!--
  @component
  One file's header row in a diff stack. DiffStack mounts it outside the component tree, into the
  renderer's header slot, and drives it through the reactive `view` object.
-->

<script lang="ts">
  import { EyeIcon, SquareArrowOutUpRightIcon } from '@hugeicons/core-free-icons'
  import { DisclosureChevron } from '$lib/components/ui/disclosure-chevron'
  import { IconButton } from '$lib/components/ui/button'
  import { gitStatusMeta } from '$lib/features/git/gitStatus'
  import { openOwnedPath } from '$lib/features/workbench/links/openLink'
  import { openCommitSnapshot, openStashSnapshot } from '$lib/features/workbench/surfaces/diff/service.svelte'
  import { openTextFile } from '$lib/features/workbench/surfaces/text/service.svelte'
  import FileIcon from '$lib/icons/FileIcon.svelte'
  import Icon, { type IconData } from '$lib/icons/Icon.svelte'
  import type { FileDiff } from '$lib/types/backend'

  export interface DiffStackHeaderView {
    file: FileDiff
    collapsed: boolean
    /** Why the file has no body ("Binary file"), when it has none. */
    note: string | null
  }

  let {
    view,
    onToggle,
    folderPath,
    sessionId = null,
    commitHash = null,
    stashIndex = null
  }: {
    view: DiffStackHeaderView
    onToggle: (path: string) => void
    folderPath?: string
    sessionId?: string | null
    commitHash?: string | null
    stashIndex?: number | null
  } = $props()

  const file = $derived(view.file)
  const status = $derived(gitStatusMeta(file.status))

  function openInEditor() {
    if (!folderPath) return
    if (sessionId) void openOwnedPath(file.path, undefined, { folderPath, sessionId })
    else void openTextFile(folderPath, file.path)
  }
</script>

{#snippet headerAction(icon: IconData, label: string, onclick: () => void)}
  <IconButton tooltip={label} class="rounded hover:bg-accent/15 hover:text-fg" {onclick}>
    <Icon {icon} size={12} />
  </IconButton>
{/snippet}

<div class="flex h-7 w-full items-center border-b border-edge/50 bg-raised font-sans">
  <button
    class="flex h-full min-w-0 flex-1 items-center gap-2 px-3 text-left hover:bg-overlay focus-visible:shadow-focus-ring focus-visible:outline-none"
    aria-expanded={!view.collapsed}
    onclick={() => onToggle(file.path)}
  >
    <DisclosureChevron open={!view.collapsed} size={12} class="text-muted" />
    <span class="text-2xs font-bold {status.color}" title={status.label}>{status.letter}</span>
    <FileIcon filename={file.path} size={13} />
    <span class="min-w-0 truncate font-mono text-sm text-fg">
      {#if file.oldPath}<span class="text-muted">{file.oldPath} → </span>{/if}{file.path}
    </span>
    {#if view.note}
      <span class="shrink-0 text-2xs text-subtle">{view.note}</span>
    {/if}
    <span class="ml-auto shrink-0 font-mono text-2xs">
      {#if (file.additions ?? 0) > 0}<span class="text-success">+{file.additions}</span>{/if}
      {#if (file.deletions ?? 0) > 0}<span class="ml-1 text-danger">-{file.deletions}</span>{/if}
    </span>
  </button>
  {#if folderPath}
    <div class="flex shrink-0 items-center gap-0.5 pr-2">
      {#if commitHash}
        {@render headerAction(
          EyeIcon,
          'View at commit',
          () => void openCommitSnapshot(folderPath, file.path, commitHash)
        )}
      {:else if stashIndex != null}
        {@render headerAction(
          EyeIcon,
          'View in stash',
          () => void openStashSnapshot(folderPath, file.path, stashIndex)
        )}
      {/if}
      {#if commitHash || stashIndex != null}
        {#if file.status !== 'deleted'}
          {@render headerAction(SquareArrowOutUpRightIcon, 'Open current file', openInEditor)}
        {/if}
      {:else}
        {@render headerAction(SquareArrowOutUpRightIcon, 'Open in editor', openInEditor)}
      {/if}
    </div>
  {/if}
</div>
