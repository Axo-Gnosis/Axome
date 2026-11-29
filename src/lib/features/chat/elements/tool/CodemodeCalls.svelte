<script lang="ts">
  import { backend } from '$lib/api/backend'
  import { Button } from '$lib/components/ui/button'
  import { Spinner } from '$lib/components/ui/progress'
  import type { ChatController } from '$lib/features/chat/controller.svelte'
  import { formatCount } from '$lib/features/chat/format'
  import type { ToolStep } from '$lib/features/chat/turns'
  import type { BlockView } from '$lib/features/chat/view'
  import type { ChatNestedProgress, ChatNestedToolCall } from '$lib/types/backend'
  import { cn } from '$lib/utils/cn'
  import { groupSteps, type GroupedStep } from '../transcript/groupSteps'
  import ToolBlock from '../transcript/ToolBlock.svelte'
  import ToolGroup from '../transcript/ToolGroup.svelte'

  let {
    folderPath,
    sessionId,
    rootCallId,
    controller,
    status,
    calls,
    failedCalls,
    peakInFlight,
    toolCounts,
    liveProgress = null,
    background = false,
    expansion,
    overrides,
    onView,
    now,
    onOpenJob
  }: {
    folderPath: string
    sessionId: string | null
    rootCallId: string
    controller: ChatController
    status: ToolStep['status']
    calls: number
    failedCalls: number
    peakInFlight: number
    toolCounts: [string, number][]
    liveProgress?: ChatNestedProgress | null
    background?: boolean
    expansion: BlockView
    overrides: Record<string, BlockView>
    onView: (id: string, view: BlockView) => void
    now: number
    onOpenJob?: (ref?: string) => void
  } = $props()

  const isLive = $derived(status === 'running' || (background && liveProgress !== null))
  const totalCalls = $derived(liveProgress?.total ?? calls)
  const failed = $derived(liveProgress?.failed ?? failedCalls)
  const peak = $derived(liveProgress?.peakInFlight ?? peakInFlight)
  const counts = $derived(liveProgress?.toolCounts ?? toolCounts)
  const visible = $derived(
    status !== 'writing' && (isLive ? totalCalls > 0 || (liveProgress?.cells.length ?? 0) > 0 : totalCalls > 0)
  )

  let callsOpen = $state(false)
  let loading = $state(false)
  let loadError = $state<string | null>(null)
  let loaded = $state<ChatNestedToolCall[] | null>(null)

  function toToolStep(item: ChatNestedToolCall): ToolStep {
    const content = item.text ? [{ type: 'text' as const, text: item.text }] : []
    return {
      kind: 'tool',
      id: `nested:${rootCallId}:${item.id}`,
      entryId: item.id,
      timestamp: item.timestamp,
      callId: item.callId,
      name: item.name,
      arguments: item.arguments,
      status: item.isError ? 'error' : 'done',
      result: {
        kind: 'toolResult',
        callId: item.callId,
        toolName: item.name,
        content,
        isError: item.isError,
        details: item.details,
        deliverables: [],
        durationMs: item.durationMs
      },
      endedAt: item.timestamp,
      output: content,
      details: item.details
    }
  }

  const grouped = $derived<GroupedStep[]>(loaded ? groupSteps(loaded.map(toToolStep)) : [])

  async function toggleCalls() {
    callsOpen = !callsOpen
    if (!callsOpen || loaded !== null || loading || !sessionId) return
    loading = true
    loadError = null
    try {
      loaded = await backend.chat.nestedCalls(folderPath, sessionId, rootCallId)
    } catch (error) {
      loadError = error instanceof Error ? error.message : String(error)
    } finally {
      loading = false
    }
  }
</script>

{#if visible}
  <div data-slot="codemode-calls" class="flex min-w-0 flex-col bg-surface">
    <div class="flex min-w-0 flex-col gap-1.5 px-3 py-1.5">
      {#if isLive && liveProgress && liveProgress.cells.length > 0}
        <div class="flex max-h-4 flex-wrap gap-0.5 overflow-hidden" aria-hidden="true">
          {#each liveProgress.cells as cell, i (i)}
            <span
              class={cn(
                'size-1.5 rounded-xs',
                cell === 'done' && 'bg-accent',
                cell === 'running' && 'animate-pulse border border-accent bg-accent-bg motion-reduce:animate-none',
                cell === 'error' && 'bg-danger'
              )}
            ></span>
          {/each}
        </div>
      {/if}
      <div class="flex min-w-0 items-center justify-between gap-2 font-mono text-xs text-muted">
        <div class="flex min-w-0 flex-wrap items-center gap-x-1.5">
          {#if counts.length > 0}
            {#each counts as [name, n], index (name)}
              {#if index > 0}<span class="text-subtle">·</span>{/if}
              <span class="tabular-nums">{name} {n}</span>
            {/each}
          {:else if background && isLive}
            <span class="tabular-nums">{formatCount(totalCalls, 'call')} so far</span>
          {:else}
            <span class="tabular-nums">{formatCount(totalCalls, 'call')}</span>
          {/if}
          {#if isLive && liveProgress && liveProgress.running > 0}
            <span class="text-subtle">·</span>
            <span class="text-accent tabular-nums">{liveProgress.running} running</span>
          {/if}
          {#if failed > 0}
            <span class="text-subtle">·</span>
            <span class="text-danger-bright tabular-nums">{failed} failed</span>
          {/if}
          {#if !isLive && peak > 1}
            <span class="text-subtle">·</span>
            <span class="tabular-nums">peak {peak} at once</span>
          {/if}
        </div>
        {#if !isLive && sessionId}
          <Button
            type="button"
            variant="text"
            size="xs"
            class="shrink-0 px-0 font-sans text-muted hover:text-bright"
            onclick={() => void toggleCalls()}
          >
            {callsOpen ? 'Hide Calls' : 'View Calls'}
          </Button>
        {/if}
      </div>
    </div>
    {#if callsOpen}
      <div class="border-t border-edge bg-ground px-3 py-2">
        {#if loading}
          <div class="flex items-center gap-2 font-sans text-xs text-muted">
            <Spinner size={12} />
            <span>Loading calls…</span>
          </div>
        {:else if loadError}
          <p class="font-sans text-xs text-danger-bright">{loadError}</p>
        {:else if grouped.length === 0}
          <p class="font-mono text-xs text-subtle">No recorded calls.</p>
        {:else}
          <div class="flex min-w-0 flex-col">
            {#each grouped as step (step.id)}
              {#if step.kind === 'toolGroup'}
                <ToolGroup
                  group={step}
                  {expansion}
                  {overrides}
                  {onView}
                  {folderPath}
                  {sessionId}
                  {controller}
                  {now}
                  {onOpenJob}
                />
              {:else if step.kind === 'tool'}
                <ToolBlock
                  call={step}
                  {expansion}
                  {overrides}
                  {onView}
                  {folderPath}
                  {sessionId}
                  {controller}
                  nested
                  {now}
                  {onOpenJob}
                />
              {/if}
            {/each}
          </div>
        {/if}
      </div>
    {/if}
  </div>
{/if}
