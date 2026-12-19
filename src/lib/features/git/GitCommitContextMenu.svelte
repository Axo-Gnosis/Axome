<!--
  @component
  GitCommitContextMenu: one shared commit menu for a list of GitCommitRows.
  The right-clicked row is found through its `data-commit-hash` attribute;
  clicks outside a row leave the menu closed.

  @param folderPath - repository for commit actions.
  @param resolve - looks up the commit for a row hash.
  @param class - classes for the trigger element wrapping the rows.
-->

<script lang="ts">
  import type { Snippet } from 'svelte'
  import type { CommitDetails } from './commitDetails'
  import * as ContextMenu from '$lib/components/ui/context-menu'
  import { cherryPickCommit, createTag, deleteTag, resetToCommit, revertCommit } from '$lib/features/git/actions.svelte'
  import { checkoutRef } from '$lib/features/git/actions.svelte'
  import { openGitDialog } from './dialogs/host.svelte'
  import { localNameForRemoteRef } from '$lib/features/git/gitRefs'
  import { getGitSummary } from '$lib/features/git/state.svelte'
  import { openCommitDiff, openRangeDiff } from '$lib/features/workbench/surfaces/diff/service.svelte'
  import {
    CherryIcon,
    CloudIcon,
    CopyIcon,
    FolderOpenIcon,
    GitBranchIcon,
    GitCommitHorizontalIcon,
    GitCompareIcon,
    UndoIcon,
    Tag01Icon,
    Delete02Icon,
    Undo02Icon
  } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import type { GitRef, GraphCommit } from '$lib/types/backend'
  import { copyToClipboard } from '$lib/utils/clipboard'

  let {
    folderPath,
    details,
    resolve,
    class: className,
    children
  }: {
    folderPath: string
    details: CommitDetails
    resolve: (hash: string) => GraphCommit | undefined
    class?: string
    children: Snippet
  } = $props()

  let paused = $derived(getGitSummary(folderPath)?.operation != null)

  // Last commit row that took a pointer-down or context-menu event; kept after the menu closes.
  let target = $state<GraphCommit | null>(null)
  // Whether the latest pointer/context event landed on a commit row. Read
  // synchronously by the trigger's `disabled` prop before bits-ui opens.
  let onRow = $state(false)

  function onResetTarget(event: Event) {
    const hash = (event.target as Element | null)?.closest<HTMLElement>('[data-commit-hash]')?.dataset.commitHash
    const commit = hash ? resolve(hash) : undefined
    onRow = commit !== undefined
    if (commit) target = commit
  }

  function checkout(ref: GitRef) {
    void checkoutRef(
      folderPath,
      ref.kind === 'branch'
        ? { kind: 'branch', name: ref.name }
        : ref.kind === 'remote_branch'
          ? { kind: 'remote', remoteName: ref.name, localName: localNameForRemoteRef(ref.name) }
          : { kind: 'detached', rev: ref.name, label: ref.name }
    )
  }

  async function copyCommitMessage(commit: GraphCommit) {
    let text = commit.message
    try {
      const detail = await details.load(commit.hash)
      if (detail) {
        const body = detail.body.trim()
        text = body ? `${detail.message}\n\n${body}` : detail.message
      }
    } catch (e) {
      console.error('Commit detail failed; copying subject only:', e)
    }
    await copyToClipboard(text, 'Copy commit message failed')
  }
</script>

<ContextMenu.Root>
  <ContextMenu.Trigger
    class={className}
    disabled={!onRow}
    oncontextmenucapture={onResetTarget}
    onpointerdowncapture={onResetTarget}
  >
    {@render children()}
  </ContextMenu.Trigger>
  <ContextMenu.Content>
    {#if target}
      {@render items(target)}
    {/if}
  </ContextMenu.Content>
</ContextMenu.Root>

{#snippet items(commit: GraphCommit)}
  {@const checkoutRefs = commit.refs.filter((ref) => ref.kind !== 'branch' || !ref.current)}
  {@const tagRefs = commit.refs.filter((ref) => ref.kind === 'tag')}
  <ContextMenu.Item onSelect={() => void openCommitDiff(folderPath, commit.hash, commit.short_hash, commit.message)}>
    <Icon icon={GitCommitHorizontalIcon} size={14} />
    <span>Open Changes</span>
  </ContextMenu.Item>
  <ContextMenu.Separator />
  {#if checkoutRefs.length > 0}
    <ContextMenu.Sub>
      <ContextMenu.SubTrigger disabled={paused}>
        <Icon icon={GitBranchIcon} size={14} />
        <span>Checkout</span>
      </ContextMenu.SubTrigger>
      <ContextMenu.SubContent>
        {#each checkoutRefs as ref (`${ref.kind}:${ref.name}`)}
          <ContextMenu.Item disabled={paused} onSelect={() => checkout(ref)}>
            {#if ref.kind === 'branch'}
              <Icon icon={GitBranchIcon} size={14} />
            {:else if ref.kind === 'remote_branch'}
              <Icon icon={CloudIcon} size={14} />
            {:else}
              <Icon icon={Tag01Icon} size={14} />
            {/if}
            <span>{ref.name}</span>
          </ContextMenu.Item>
        {/each}
      </ContextMenu.SubContent>
    </ContextMenu.Sub>
  {/if}
  <ContextMenu.Item
    disabled={paused}
    onSelect={() => void checkoutRef(folderPath, { kind: 'detached', rev: commit.hash, label: commit.short_hash })}
  >
    <Icon icon={GitCommitHorizontalIcon} size={14} />
    <span>Checkout (Detached)</span>
  </ContextMenu.Item>
  <ContextMenu.Separator />
  <ContextMenu.Item onSelect={() => openGitDialog({ kind: 'create_branch', folderPath, base: commit.short_hash })}>
    <Icon icon={GitBranchIcon} size={14} />
    <span>Create Branch…</span>
  </ContextMenu.Item>
  <ContextMenu.Item onSelect={() => void createTag(folderPath, commit.hash, commit.short_hash)}>
    <Icon icon={Tag01Icon} size={14} />
    <span>Create Tag…</span>
  </ContextMenu.Item>
  <ContextMenu.Item
    onSelect={() =>
      openGitDialog({
        kind: 'create_worktree',
        folderPath,
        checkout: { kind: 'new_branch', name: '', base: commit.hash }
      })}
  >
    <Icon icon={FolderOpenIcon} size={14} />
    <span>Create Worktree…</span>
  </ContextMenu.Item>
  <ContextMenu.Separator />
  <ContextMenu.Item disabled={paused} onSelect={() => void cherryPickCommit(folderPath, commit.hash)}>
    <Icon icon={CherryIcon} size={14} />
    <span>Cherry Pick</span>
  </ContextMenu.Item>
  <ContextMenu.Item disabled={paused} onSelect={() => void revertCommit(folderPath, commit.hash)}>
    <Icon icon={Undo02Icon} size={14} />
    <span>Revert</span>
  </ContextMenu.Item>
  <ContextMenu.Sub>
    <ContextMenu.SubTrigger disabled={paused}>
      <Icon icon={UndoIcon} size={14} />
      <span>Reset HEAD to Here</span>
    </ContextMenu.SubTrigger>
    <ContextMenu.SubContent>
      <ContextMenu.Item
        disabled={paused}
        onSelect={() => void resetToCommit(folderPath, commit.hash, commit.short_hash, 'soft')}
      >
        Soft: Keep Changes Staged
      </ContextMenu.Item>
      <ContextMenu.Item
        disabled={paused}
        onSelect={() => void resetToCommit(folderPath, commit.hash, commit.short_hash, 'mixed')}
      >
        Mixed: Keep Changes Unstaged
      </ContextMenu.Item>
      <ContextMenu.Item
        destructive
        disabled={paused}
        onSelect={() => void resetToCommit(folderPath, commit.hash, commit.short_hash, 'hard')}
      >
        Hard: Discard Changes
      </ContextMenu.Item>
    </ContextMenu.SubContent>
  </ContextMenu.Sub>
  <ContextMenu.Separator />
  <ContextMenu.Item
    onSelect={() =>
      void openRangeDiff(folderPath, { rev: commit.hash, label: commit.short_hash }, { rev: 'HEAD', label: 'HEAD' })}
  >
    <Icon icon={GitCompareIcon} size={14} />
    <span>Compare with HEAD</span>
  </ContextMenu.Item>
  <ContextMenu.Item
    onSelect={() => void openRangeDiff(folderPath, { rev: commit.hash, label: commit.short_hash }, null)}
  >
    <Icon icon={GitCompareIcon} size={14} />
    <span>Compare with Working Tree</span>
  </ContextMenu.Item>
  {#if tagRefs.length > 0}
    <ContextMenu.Sub>
      <ContextMenu.SubTrigger>
        <Icon icon={Delete02Icon} size={14} />
        <span>Delete Tag</span>
      </ContextMenu.SubTrigger>
      <ContextMenu.SubContent>
        {#each tagRefs as ref (ref.name)}
          <ContextMenu.Item destructive onSelect={() => void deleteTag(folderPath, ref.name)}>
            <Icon icon={Tag01Icon} size={14} />
            <span>{ref.name}</span>
          </ContextMenu.Item>
        {/each}
      </ContextMenu.SubContent>
    </ContextMenu.Sub>
  {/if}
  <ContextMenu.Separator />
  <ContextMenu.Item onSelect={() => void copyToClipboard(commit.hash, 'Copy commit hash failed')}>
    <Icon icon={CopyIcon} size={14} />
    <span>Copy Commit Hash</span>
  </ContextMenu.Item>
  <ContextMenu.Item onSelect={() => void copyCommitMessage(commit)}>
    <Icon icon={CopyIcon} size={14} />
    <span>Copy Commit Message</span>
  </ContextMenu.Item>
{/snippet}
