<script lang="ts">
  import { Button, iconButtonVariants } from '$lib/components/ui/button'
  import * as ContextMenu from '$lib/components/ui/context-menu'
  import * as DropdownMenu from '$lib/components/ui/dropdown-menu'
  import { sidebarRowVariants } from '$lib/components/ui/sidebar-row'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import { createTag, deleteRemoteTag, deleteTag, pushTag } from '$lib/features/git/actions.svelte'
  import { checkoutRef } from '$lib/features/git/actions.svelte'
  import { openGitDialog } from './dialogs/host.svelte'
  import { getGitSummary, getTags, isTagPreview, loadTags } from '$lib/features/git/state.svelte'
  import { openCommitDiff, openRangeDiff } from '$lib/features/workbench/surfaces/diff/service.svelte'
  import {
    CloudUploadIcon,
    CopyIcon,
    FolderOpenIcon,
    GitBranchIcon,
    GitCommitHorizontalIcon,
    GitCompareIcon,
    MoreHorizontalIcon,
    PlusIcon,
    Tag01Icon
  } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import { formatFullDate, timeAgo } from '$lib/utils/date'
  import { copyToClipboard } from '$lib/utils/clipboard'

  let { folderPath }: { folderPath: string } = $props()

  let tags = $derived(getTags(folderPath))
  let summary = $derived(getGitSummary(folderPath))

  $effect(() => {
    void loadTags(folderPath)
  })
</script>

<div
  data-slot="git-tags"
  class="flex h-full min-h-0 flex-col overflow-hidden text-base"
  inert={isTagPreview(folderPath)}
>
  <div class="flex shrink-0 items-center gap-1.5 border-b border-edge px-2 py-1.5">
    <Button
      size="sm"
      variant="ghost"
      disabled={summary?.unborn}
      onclick={() => void createTag(folderPath, 'HEAD', 'HEAD')}
    >
      <Icon icon={PlusIcon} size={14} />
      Create
    </Button>
    <div class="flex-1"></div>
    <DropdownMenu.Root>
      <DropdownMenu.Trigger class={iconButtonVariants()} aria-label="Tag Actions">
        <Icon icon={MoreHorizontalIcon} size={13} />
      </DropdownMenu.Trigger>
      <DropdownMenu.Content align="end">
        <DropdownMenu.Item onSelect={() => void pushTag(folderPath, null)}>
          <Icon icon={CloudUploadIcon} size={14} />
          <span>Push All Tags…</span>
        </DropdownMenu.Item>
      </DropdownMenu.Content>
    </DropdownMenu.Root>
  </div>

  <div class="min-h-0 flex-1 overflow-y-auto">
    {#if tags === null}
      <div class="px-2.5 py-2 text-sm text-subtle" role="status">Loading tags…</div>
    {:else if tags.length === 0}
      <div class="px-2.5 py-2 text-sm text-subtle">No tags.</div>
    {:else}
      <Tooltip.Provider delayDuration={400} skipDelayDuration={100}>
        {#each tags as tag (tag.name)}
          <ContextMenu.Root>
            <ContextMenu.Trigger class="contents">
              <Tooltip.Root>
                <Tooltip.Trigger
                  type="button"
                  data-slot="tag-row"
                  class={sidebarRowVariants({ density: 'compact' })}
                  onclick={() => void openCommitDiff(folderPath, tag.hash, tag.shortHash, tag.subject)}
                >
                  <Icon icon={Tag01Icon} size={12} class="shrink-0 text-muted" />
                  <span class="min-w-0 flex-1 truncate font-mono">{tag.name}</span>
                  <span class="shrink-0 font-mono text-2xs text-subtle">{tag.shortHash}</span>
                  <span class="shrink-0 font-mono text-2xs text-subtle">{timeAgo(tag.date)}</span>
                </Tooltip.Trigger>
                <Tooltip.Content side="right" align="center" class="max-w-80 space-y-1">
                  <p class="text-sm leading-snug text-fg">{tag.subject}</p>
                  <div class="text-xs text-muted">{tag.annotated ? 'Annotated' : 'Lightweight'}</div>
                  <div class="text-xs text-subtle">{formatFullDate(tag.date)}</div>
                </Tooltip.Content>
              </Tooltip.Root>
            </ContextMenu.Trigger>
            <ContextMenu.Content>
              <ContextMenu.Item onSelect={() => void openCommitDiff(folderPath, tag.hash, tag.shortHash, tag.subject)}>
                <Icon icon={GitCommitHorizontalIcon} size={14} />
                <span>Open Changes</span>
              </ContextMenu.Item>
              <ContextMenu.Item
                onSelect={() => void checkoutRef(folderPath, { kind: 'detached', rev: tag.name, label: tag.name })}
              >
                <Icon icon={GitCommitHorizontalIcon} size={14} />
                <span>Checkout (Detached)</span>
              </ContextMenu.Item>
              <ContextMenu.Separator />
              <ContextMenu.Item onSelect={() => openGitDialog({ kind: 'create_branch', folderPath, base: tag.name })}>
                <Icon icon={GitBranchIcon} size={14} />
                <span>Create Branch…</span>
              </ContextMenu.Item>
              <ContextMenu.Item
                onSelect={() =>
                  openGitDialog({
                    kind: 'create_worktree',
                    folderPath,
                    checkout: { kind: 'new_branch', name: '', base: tag.name }
                  })}
              >
                <Icon icon={FolderOpenIcon} size={14} />
                <span>Create Worktree…</span>
              </ContextMenu.Item>
              <ContextMenu.Separator />
              <ContextMenu.Item
                onSelect={() =>
                  void openRangeDiff(folderPath, { rev: tag.name, label: tag.name }, { rev: 'HEAD', label: 'HEAD' })}
              >
                <Icon icon={GitCompareIcon} size={14} />
                <span>Compare with HEAD</span>
              </ContextMenu.Item>
              <ContextMenu.Item
                onSelect={() => void openRangeDiff(folderPath, { rev: tag.name, label: tag.name }, null)}
              >
                <Icon icon={GitCompareIcon} size={14} />
                <span>Compare with Working Tree</span>
              </ContextMenu.Item>
              <ContextMenu.Separator />
              <ContextMenu.Item onSelect={() => void pushTag(folderPath, tag.name)}>
                <Icon icon={CloudUploadIcon} size={14} />
                <span>Push Tag…</span>
              </ContextMenu.Item>
              <ContextMenu.Item destructive onSelect={() => void deleteTag(folderPath, tag.name)}>
                <Icon icon={Tag01Icon} size={14} />
                <span>Delete Tag…</span>
              </ContextMenu.Item>
              <ContextMenu.Item destructive onSelect={() => void deleteRemoteTag(folderPath, tag.name)}>
                <Icon icon={Tag01Icon} size={14} />
                <span>Delete Tag from Remote…</span>
              </ContextMenu.Item>
              <ContextMenu.Separator />
              <ContextMenu.Item onSelect={() => void copyToClipboard(tag.name, 'Copy tag name failed')}>
                <Icon icon={CopyIcon} size={14} />
                <span>Copy Tag Name</span>
              </ContextMenu.Item>
              <ContextMenu.Item onSelect={() => void copyToClipboard(tag.hash, 'Copy commit hash failed')}>
                <Icon icon={CopyIcon} size={14} />
                <span>Copy Commit Hash</span>
              </ContextMenu.Item>
            </ContextMenu.Content>
          </ContextMenu.Root>
        {/each}
      </Tooltip.Provider>
    {/if}
  </div>
</div>
