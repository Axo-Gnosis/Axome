<script lang="ts">
  import { backend } from '$lib/api/backend'
  import { platform } from '$lib/platform'
  import { formatFullDate } from '$lib/utils/date'
  import type { CommitDetail } from '$lib/types/backend'
  import DiffStack from '$lib/features/workbench/surfaces/diff/DiffStack.svelte'
  import { gitDiffSource } from '$lib/features/workbench/surfaces/diff/diffSource'
  import { IconButton } from '$lib/components/ui/button'
  import {
    GitCommitHorizontalIcon,
    GitBranchIcon,
    UserIcon,
    Calendar03Icon,
    CopyIcon,
    CheckIcon
  } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import { createTrackedAsyncLoad } from '$lib/utils/trackedAsyncLoad.svelte'

  let {
    commitHash,
    folderPath,
    initialFile = null
  }: {
    commitHash: string
    folderPath: string
    initialFile?: string | null
  } = $props()

  let detail = $state<CommitDetail | null>(null)
  let files = $derived(detail?.files ?? [])
  let copied = $state(false)
  const commitLoad = createTrackedAsyncLoad<string>()
  let loading = $derived(commitLoad.loading)

  $effect(() => {
    const hash = commitHash
    const path = folderPath
    commitLoad.run(hash, async (isCurrent) => {
      detail = null
      const d = await backend.git.getCommitDetail(path, hash)
      if (!isCurrent()) return
      detail = d
    })
  })

  const source = $derived(gitDiffSource(folderPath, { kind: 'commit', hash: commitHash }))

  async function copyHash() {
    await platform.clipboard.writeText(commitHash)
    copied = true
    setTimeout(() => (copied = false), 1500)
  }
</script>

{#if !detail}
  <div class="flex h-full items-center justify-center text-base text-subtle">Loading commit...</div>
{:else}
  <div class="flex h-full flex-col overflow-hidden">
    <!-- Commit header -->
    <div class="shrink-0 border-b border-edge bg-surface px-4 py-3">
      <h2 class="mb-2 text-md leading-snug font-semibold text-bright">{detail.message}</h2>
      <div class="flex flex-wrap items-center gap-x-4 gap-y-1 text-sm text-muted">
        <span class="flex items-center gap-1">
          <Icon icon={UserIcon} size={12} />
          {detail.author}
        </span>
        <span class="flex items-center gap-1">
          <Icon icon={Calendar03Icon} size={12} />
          {formatFullDate(detail.date)}
        </span>
        <span class="flex items-center gap-1">
          <Icon icon={GitCommitHorizontalIcon} size={12} />
          <code class="font-mono text-accent">{detail.short_hash}</code>
          <IconButton
            tooltip="Copy full hash"
            class="rounded p-0.5 text-muted transition-colors hover:text-fg"
            onclick={copyHash}
          >
            {#if copied}
              <Icon icon={CheckIcon} size={11} />
            {:else}
              <Icon icon={CopyIcon} size={11} />
            {/if}
          </IconButton>
        </span>
        {#if detail.parents.length > 0}
          <span class="flex items-center gap-1">
            <Icon icon={GitBranchIcon} size={12} />
            {#each detail.parents as parent, i}
              {#if i > 0}<span class="text-subtle">+</span>{/if}
              <code class="font-mono text-muted">{parent.slice(0, 7)}</code>
            {/each}
          </span>
        {/if}
      </div>
    </div>

    <DiffStack {files} {loading} {initialFile} {folderPath} {commitHash} {source} />
  </div>
{/if}
