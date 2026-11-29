<!--
  @component
  CommandJobRow — every event of one background command (`bg_N`) within a work block, as one rail row.
-->

<script lang="ts">
  import { Button } from '$lib/components/ui/button'
  import { StatusDot } from '$lib/components/ui/status-dot'
  import type { ChatController } from '$lib/features/chat/controller.svelte'
  import { formatDuration } from '$lib/features/chat/format'
  import { isActiveJob, jobDurationMs, jobState, type TranscriptJob } from '$lib/features/chat/jobs'
  import type { BlockView } from '$lib/features/chat/view'
  import type { ChatJob } from '$lib/types/backend'
  import { cn } from '$lib/utils/cn'
  import { BracesIcon, TerminalIcon } from '@hugeicons/core-free-icons'
  import BashCommand from '../tool/BashCommand.svelte'
  import { formatCommandExit } from '../tool/bashOutput'
  import CodemodeCalls from '../tool/CodemodeCalls.svelte'
  import CodemodeCode from '../tool/CodemodeCode.svelte'
  import { firstNonBlankLine, parseCodemodeData } from '../tool/codemodePayload'
  import { fileRecords, record } from '../tool/payload'
  import ToolDiff from '../tool/ToolDiff.svelte'
  import type { JobStep } from './groupSteps'
  import RailRow from './RailRow.svelte'

  let {
    step,
    jobs,
    liveJobs,
    now,
    view,
    expansion,
    overrides,
    onView,
    folderPath,
    sessionId,
    controller,
    onOpenJob
  }: {
    step: JobStep
    jobs: ReadonlyMap<string, TranscriptJob>
    liveJobs: ChatJob[]
    now: number
    view: BlockView
    expansion: BlockView
    overrides: Record<string, BlockView>
    onView: (id: string, view: BlockView) => void
    folderPath: string
    sessionId: string | null
    controller: ChatController
    onOpenJob?: (ref?: string) => void
  } = $props()

  const index = $derived(jobs.get(step.job))
  const live = $derived(liveJobs.find((job) => job.id === step.job))
  const liveBg = $derived(live?.kind.kind === 'command' || live?.kind.kind === 'script' ? live.kind : null)
  const active = $derived(live !== undefined && isActiveJob(live.status))
  const state = $derived(jobState(index, live))
  const spawn = $derived(step.events.find((event) => event.kind === 'spawn'))
  const deliveredCommand = $derived(
    step.events.flatMap((event) => (event.kind === 'deliverable' && event.item.kind === 'command' ? [event.item] : []))
  )
  const deliveredScript = $derived(
    step.events.flatMap((event) => (event.kind === 'deliverable' && event.item.kind === 'script' ? [event.item] : []))
  )
  const isScript = $derived(
    spawn?.call.name === 'codemode' ||
      index?.kind === 'script' ||
      live?.kind.kind === 'script' ||
      deliveredScript.length > 0
  )
  const exit = $derived(
    deliveredScript.at(-1)?.exit ?? deliveredCommand.at(-1)?.exit ?? index?.exit ?? liveBg?.exit ?? null
  )
  const exitLabel = $derived(exit ? formatCommandExit(exit) : null)
  const exitFailed = $derived(
    (exit !== null && exit.type !== 'killed' && exitLabel?.failed === true) ||
      (isScript && (deliveredScript.at(-1)?.isError === true || live?.status === 'failed'))
  )
  const verb = $derived(
    spawn
      ? active
        ? 'Running in background'
        : 'Ran in background'
      : step.events.some((event) => event.kind === 'kill')
        ? 'Stopped'
        : 'Finished in background'
  )
  const command = $derived.by(() => {
    const spawned = spawn ? record(spawn.call.arguments).command : undefined
    return (typeof spawned === 'string' && spawned) || index?.title || deliveredCommand.at(-1)?.command || ''
  })
  const scriptCode = $derived.by(() => {
    const spawned = spawn ? record(spawn.call.arguments).code : undefined
    return typeof spawned === 'string' ? spawned : ''
  })
  const scriptLabel = $derived(
    (scriptCode ? firstNonBlankLine(scriptCode) : '') ||
      index?.title ||
      deliveredScript.at(-1)?.label ||
      (live?.kind.kind === 'script' ? live.kind.label : '') ||
      step.job
  )
  const rootCallId = $derived(spawn?.call.callId ?? live?.callId ?? null)
  const liveNested = $derived(
    isScript && rootCallId
      ? (controller.state?.live.nestedCalls?.find((entry) => entry.rootCallId === rootCallId) ?? null)
      : null
  )
  const spawnCodemode = $derived(isScript && spawn ? parseCodemodeData(spawn.call, liveNested) : null)
  const preFiles = $derived(isScript && spawn ? fileRecords(spawn.call.details) : [])
  const codeExpanded = $derived(view === 'full' || overrides[`${step.id}:code`] === 'full')
  const duration = $derived(jobDurationMs(index, live, now))
  const open = $derived(view !== 'collapsed')
</script>

{#snippet target()}
  {#if isScript}
    <span class="truncate font-mono text-xs text-bright">{scriptLabel}</span>
  {:else}
    <BashCommand {command} inline />
  {/if}
{/snippet}

{#snippet aside()}
  <StatusDot tone={state.tone} size="sm" />
  {#if exitLabel}
    <span class={cn(exitFailed && 'text-danger-bright')}>{exitLabel.label}</span>
  {:else if exitFailed}
    <span class="text-danger-bright">Failed</span>
  {/if}
  {#if duration !== null}<span class="tabular-nums">{formatDuration(duration)}</span>{/if}
  {#if onOpenJob}
    <Button
      variant="text"
      size="xs"
      class="p-0 font-mono text-xs font-normal"
      onclick={(event) => {
        event.stopPropagation()
        onOpenJob(step.job)
      }}>{step.job}</Button
    >
  {:else}
    <span>{step.job}</span>
  {/if}
{/snippet}

<RailRow
  icon={isScript ? BracesIcon : TerminalIcon}
  tone={active ? 'working' : exitFailed ? 'danger' : 'idle'}
  viewId={step.id}
  {verb}
  {open}
  label={`${open ? 'Collapse' : 'Expand'} ${step.job}`}
  onToggle={() => onView(step.id, open ? 'collapsed' : 'preview')}
  {target}
  {aside}
>
  {#if isScript}
    {#if scriptCode}
      <CodemodeCode
        code={scriptCode}
        expanded={codeExpanded}
        onExpand={() => onView(`${step.id}:code`, 'full')}
        onCollapse={() => onView(`${step.id}:code`, 'preview')}
      />
    {/if}
    {#if rootCallId && (liveNested || (spawnCodemode && spawnCodemode.calls > 0))}
      <CodemodeCalls
        {folderPath}
        {sessionId}
        {rootCallId}
        {controller}
        status={active ? 'running' : exitFailed ? 'error' : 'done'}
        calls={spawnCodemode?.calls ?? liveNested?.total ?? 0}
        failedCalls={spawnCodemode?.failedCalls ?? liveNested?.failed ?? 0}
        peakInFlight={spawnCodemode?.peakInFlight ?? liveNested?.peakInFlight ?? 0}
        toolCounts={spawnCodemode?.toolCounts ?? liveNested?.toolCounts ?? []}
        liveProgress={liveNested}
        background
        {expansion}
        {overrides}
        {onView}
        {now}
        {onOpenJob}
      />
    {/if}
    {#if preFiles.length > 0 && spawn}
      <ToolDiff
        call={spawn.call}
        records={preFiles}
        {folderPath}
        {sessionId}
        {view}
        onExpand={() => onView(step.id, 'full')}
      />
    {/if}
  {:else}
    <div class="px-3 py-2"><BashCommand {command} /></div>
  {/if}
  <div class="flex items-center justify-between bg-ground px-3 py-2 text-muted">
    <span>Output is kept with the job.</span>
    {#if onOpenJob}
      <Button variant="text" size="xs" onclick={() => onOpenJob(step.job)}>Open in Jobs</Button>
    {/if}
  </div>
</RailRow>
