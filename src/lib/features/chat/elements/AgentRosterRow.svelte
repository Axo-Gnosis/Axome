<!--
  @component
  AgentRosterRow — shared agent row for AgentBar and AgentBoardPanel.
  Computes elapsed duration at the leaf so 1 Hz clock ticks do not rebuild parent rosters.
-->

<script lang="ts">
  import { Button, IconButton } from '$lib/components/ui/button'
  import { Spinner } from '$lib/components/ui/progress'
  import { teamDisplayName, type AgentRosterItem } from '$lib/features/chat/agentRoster'
  import { formatDuration } from '$lib/features/chat/format'
  import Icon from '$lib/icons/Icon.svelte'
  import { cn } from '$lib/utils/cn'
  import {
    AlertCircleIcon,
    ArrowUpRight01Icon,
    Cancel01Icon,
    CheckmarkCircle02Icon,
    StopIcon
  } from '@hugeicons/core-free-icons'

  let {
    agent,
    now,
    canKill = false,
    indented = false,
    compact = false,
    secondary = 'activity',
    stopStyle = 'button',
    showOpenButton = true,
    onOpen,
    onStop
  }: {
    agent: AgentRosterItem
    now: number
    canKill?: boolean
    indented?: boolean
    compact?: boolean
    secondary?: 'activity' | 'team'
    stopStyle?: 'button' | 'icon'
    showOpenButton?: boolean
    onOpen: () => void
    onStop?: (e: MouseEvent) => void
  } = $props()

  const elapsedMs = $derived(agent.startedAt !== null ? Math.max(0, now - agent.startedAt) : null)
  const iconSize = $derived(compact ? 11 : 12)
</script>

<div
  class={cn(
    'group flex min-w-0 items-center text-xs hover:bg-raised/60',
    compact ? 'h-6.5 gap-1.5 px-2.5' : stopStyle === 'icon' ? 'h-7 gap-1.5 px-2.5' : 'h-7 gap-2 pr-1.5',
    !compact && stopStyle === 'button' && (indented ? 'pl-5' : 'pl-2.5'),
    agent.status === 'stopped' && 'opacity-60'
  )}
>
  <button
    type="button"
    class={cn(
      'flex min-w-0 flex-1 cursor-pointer items-center text-left focus-visible:shadow-focus-ring focus-visible:outline-none',
      compact || stopStyle === 'icon' ? 'gap-1.5' : 'gap-2'
    )}
    title="Open {agent.label} side chat"
    onclick={onOpen}
  >
    {#if agent.status === 'active'}
      <Spinner size={11} class="shrink-0 text-accent" />
    {:else if agent.status === 'failed'}
      <Icon icon={AlertCircleIcon} size={iconSize} class="shrink-0 text-danger" />
    {:else if agent.status === 'stopped'}
      <Icon icon={Cancel01Icon} size={iconSize} class="shrink-0 text-warning" />
    {:else}
      <Icon icon={CheckmarkCircle02Icon} size={iconSize} class="shrink-0 text-success" />
    {/if}
    <span class={cn('shrink-0 font-mono', compact ? 'text-fg' : 'font-medium text-bright')}>{agent.label}</span>
    {#if secondary === 'activity'}
      <span class="min-w-0 flex-1 truncate font-mono text-2xs text-muted">{agent.activity}</span>
    {:else if agent.team}
      <span class="truncate font-mono text-2xs text-subtle">#{teamDisplayName(agent.team)}</span>
    {/if}
  </button>

  {#if elapsedMs !== null}
    <span class="shrink-0 font-mono text-2xs text-subtle tabular-nums">{formatDuration(elapsedMs)}</span>
  {/if}

  {#if agent.status === 'active' && agent.jobId && canKill && onStop}
    {#if stopStyle === 'icon'}
      <IconButton
        size="sm"
        tone="danger"
        class="shrink-0"
        tooltip="Stop {agent.label}"
        onclick={onStop}
      >
        <Icon icon={StopIcon} size={11} />
      </IconButton>
    {:else}
      <Button
        variant="ghost"
        size="xs"
        class="h-5 px-1.5 text-2xs text-muted hover:text-danger"
        onclick={onStop}
      >
        <Icon icon={StopIcon} size={10} />
        Stop
      </Button>
    {/if}
  {:else if showOpenButton}
    <IconButton
      size="sm"
      class="h-5 w-5 opacity-60 group-hover:opacity-100"
      tooltip="Open {agent.label} chat"
      onclick={onOpen}
    >
      <Icon icon={ArrowUpRight01Icon} size={compact ? 11 : 12} />
    </IconButton>
  {/if}
</div>
