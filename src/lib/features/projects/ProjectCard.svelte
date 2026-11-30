<!--
  @component
  ProjectCard — one saved local project in the Pick Project grid.
-->
<script lang="ts">
  import { Button } from '$lib/components/ui/button'
  import AheadBehindBadge from '$lib/features/git/AheadBehindBadge.svelte'
  import appIconUrl from '$lib/assets/axome.svg?url'
  import Icon from '$lib/icons/Icon.svelte'
  import type { GitBrief } from '$lib/types/backend'
  import { timeAgo } from '$lib/utils/date'
  import { parentPath } from '$lib/utils/paths'
  import { GitBranchIcon } from '@hugeicons/core-free-icons'
  import ActivityHeatmap from './ActivityHeatmap.svelte'
  import type { ProjectCardData } from './cards'

  let {
    project,
    git,
    onOpen
  }: {
    project: ProjectCardData
    /** `undefined` while loading, `null` when the brief is unavailable. */
    git: GitBrief | null | undefined
    onOpen: () => void
  } = $props()

  let summaryParts = $derived.by(() => {
    const parts = [`${project.chatCount} ${project.chatCount === 1 ? 'chat' : 'chats'}`]
    if (project.terminalCount > 0) {
      parts.push(`${project.terminalCount} ${project.terminalCount === 1 ? 'terminal' : 'terminals'}`)
    }
    return parts.join(' · ')
  })

  let lastActiveLabel = $derived(project.lastActive > 0 ? timeAgo(project.lastActive) : '')
</script>

<Button
  type="button"
  title={project.path}
  class="group flex min-w-0 flex-col items-stretch justify-start gap-2.5 p-3 text-left text-[length:inherit] font-normal whitespace-normal text-inherit hover:text-inherit"
  onclick={onOpen}
>
  <div class="w-full min-w-0">
    <div class="flex items-baseline gap-2">
      <span class="truncate text-base font-medium text-fg transition-colors group-hover:text-bright">
        {project.name}
      </span>
      {#if project.activeCount > 0}
        <span class="ml-auto shrink-0 font-mono text-2xs text-accent">{project.activeCount} active</span>
      {/if}
    </div>
    <div class="truncate font-mono text-2xs text-subtle">{parentPath(project.path)}</div>
  </div>

  <div class="flex h-4 w-full min-w-0 items-center gap-1.5 text-2xs text-muted">
    {#if git?.is_repo}
      <Icon icon={GitBranchIcon} size={10} class="shrink-0 text-subtle" />
      <span class="truncate font-mono">{git.branch ?? 'detached'}</span>
      {#if git.changed > 0}
        <span class="shrink-0 text-warning">{git.changed} changed</span>
      {/if}
      <AheadBehindBadge ahead={git.ahead ?? 0} behind={git.behind ?? 0} twoColor />
    {/if}
  </div>

  <div class="w-full"><ActivityHeatmap counts={project.dailySessionCounts} /></div>

  <div class="flex w-full items-center gap-1.5 text-2xs text-subtle">
    <img src={appIconUrl} alt="" class="size-3.5 shrink-0" />
    <span class="truncate font-mono">{summaryParts}</span>
    {#if lastActiveLabel}
      <span class="ml-auto shrink-0 font-mono">{lastActiveLabel}</span>
    {/if}
  </div>
</Button>
