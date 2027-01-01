import type { ChatDeliverable, ChatStepItem, ChatStepStatus } from '$lib/types/backend'
import { formatCount } from '../../format'
import { jobKind, resolveJob, type TranscriptJob } from '../../jobs'
import { isArtifactPublishArgs } from '../artifact/artifactCall'
import { parseBashDetails } from '../tool/bashOutput'
import { blockedToolResult } from '../tool/payload'
import { isReceiptTool, killReceipt, waitReceipt } from '../tool/receipt'
import type { Step, StepsStep, ToolStep } from '../../turns'

/** One or more adjacent thinking steps, already redacted; `entryId` is the last one's message. */
export type ThoughtStep = { kind: 'thinking'; id: string; entryId: string | null; text: string; streaming: boolean }
export type ToolGroupStep = { kind: 'toolGroup'; id: string; calls: ToolStep[] }
export type ReceiptStep = { kind: 'receipt'; id: string; call: ToolStep }
/** What a background command/script job did inside one step. */
export type JobEvent =
  | { kind: 'spawn'; call: ToolStep }
  | { kind: 'wait'; call: ToolStep }
  | { kind: 'kill'; call: ToolStep }
  | { kind: 'deliverable'; item: ChatDeliverable }
/** Every event of one background command/script job within one step, at the position of its first event. */
export type JobStep = {
  kind: 'job'
  id: string
  job: string
  events: JobEvent[]
}
/** Background work the host did between model calls; adjacent ones share one band. */
export type MaintenanceStep = Extract<Step, { kind: 'compaction' | 'contextMoved' | 'backendChange' }>
export type BackendSwitchItem = {
  kind: 'backendSwitch'
  id: string
  timestamp: string | null
  change: Extract<MaintenanceStep, { kind: 'backendChange' }>
  compaction: Extract<MaintenanceStep, { kind: 'compaction' }> | null
}
export type BandItem = Exclude<MaintenanceStep, { kind: 'backendChange' }> | BackendSwitchItem
export type BandStep = { kind: 'band'; id: string; items: BandItem[] }
export type GroupedStep =
  Exclude<Step, { kind: 'thinking' } | MaintenanceStep> | ThoughtStep | ToolGroupStep | ReceiptStep | BandStep
export type TranscriptStep = GroupedStep | JobStep

export const REDACTED_THINKING = 'Thinking is redacted.'

// Ask documents, note comments, artifact publishes and policy blocks stay visible at their original transcript position.
function standaloneTool(call: ToolStep): boolean {
  return (
    call.name === 'ask' ||
    call.name === 'note' ||
    (call.name === 'artifact' && isArtifactPublishArgs(call.arguments)) ||
    blockedToolResult(call.result) !== null
  )
}

function maintenance(step: Step | undefined): step is MaintenanceStep {
  return step?.kind === 'compaction' || step?.kind === 'contextMoved' || step?.kind === 'backendChange'
}

function pairMaintenance(steps: MaintenanceStep[]): BandItem[] {
  const items: BandItem[] = []
  for (let i = 0; i < steps.length; i++) {
    const step = steps[i]
    if (step.kind === 'compaction' && step.reason === 'backendSwitch') {
      const next = steps[i + 1]
      if (next?.kind === 'backendChange') {
        items.push({
          kind: 'backendSwitch',
          id: next.id,
          timestamp: step.timestamp ?? next.timestamp,
          change: next,
          compaction: step
        })
        i++
      } else {
        items.push(step)
      }
    } else if (step.kind === 'backendChange') {
      items.push({
        kind: 'backendSwitch',
        id: step.id,
        timestamp: step.timestamp,
        change: step,
        compaction: null
      })
    } else {
      items.push(step)
    }
  }
  return items
}

export function bandHasEntry(band: BandStep, entryId: string): boolean {
  return band.items.some(
    (item) => item.id === entryId || (item.kind === 'backendSwitch' && item.compaction?.id === entryId)
  )
}

export function groupSteps(steps: Step[]): GroupedStep[] {
  const grouped: GroupedStep[] = []
  for (let index = 0; index < steps.length; index++) {
    const first = steps[index]
    if (first.kind === 'tool') {
      if (standaloneTool(first)) {
        grouped.push(first)
        continue
      }
      // A receipt with file records needs ordinary tool rendering, including its output.
      if (isReceiptTool(first)) {
        grouped.push({ kind: 'receipt', id: first.id, call: first })
        continue
      }
      const calls = [first]
      while (true) {
        const call = steps[index + 1]
        if (call?.kind !== 'tool' || call.name !== first.name || standaloneTool(call) || isReceiptTool(call)) break
        calls.push(call)
        index++
      }
      grouped.push(calls.length > 1 ? { kind: 'toolGroup', id: first.id, calls } : first)
    } else if (first.kind === 'thinking') {
      // Redaction is applied per segment so a hidden thought cannot hide its visible neighbors.
      const text = [first.redacted ? REDACTED_THINKING : first.text]
      let streaming = first.entryId === null
      let entryId = first.entryId
      while (true) {
        const thought = steps[index + 1]
        if (thought?.kind !== 'thinking') break
        index++
        text.push(thought.redacted ? REDACTED_THINKING : thought.text)
        entryId = thought.entryId
        if (thought.entryId === null) streaming = true
      }
      grouped.push({ kind: 'thinking', id: first.id, entryId, text: text.join('\n\n'), streaming })
    } else if (maintenance(first)) {
      const raw: MaintenanceStep[] = [first]
      while (maintenance(steps[index + 1])) raw.push(steps[++index] as MaintenanceStep)
      grouped.push({ kind: 'band', id: `band:${first.id}`, items: pairMaintenance(raw) })
    } else {
      grouped.push(first)
    }
  }
  return grouped
}

export type TextStep = Extract<GroupedStep, { kind: 'text' }>
/** One chronological phase of a turn's work, optionally titled by the active `Entry::Steps` phase. */
export type WorkSegment = {
  kind: 'work'
  id: string
  title: string | null
  stepTitles: string[]
  phaseKey: string | null
  parallel: boolean
  stepStatus: ChatStepStatus | null
  steps: TranscriptStep[]
}
export type TranscriptSegment = Exclude<TranscriptStep, StepsStep> | WorkSegment

export type TurnStepsSummary = {
  latest: ChatStepItem[]
  done: number
  total: number
  active: ChatStepItem[]
  activePhaseKey: string | null
  pending: ChatStepItem[]
  unfinished: number
}

type PhaseMeta = { key: string; title: string; stepTitles: string[]; parallel: boolean }

function phaseFromSnapshot(items: ChatStepItem[]): PhaseMeta | null {
  const actives = items.filter((item) => item.status === 'inProgress')
  if (actives.length === 1) {
    return {
      key: `step:${actives[0].title}`,
      title: actives[0].title,
      stepTitles: [actives[0].title],
      parallel: false
    }
  }
  if (actives.length > 1) {
    const title = actives.map((item) => item.title).join(' + ')
    return {
      key: `parallel:${title}`,
      title,
      stepTitles: actives.map((item) => item.title),
      parallel: true
    }
  }
  return null
}

function isSettledStatus(status: ChatStepStatus): boolean {
  return status === 'done' || status === 'skipped' || status === 'failed'
}

/**
 * Resolve structured `Entry::Steps` state for a turn under the speculative-only wiping invariant:
 * steps that have already executed tool calls or settled (`done`/`skipped`/`failed`) are permanent
 * and keep their recorded status even if later snapshots omit them or send `[]`; only speculative
 * (`pending`) and unexecuted `inProgress` steps are replaced by the latest snapshot.
 */
function collectTurnStepState(steps: Step[]): {
  sawSteps: boolean
  permanent: Map<string, ChatStepStatus>
  latestSnapshot: ChatStepItem[]
  latestMap: Map<string, ChatStepStatus>
} {
  const permanent = new Map<string, ChatStepStatus>()
  let latestSnapshot: ChatStepItem[] = []
  let sawSteps = false
  let activePhase: PhaseMeta | null = null

  for (const step of steps) {
    if (step.kind === 'steps') {
      if (step.steps.length) sawSteps = true
      latestSnapshot = step.steps
      for (const item of step.steps) {
        if (isSettledStatus(item.status) || permanent.has(item.title)) {
          permanent.set(item.title, item.status)
        }
      }
      activePhase = phaseFromSnapshot(step.steps)
      continue
    }
    if (activePhase && foldable(step)) {
      for (const title of activePhase.stepTitles) {
        if (!permanent.has(title)) permanent.set(title, 'inProgress')
      }
    }
  }

  const latestMap = new Map<string, ChatStepStatus>()
  for (const item of latestSnapshot) latestMap.set(item.title, item.status)

  // An executed phase moved past by a re-plan (still `inProgress` in `permanent` and omitted
  // from the latest snapshot) resolves to `done`; explicit `failed`/`skipped` statuses stay intact.
  for (const [title, status] of permanent) {
    if (status === 'inProgress' && !latestMap.has(title)) {
      permanent.set(title, 'done')
    }
  }

  return { sawSteps, permanent, latestSnapshot, latestMap }
}

/** Latest structured `Entry::Steps` checklist summary for a turn, or `null` when none was recorded. */
export function turnStepsSummary(steps: Step[]): TurnStepsSummary | null {
  const { sawSteps, permanent, latestSnapshot } = collectTurnStepState(steps)
  const effective: ChatStepItem[] = []
  for (const [title, status] of permanent) effective.push({ title, status })
  for (const item of latestSnapshot) {
    if (!permanent.has(item.title)) effective.push(item)
  }
  if (!sawSteps || !effective.length) return null
  const done = effective.filter((s) => s.status === 'done').length
  const skipped = effective.filter((s) => s.status === 'skipped').length
  const active = latestSnapshot.filter((s) => s.status === 'inProgress')
  const pending = latestSnapshot.filter((s) => s.status === 'pending')
  return {
    latest: effective,
    done,
    total: effective.length,
    active,
    activePhaseKey: phaseFromSnapshot(latestSnapshot)?.key ?? null,
    pending,
    unfinished: Math.max(0, effective.length - done - skipped)
  }
}

/** Work that folds: calls, thoughts, coordination receipts except `yield`, and job wakes. */
function foldable(step: Step | GroupedStep): boolean {
  switch (step.kind) {
    case 'tool':
      return !standaloneTool(step)
    case 'toolGroup':
    case 'thinking':
      return true
    case 'text':
      return false
    case 'receipt':
      return step.call.name !== 'yield'
    case 'notice':
      return step.notice.kind === 'jobWake'
    default:
      return false
  }
}

/** A work run that did more than think or chatter. Only these count as work phases and bound folds. */
export function hasCalls(segment: { steps: { kind: string }[] }): boolean {
  return segment.steps.some((step) => step.kind !== 'thinking' && step.kind !== 'text')
}

export function workCounts(steps: TranscriptStep[]): { calls: number; thoughts: number; failed: number } {
  const counts = { calls: 0, thoughts: 0, failed: 0 }
  for (const step of steps) {
    if (step.kind === 'thinking') counts.thoughts++
    const calls = step.kind === 'tool' ? [step] : step.kind === 'toolGroup' ? step.calls : []
    counts.calls += calls.length
    counts.failed += calls.filter((call) => call.status === 'error').length
  }
  return counts
}

/** "3 tool calls · 1 thought": what a stretch of work did; empty when it did neither. */
export function countsLabel({ calls, thoughts }: { calls: number; thoughts: number }): string {
  return [calls ? formatCount(calls, 'tool call') : '', thoughts ? formatCount(thoughts, 'thought') : '']
    .filter(Boolean)
    .join(' · ')
}

/** The view id of a turn's summary fold. */
export function turnFoldId(turnId: string): string {
  return `turn-work:${turnId}`
}

/** The bare sole work segment for a work section (when the summary header toggles it directly), or `null`. */
export function soleWorkSegment(group: TranscriptSegment[], hasSteps: boolean): WorkSegment | null {
  return !hasSteps && group.length === 1 && group[0].kind === 'work' && group[0].title === null ? group[0] : null
}

/** The view id for one work section in a turn, shared by `AgentBlock` and `ChatSurface.revealStep`. */
export function workSectionFoldId(
  turnId: string,
  section: Extract<TurnSection, { kind: 'work' }>,
  hasSteps: boolean
): string {
  const sole = soleWorkSegment(section.segments, hasSteps)
  return sole?.id ?? (section.index === 0 ? turnFoldId(turnId) : `${turnFoldId(turnId)}:${section.index}`)
}

/** The view id of a tool group's fold: the group shares its first call's id, and folding it must not overwrite that call's view. */
export function toolGroupFoldId(group: ToolGroupStep): string {
  return `tool-group:${group.id}`
}

export type TurnSection =
  { kind: 'work'; index: number; segments: TranscriptSegment[] } | { kind: 'segment'; segment: TranscriptSegment }

/**
 * Partition a turn around standalone user-facing segments (`text`, standalone tools like `ask`/`note`/blocked calls,
 * and `yield` receipts) so replies and prompts are never swallowed when work follows or precedes them. Each work
 * stretch before a break folds independently; a finished turn ending on work keeps its trailing work block visible.
 */
export function turnSections(segments: TranscriptSegment[], running: boolean): TurnSection[] {
  const sections: TurnSection[] = []
  let workIndex = 0
  let start = 0
  const isWorkPhase = (segment: TranscriptSegment): boolean =>
    segment.kind === 'work' && (hasCalls(segment) || segment.stepStatus !== null)

  const flush = (chunk: TranscriptSegment[], hasReplyAfter: boolean) => {
    if (!chunk.length) return
    const last = chunk.findLastIndex(isWorkPhase)
    if (last < 0) {
      for (const segment of chunk) sections.push({ kind: 'segment', segment })
      return
    }
    if (running || hasReplyAfter) {
      // Absorb trailing thought-only runs (e.g. pre-answer reasoning after all steps were marked done)
      // into the same work fold so they never pop out above the reply.
      let end = last + 1
      while (end < chunk.length) {
        const next = chunk[end]
        if (next.kind !== 'work' || isWorkPhase(next)) break
        end++
      }
      sections.push({ kind: 'work', index: workIndex++, segments: chunk.slice(0, end) })
      for (const segment of chunk.slice(end)) sections.push({ kind: 'segment', segment })
    } else {
      if (last > 0) sections.push({ kind: 'work', index: workIndex++, segments: chunk.slice(0, last) })
      for (const segment of chunk.slice(last)) sections.push({ kind: 'segment', segment })
    }
  }

  const isSectionBreak = (segment: TranscriptSegment): boolean =>
    segment.kind === 'text' || segment.kind === 'tool' || (segment.kind === 'receipt' && segment.call.name === 'yield')

  for (let i = 0; i < segments.length; i++) {
    if (!isSectionBreak(segments[i])) continue
    flush(segments.slice(start, i), true)
    sections.push({ kind: 'segment', segment: segments[i] })
    start = i + 1
  }
  flush(segments.slice(start), false)
  return sections
}

/**
 * Fold one contiguous work run: collapses `bg_N` command job events into `JobStep` rows while
 * keeping tool calls, thinking, and agent coordination receipts in chronological order.
 */
function foldWorkRun(
  runId: string,
  steps: GroupedStep[],
  getJobs: () => ReadonlyMap<string, TranscriptJob>
): TranscriptStep[] {
  const work: TranscriptStep[] = []
  const byCmd = new Map<string, JobStep>()

  function ensureCmd(job: string, event?: JobEvent) {
    let step = byCmd.get(job)
    if (!step) {
      step = { kind: 'job', id: `job:work:${runId}:${job}`, job, events: [] }
      byCmd.set(job, step)
      work.push(step)
    }
    if (event) step.events.push(event)
  }

  function isAgentJob(job: string): boolean {
    return jobKind(job) !== 'command'
  }

  function deliver(item: ChatDeliverable) {
    const { job } = resolveJob(item.jobId, getJobs()) ?? { job: item.jobId }
    if (item.kind === 'child' || isAgentJob(job)) return
    ensureCmd(job, { kind: 'deliverable', item })
  }

  for (const step of steps) {
    if (step.kind === 'notice' && step.notice.kind === 'jobWake') {
      for (const ref of step.notice.jobs) {
        const resolved = resolveJob(ref, getJobs())
        if (resolved && !isAgentJob(resolved.job)) ensureCmd(resolved.job)
      }
      for (const item of step.notice.deliverables) deliver(item)
      continue
    }
    if (step.kind !== 'receipt') {
      work.push(step)
      continue
    }
    const call = step.call
    if (call.name === 'bash' || call.name === 'codemode') {
      const job = parseBashDetails(call.details).job
      if (job) ensureCmd(job, { kind: 'spawn', call })
      else work.push(step)
    } else if (call.name === 'kill') {
      const killed = killReceipt(call.details)
      const resolved = killed ? resolveJob(killed.id, getJobs()) : null
      if (killed && resolved && !isAgentJob(resolved.job)) {
        ensureCmd(resolved.job, { kind: 'kill', call })
      } else {
        work.push(step)
      }
    } else if (call.name === 'wait') {
      const waited = waitReceipt(call.details)
      const resolvedJobs = new Set(
        (waited?.reason === 'results' ? waited.jobs : []).flatMap((ref) => {
          const resolved = resolveJob(ref, getJobs())
          return resolved ? [resolved.job] : []
        })
      )
      const [onlyJob] = resolvedJobs
      if (resolvedJobs.size === 1 && !isAgentJob(onlyJob)) {
        ensureCmd(onlyJob, { kind: 'wait', call })
      } else {
        work.push(step)
      }
      for (const item of call.result?.deliverables ?? []) deliver(item)
    } else {
      work.push(step)
    }
  }

  return work
}

/**
 * Fold contiguous work into chronological phases driven by `Entry::Steps` transitions.
 * Assistant text stays visible in chronological order and is never hijacked as step titles
 * or folded inside a `WorkSegment`.
 * Background commands (`bg_N`) fold into `JobStep` inside their `WorkSegment`.
 */
export function segmentSteps(
  steps: GroupedStep[],
  getJobs: () => ReadonlyMap<string, TranscriptJob>,
  options?: { includeUnstarted?: boolean }
): TranscriptSegment[] {
  type RawRun = { id: string; phase: PhaseMeta | null; prePlan: boolean; steps: GroupedStep[] }
  type RawSettledStep = { id: string; title: string; fallbackStatus: ChatStepStatus }
  const isRawRun = (item: Exclude<GroupedStep, StepsStep> | RawRun | RawSettledStep | undefined): item is RawRun =>
    !!item && !('kind' in item) && 'steps' in item
  const isRawSettled = (
    item: Exclude<GroupedStep, StepsStep> | RawRun | RawSettledStep | undefined
  ): item is RawSettledStep => !!item && !('kind' in item) && 'fallbackStatus' in item

  // Cumulative status map under the speculative-only wiping invariant: executed/settled steps keep
  // their recorded status even when later snapshots omit them or send `[]`.
  const permanent = new Map<string, ChatStepStatus>()
  let latestSnapshot: ChatStepItem[] = []
  let turnHasSteps = false
  let activePhase: PhaseMeta | null = null
  let sawSteps = false
  const coveredStepTitles = new Set<string>()
  const rawRuns: (Exclude<GroupedStep, StepsStep> | RawRun | RawSettledStep)[] = []

  for (const step of steps) {
    if (step.kind === 'steps') {
      if (step.steps.length) {
        sawSteps = true
        turnHasSteps = true
      }
      latestSnapshot = step.steps
      for (const item of step.steps) {
        if (isSettledStatus(item.status) || permanent.has(item.title)) {
          permanent.set(item.title, item.status)
        }
      }
      // Emit compact zero-call rows for any step marked done/skipped/failed without its own work phase
      // (e.g. skipped steps or steps batch-completed in one shot without intermediate `in_progress` updates).
      step.steps.forEach((item, index) => {
        if (isSettledStatus(item.status) && !coveredStepTitles.has(item.title)) {
          coveredStepTitles.add(item.title)
          rawRuns.push({
            id: `${step.id}:${index}`,
            title: item.title,
            fallbackStatus: item.status
          })
        }
      })
      activePhase = phaseFromSnapshot(step.steps)
      continue
    }

    if (foldable(step)) {
      if (activePhase) {
        for (const title of activePhase.stepTitles) {
          coveredStepTitles.add(title)
          if (!permanent.has(title)) permanent.set(title, 'inProgress')
        }
      }
      const previous = rawRuns.at(-1)
      const samePhase =
        isRawRun(previous) &&
        (previous.phase?.key ?? null) === (activePhase?.key ?? null) &&
        previous.prePlan === !sawSteps
      if (samePhase) previous.steps.push(step)
      else rawRuns.push({ id: step.id, phase: activePhase, prePlan: !sawSteps, steps: [step] })
    } else {
      rawRuns.push(step)
    }
  }

  const latestMap = new Map<string, ChatStepStatus>()
  for (const item of latestSnapshot) latestMap.set(item.title, item.status)
  for (const [title, status] of permanent) {
    if (status === 'inProgress' && !latestMap.has(title)) {
      permanent.set(title, 'done')
    }
  }

  function resolveTitleStatus(title: string, fallback: ChatStepStatus = 'done'): ChatStepStatus {
    return latestMap.get(title) ?? permanent.get(title) ?? fallback
  }

  function resolvePhaseStatus(phase: PhaseMeta | null): ChatStepStatus | null {
    if (!phase) return null
    if (phase.stepTitles.length === 1) return resolveTitleStatus(phase.stepTitles[0])
    const statuses = phase.stepTitles.map((title) => resolveTitleStatus(title))
    if (statuses.some((status) => status === 'inProgress')) return 'inProgress'
    if (statuses.some((status) => status === 'failed')) return 'failed'
    if (statuses.every((status) => status === 'skipped')) return 'skipped'
    return 'done'
  }

  const segments: TranscriptSegment[] = []
  for (const item of rawRuns) {
    if (isRawSettled(item)) {
      segments.push({
        kind: 'work',
        id: `step:${item.id}`,
        title: item.title,
        stepTitles: [item.title],
        phaseKey: `settled:${item.title}`,
        parallel: false,
        stepStatus: resolveTitleStatus(item.title, item.fallbackStatus),
        steps: []
      })
      continue
    }
    if (!isRawRun(item)) {
      segments.push(item)
      continue
    }
    const work = foldWorkRun(item.id, item.steps, getJobs)
    if (work.length > 0) {
      const title =
        item.phase?.title ?? (turnHasSteps && item.prePlan && hasCalls({ steps: work }) ? 'Exploring' : null)
      segments.push({
        kind: 'work',
        id: `work:${item.id}`,
        title,
        stepTitles: item.phase?.stepTitles ?? [],
        phaseKey: item.phase?.key ?? null,
        parallel: item.phase?.parallel ?? false,
        stepStatus: resolvePhaseStatus(item.phase),
        steps: work
      })
    }
  }

  if (options?.includeUnstarted && latestSnapshot.length > 0) {
    latestSnapshot.forEach((item, index) => {
      if ((item.status === 'pending' || item.status === 'inProgress') && !coveredStepTitles.has(item.title)) {
        coveredStepTitles.add(item.title)
        segments.push({
          kind: 'work',
          id: `step:unstarted:${index}:${item.title}`,
          title: item.title,
          stepTitles: [item.title],
          phaseKey: `unstarted:${item.title}`,
          parallel: false,
          stepStatus: item.status,
          steps: []
        })
      }
    })
  }

  return segments
}
