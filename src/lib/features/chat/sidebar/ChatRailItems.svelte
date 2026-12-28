<script lang="ts">
  import { ProgressRing } from '$lib/components/ui/progress'
  import type { ToneStatus } from '$lib/components/ui/status-dot'
  import { sessionCaptures } from '$lib/features/memory/captures.svelte'
  import Icon, { type IconData } from '$lib/icons/Icon.svelte'
  import {
    AiFile01Icon,
    BrainIcon,
    TaskEdit01Icon,
    TerminalIcon,
    ToolCaseIcon,
    UserGroupIcon
  } from '@hugeicons/core-free-icons'
  import type { Snippet } from 'svelte'
  import type { ChatController } from '../controller.svelte'
  import { boardUnreadCount, getBoardStore, retainBoard } from '../board.svelte'
  import { contextUsage, formatCost } from '../format'
  import { jobsStatus } from '../jobs'
  import type { ChatPanelView } from './panels'

  export type RailBadge = { text: string; label: string }

  let {
    controller,
    memoryBank,
    activeView,
    renderItem
  }: {
    controller: ChatController
    memoryBank: string | null | undefined
    activeView: ChatPanelView | null
    renderItem: Snippet<[ChatPanelView, string, ToneStatus | null, Snippet, RailBadge | null]>
  } = $props()

  const chat = $derived(controller.state)
  const rootId = $derived(chat?.rootSessionId ?? controller.sessionId)
  $effect(() => {
    const id = rootId
    if (!id) return
    return retainBoard(controller.folderPath, id)
  })
  const boardStore = $derived(rootId ? getBoardStore(controller.folderPath, rootId) : undefined)
  const unreadCount = $derived(boardStore ? boardUnreadCount(boardStore) : 0)
  const jobs = $derived(chat?.live.jobs ?? [])
  const stats = $derived(chat?.live.stats ?? null)
  const context = $derived(stats ? contextUsage(stats) : null)
  const contextStatus = $derived.by((): ToneStatus | null => {
    if (!stats || !context) return null
    const pct = context.window !== null ? `${Math.round(context.fraction * 100)}%` : '—'
    const cost = (stats.tree ?? stats.usage).cost
    const text = cost !== null && cost > 0 ? `${pct} · ${formatCost(cost)}` : pct
    return { tone: context.atTrigger ? 'waiting' : 'idle', text }
  })
  const memoryStatus = $derived.by((): ToneStatus | null => {
    const runs = sessionCaptures(controller.folderPath, controller.sessionId)
    const running = runs.find((run) => run.endedAt === null)
    if (running) {
      return {
        tone: 'working',
        text: running.trigger === 'compaction' ? 'Saving after compaction' : 'Saving after closing'
      }
    }
    return runs.at(-1)?.error ? { tone: 'danger', text: 'Last save failed' } : null
  })
  const planReview = $derived(chat?.live.reviews.some((review) => review.plan) ?? false)
  const planMode = $derived(
    !!chat?.live.selected.mode && !!chat.toolbox.modes.find((mode) => mode.name === chat.live.selected.mode)?.plan
  )
  const planStatus = $derived<ToneStatus | null>(planReview ? { tone: 'waiting', text: 'Ready for review' } : null)

  type ChatRailItem = {
    id: ChatPanelView
    label: string
    icon: IconData
    status?: ToneStatus | null
    badge?: RailBadge | null
    visible?: boolean
  }

  const items = $derived<ChatRailItem[]>([
    { id: 'toolbox', label: 'Toolbox', icon: ToolCaseIcon },
    { id: 'files', label: 'Session Files', icon: AiFile01Icon },
    {
      id: 'memory',
      label: 'Memory',
      icon: BrainIcon,
      status: memoryStatus,
      visible: Boolean(memoryBank) || activeView === 'memory'
    },
    {
      id: 'agents',
      label: 'Agent Board',
      icon: UserGroupIcon,
      status: jobsStatus(jobs, 'child', 'Failed subagent'),
      badge:
        unreadCount > 0
          ? { text: unreadCount > 99 ? '99+' : String(unreadCount), label: `${unreadCount} unread messages` }
          : null
    },
    { id: 'jobs', label: 'Background Jobs', icon: TerminalIcon, status: jobsStatus(jobs, 'command', 'Failed job') },
    {
      id: 'plan',
      label: 'Plan',
      icon: TaskEdit01Icon,
      status: planStatus,
      visible: planMode || planReview || activeView === 'plan'
    }
  ])
</script>

{#snippet contextRing()}
  <ProgressRing value={context?.fraction ?? 0} tone={context?.atTrigger ? 'warning' : 'muted'} size={16} />
{/snippet}

{@render renderItem('session', 'Session', contextStatus, contextRing, null)}
{#each items as item (item.id)}
  {#if item.visible !== false}
    {#snippet glyph()}<Icon icon={item.icon} size={16} />{/snippet}
    {@render renderItem(item.id, item.label, item.status ?? null, glyph, item.badge ?? null)}
  {/if}
{/each}
