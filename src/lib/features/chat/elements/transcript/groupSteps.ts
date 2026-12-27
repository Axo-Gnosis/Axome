import type { ChatDeliverable } from '$lib/types/backend'
import { firstLine, formatCount } from '../../format'
import { jobKind, resolveJob, type TranscriptJob } from '../../jobs'
import { parseBashDetails } from '../tool/bashOutput'
import { blockedToolResult } from '../tool/payload'
import { isReceiptTool, killReceipt, waitReceipt } from '../tool/receipt'
import type { Step, ToolStep } from '../../turns'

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
export type MaintenanceStep = Extract<Step, { kind: 'compaction' | 'branchSummary' | 'contextMoved' | 'backendChange' }>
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

// Ask documents, note comments and policy blocks stay visible at their original transcript position.
function standaloneTool(call: ToolStep): boolean {
  return call.name === 'ask' || call.name === 'note' || blockedToolResult(call.result) !== null
}

function maintenance(step: Step | undefined): step is MaintenanceStep {
  return (
    step?.kind === 'compaction' ||
    step?.kind === 'branchSummary' ||
    step?.kind === 'contextMoved' ||
    step?.kind === 'backendChange'
  )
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
/** One step of a turn: a run of work, titled by the text the agent wrote before it (`narration`). */
export type WorkSegment = { kind: 'work'; id: string; narration: TextStep | null; steps: TranscriptStep[] }
export type TranscriptSegment = TranscriptStep | WorkSegment

/** Work that folds: calls, thoughts, coordination receipts except `yield`, and job wakes. */
function foldable(step: GroupedStep): boolean {
  switch (step.kind) {
    case 'tool':
      return !standaloneTool(step)
    case 'toolGroup':
    case 'thinking':
      return true
    case 'receipt':
      return step.call.name !== 'yield'
    case 'notice':
      return step.notice.kind === 'jobWake'
    default:
      return false
  }
}

/** A work run that did more than think. Only these take a narration, count as steps, and bound the reply. */
export function hasCalls(segment: { steps: { kind: string }[] }): boolean {
  return segment.steps.some((step) => step.kind !== 'thinking')
}

/** A narration's one-line step title: its first line without Markdown markers. */
export function narrationTitle(text: string): string {
  return firstLine(text)
    .replace(/^(#{1,6}|[-*+>])\s+/, '')
    .replace(/\*\*|`/g, '')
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

/** The view id of a tool group's fold: the group shares its first call's id, and folding it must not overwrite that call's view. */
export function toolGroupFoldId(group: ToolGroupStep): string {
  return `tool-group:${group.id}`
}

/**
 * Split a turn into the work its summary folds and the reply that stays visible.
 * A finished turn's last text is always its answer, even when the agent meant it as a step title
 * (stopped, failed, or more calls after the answer): it leaves that step, which follows it untitled.
 * A finished turn with no text after its last step keeps that step in the reply.
 */
export function splitTurn(
  segments: TranscriptSegment[],
  running: boolean
): { work: TranscriptSegment[]; reply: TranscriptSegment[] } {
  const last = segments.findLastIndex((segment) => segment.kind === 'work' && hasCalls(segment))
  const after = segments.slice(last + 1)
  if (running || after.some((segment) => segment.kind === 'text'))
    return { work: segments.slice(0, last + 1), reply: after }
  const end = segments[last]
  if (end?.kind === 'work' && end.narration)
    return { work: segments.slice(0, last), reply: [end.narration, { ...end, narration: null }, ...after] }
  const start = Math.max(last, 0)
  return { work: segments.slice(0, start), reply: segments.slice(start) }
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
 * Fold contiguous work into steps. The text before a step that made calls becomes its `narration`;
 * other visible messages stay in order and end the current fold, even while streaming.
 * Background commands (`bg_N`) fold into `JobStep` inside their `WorkSegment`.
 */
export function segmentSteps(
  steps: GroupedStep[],
  getJobs: () => ReadonlyMap<string, TranscriptJob>
): TranscriptSegment[] {
  type RawRun = { id: string; steps: GroupedStep[] }
  const isRawRun = (item: GroupedStep | RawRun | undefined): item is RawRun => !!item && !('kind' in item)
  const rawRuns: (GroupedStep | RawRun)[] = []
  for (const step of steps) {
    if (foldable(step)) {
      const previous = rawRuns.at(-1)
      if (isRawRun(previous)) previous.steps.push(step)
      else rawRuns.push({ id: step.id, steps: [step] })
    } else {
      rawRuns.push(step)
    }
  }

  const items: (GroupedStep | WorkSegment)[] = []
  for (const item of rawRuns) {
    if (!isRawRun(item)) {
      items.push(item)
      continue
    }
    const work = foldWorkRun(item.id, item.steps, getJobs)
    if (work.length > 0) {
      items.push({ kind: 'work', id: `work:${item.id}`, narration: null, steps: work })
    }
  }

  // The text before a remaining work run that made calls is that step's title, not a message.
  const segments: TranscriptSegment[] = []
  for (const item of items) {
    const text = segments.at(-1)
    if (item.kind === 'work' && hasCalls(item) && text?.kind === 'text') {
      segments.pop()
      item.narration = text
      // Thoughts the model wrote just before this narration belong to this step, not the one before.
      const before = segments.at(-1)
      if (before?.kind === 'work') {
        while (true) {
          const last = before.steps.at(-1)
          if (last?.kind !== 'thinking' || last.entryId !== text.entryId) break
          item.steps.unshift(before.steps.pop()!)
        }
        if (!before.steps.length) segments.pop()
      }
    }
    segments.push(item)
  }

  return segments
}
