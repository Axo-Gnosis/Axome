<script lang="ts">
  import { backend } from '$lib/api/backend'
  import type { FileDiff } from '$lib/types/backend'
  import { parseStashMessage } from '$lib/features/git/gitRefs'
  import ChangedFilesTree from '$lib/features/git/ChangedFilesTree.svelte'
  import { openStashDiff } from '$lib/features/workbench/surfaces/diff/service.svelte'
  import { timeAgo, formatFullDate } from '$lib/utils/date'
  import { copyToClipboard } from '$lib/utils/clipboard'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import * as ContextMenu from '$lib/components/ui/context-menu'
  import * as DropdownMenu from '$lib/components/ui/dropdown-menu'
  import { Button, IconButton, iconButtonVariants } from '$lib/components/ui/button'
  import { sidebarRowVariants } from '$lib/components/ui/sidebar-row'
  import {
    Clock01Icon,
    CopyIcon,
    GitBranchIcon,
    GitCommitHorizontalIcon,
    MoreHorizontalIcon,
    PackageIcon,
    PackageOpenIcon,
    PlayIcon,
    Delete02Icon
  } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import { GRAPH_COLORS } from '$lib/features/git/graph'
  import {
    applyStash,
    branchFromStash,
    clearStashes,
    dropStash,
    popLatestStash,
    popStash,
    promptStash
  } from '$lib/features/git/actions.svelte'
  import { getGitSummary, getStashes, isStashPreview, loadStashes } from '$lib/features/git/state.svelte'

  let {
    folderPath,
    branchColorMap = new Map()
  }: {
    folderPath: string
    branchColorMap?: Map<string, string>
  } = $props()

  let stashes = $derived(getStashes(folderPath) ?? [])
  let summary = $derived(getGitSummary(folderPath))
  let expandedIndex = $state<number | null>(null)

  $effect(() => {
    void loadStashes(folderPath)
  })

  let expandedFiles = $state<FileDiff[] | null>(null)
  $effect(() => {
    const index = expandedIndex
    // Indices shift when stashes are pushed or dropped; reload when the list changes.
    void stashes
    expandedFiles = null
    if (index === null) return
    let stale = false
    backend.git.stashFiles(folderPath, index).then(
      (files) => {
        if (!stale) expandedFiles = files
      },
      () => {
        if (!stale) expandedFiles = []
      }
    )
    return () => {
      stale = true
    }
  })

  /** Look up a branch's color from the graph lane assignments. */
  function branchColor(branch: string): string {
    // Try exact match first, then check for origin/ prefix variants
    return (
      branchColorMap.get(branch) ??
      branchColorMap.get(`origin/${branch}`) ??
      branchColorMap.get(branch.replace(/^origin\//, '')) ??
      GRAPH_COLORS[0]
    )
  }

  function toggleStash(index: number) {
    if (expandedIndex === index) {
      expandedIndex = null
      return
    }
    expandedIndex = index
  }

  async function handlePop(index: number) {
    if (await popStash(folderPath, index)) expandedIndex = null
  }

  async function handleDrop(idx: number) {
    if ((await dropStash(folderPath, idx)) && expandedIndex === idx) expandedIndex = null
  }
</script>

<div
  data-slot="git-stashes"
  class="flex h-full min-h-0 flex-col overflow-hidden text-base"
  inert={isStashPreview(folderPath)}
>
  <div class="flex shrink-0 items-center gap-1.5 border-b border-edge px-2 py-1.5">
    <Button
      size="sm"
      variant="ghost"
      disabled={(summary?.staged_count ?? 0) + (summary?.unstaged_count ?? 0) === 0}
      onclick={() => void promptStash(folderPath, { kind: 'all', includeUntracked: false })}
    >
      <Icon icon={PackageIcon} size={14} />
      Stash…
    </Button>
    <div class="flex-1"></div>
    <DropdownMenu.Root>
      <DropdownMenu.Trigger class={iconButtonVariants()} aria-label="Stash Actions">
        <Icon icon={MoreHorizontalIcon} size={13} />
      </DropdownMenu.Trigger>
      <DropdownMenu.Content align="end">
        <DropdownMenu.Item
          disabled={(summary?.changes.length ?? 0) === 0}
          onSelect={() => void promptStash(folderPath, { kind: 'all', includeUntracked: true })}
        >
          <Icon icon={PackageIcon} size={14} />
          <span>Stash (Include Untracked)…</span>
        </DropdownMenu.Item>
        <DropdownMenu.Item
          disabled={(summary?.staged_count ?? 0) === 0}
          onSelect={() => void promptStash(folderPath, { kind: 'staged' })}
        >
          <Icon icon={PackageIcon} size={14} />
          <span>Stash Staged…</span>
        </DropdownMenu.Item>
        <DropdownMenu.Separator />
        <DropdownMenu.Item disabled={stashes.length === 0} onSelect={() => void applyStash(folderPath, 0)}>
          <Icon icon={PackageOpenIcon} size={14} />
          <span>Apply Latest Stash</span>
        </DropdownMenu.Item>
        <DropdownMenu.Item disabled={stashes.length === 0} onSelect={() => void popLatestStash(folderPath)}>
          <Icon icon={PlayIcon} size={14} />
          <span>Pop Latest Stash</span>
        </DropdownMenu.Item>
        <DropdownMenu.Separator />
        <DropdownMenu.Item destructive disabled={stashes.length === 0} onSelect={() => void clearStashes(folderPath)}>
          <Icon icon={Delete02Icon} size={14} />
          <span>Drop All Stashes…</span>
        </DropdownMenu.Item>
      </DropdownMenu.Content>
    </DropdownMenu.Root>
  </div>
  {#if stashes.length === 0}
    <div class="px-2.5 py-2 text-sm text-subtle">No stashes.</div>
  {:else}
    <Tooltip.Provider delayDuration={400} skipDelayDuration={100}>
      <div class="min-h-0 flex-1 overflow-y-auto">
        {#each stashes as stash (stash.index)}
          {@const isExpanded = expandedIndex === stash.index}
          {@const parsed = parseStashMessage(stash.message)}
          {@const color = parsed.branch ? branchColor(parsed.branch) : GRAPH_COLORS[0]}

          <ContextMenu.Root>
            <ContextMenu.Trigger class="contents">
              <!-- Row is a wrapping div so the action buttons can sit as siblings
               to the tooltip-triggering row button. Nesting <button>s inside
               <button>s breaks keyboard/pointer semantics. -->
              <div
                class="{sidebarRowVariants({ behavior: 'disclosure', density: 'compact', pressed: isExpanded })} group"
              >
                <Tooltip.Root>
                  <Tooltip.Trigger
                    class="flex h-full min-w-0 flex-1 cursor-pointer items-center gap-1.5 border-none bg-transparent px-0 text-left focus-visible:shadow-focus-ring focus-visible:outline-none"
                    aria-expanded={isExpanded}
                    onclick={() => toggleStash(stash.index)}
                  >
                    <span class="shrink-0 rounded bg-accent-bg px-1 py-px font-mono text-2xs text-accent">
                      {stash.index}
                    </span>
                    {#if parsed.branch}
                      <span
                        class="inline-flex max-w-24 shrink-0 items-center truncate rounded px-1 py-px font-mono text-2xs leading-tight"
                        style="background: color-mix(in srgb, {color} 20%, transparent); color: {color}"
                      >
                        {parsed.branch}
                      </span>
                    {/if}
                    <span class="min-w-0 flex-1 truncate text-sm text-fg">
                      {parsed.label}
                    </span>
                  </Tooltip.Trigger>
                  <Tooltip.Content class="max-w-80" sideOffset={6} side="right" align="center">
                    <div class="flex flex-col gap-2 py-0.5">
                      <div class="flex items-center gap-1 text-sm">
                        <Icon icon={Clock01Icon} size={10} class="text-subtle" />
                        <span class="text-muted">{timeAgo(stash.date)}</span>
                        <span class="text-subtle">({formatFullDate(stash.date)})</span>
                      </div>
                      <p class="text-sm leading-snug text-fg">{stash.message}</p>
                      {#if parsed.branch}
                        <div class="flex items-center gap-1 text-xs">
                          <span
                            class="inline-block h-1 w-1 shrink-0 rounded-full"
                            style="background: {color}"
                            aria-hidden="true"
                          ></span>
                          <span class="font-mono" style="color: {color}">{parsed.branch}</span>
                        </div>
                      {/if}
                    </div>
                  </Tooltip.Content>
                </Tooltip.Root>

                <span class="shrink-0 text-2xs text-subtle group-hover:hidden touch:hidden">
                  {timeAgo(stash.date)}
                </span>
                <div class="hidden shrink-0 items-center gap-0.5 group-hover:flex touch:flex">
                  <IconButton tooltip="Pop (apply + remove)" tooltipSide="left" onclick={() => handlePop(stash.index)}>
                    <Icon icon={PlayIcon} size={12} />
                  </IconButton>
                  <IconButton
                    tooltip="Drop stash"
                    tooltipSide="left"
                    tone="danger"
                    onclick={() => handleDrop(stash.index)}
                  >
                    <Icon icon={Delete02Icon} size={12} />
                  </IconButton>
                </div>
              </div>
            </ContextMenu.Trigger>
            <ContextMenu.Content>
              <ContextMenu.Item onSelect={() => void openStashDiff(folderPath, stash.index, stash.message)}>
                <Icon icon={GitCommitHorizontalIcon} size={14} />
                <span>Open Changes</span>
              </ContextMenu.Item>
              <ContextMenu.Item onSelect={() => void applyStash(folderPath, stash.index)}>
                <Icon icon={PackageOpenIcon} size={14} />
                <span>Apply Stash</span>
              </ContextMenu.Item>
              <ContextMenu.Item onSelect={() => void handlePop(stash.index)}>
                <Icon icon={PlayIcon} size={14} />
                <span>Pop Stash</span>
              </ContextMenu.Item>
              <ContextMenu.Item onSelect={() => void branchFromStash(folderPath, stash.index)}>
                <Icon icon={GitBranchIcon} size={14} />
                <span>Create Branch from Stash…</span>
              </ContextMenu.Item>
              <ContextMenu.Separator />
              <ContextMenu.Item destructive onSelect={() => void handleDrop(stash.index)}>
                <Icon icon={Delete02Icon} size={14} />
                <span>Drop Stash…</span>
              </ContextMenu.Item>
              <ContextMenu.Separator />
              <ContextMenu.Item
                onSelect={() => void copyToClipboard(`stash@{${stash.index}}`, 'Copy stash name failed')}
              >
                <Icon icon={CopyIcon} size={14} />
                <span>Copy Stash Name</span>
              </ContextMenu.Item>
            </ContextMenu.Content>
          </ContextMenu.Root>

          {#if isExpanded}
            <div class="border-t border-edge/30 bg-surface py-1">
              {#if expandedFiles}
                <ChangedFilesTree
                  files={expandedFiles}
                  open={(path) => openStashDiff(folderPath, stash.index, stash.message, path)}
                />
              {:else}
                <div class="px-3 py-1 text-sm text-subtle">Loading…</div>
              {/if}
            </div>
          {/if}
        {/each}
      </div>
    </Tooltip.Provider>
  {/if}
</div>
