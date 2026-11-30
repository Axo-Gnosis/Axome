import type { ChatCommandExit, ChatNestedProgress } from '$lib/types/backend'
import type { ToolStep } from '../../turns'
import { parseBashDetails } from './bashOutput'
import { integer } from './payload'
import { record } from '$lib/utils/record'

export interface CodemodeData {
  code: string
  isAsync: boolean
  calls: number
  failedCalls: number
  peakInFlight: number
  toolCounts: [string, number][]
  errorLine: number | null
  failure: string | null
  exit: ChatCommandExit | null
  durationMs: number | null
  fullOutput: string | null
  job: string | null
}

export interface CodeWindow {
  lines: string[]
  /** 1-based line number of `lines[0]`. */
  startLine: number
  totalLines: number
  hiddenCount: number
  clampedErrorLine: number | null
}

export interface CodemodeOutputParts {
  body: string
  errorBlock: string
}

export function splitCodeLines(code: string): string[] {
  if (!code) return []
  const normalized = code.endsWith('\n') ? code.slice(0, -1) : code
  return normalized.split('\n')
}

export function codeLineCount(code: string): number {
  return splitCodeLines(code).length
}

/** First non-blank trimmed line of a script, with ` …` when the script spans multiple non-blank lines. */
export function firstNonBlankLine(code: string): string {
  const nonBlank = code
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line.length > 0)
  if (nonBlank.length === 0) return ''
  return nonBlank.length > 1 ? `${nonBlank[0]} …` : nonBlank[0]
}

export function computeCodeWindow(
  code: string,
  options: { streaming: boolean; expanded: boolean; errorLine: number | null; maxLines?: number }
): CodeWindow {
  const maxLines = options.maxLines ?? 4
  const all = splitCodeLines(code)
  const totalLines = all.length
  const clampedErrorLine =
    options.errorLine !== null && totalLines > 0 ? Math.min(Math.max(1, options.errorLine), totalLines) : null
  if (options.streaming || options.expanded || totalLines <= maxLines) {
    return { lines: all, startLine: 1, totalLines, hiddenCount: 0, clampedErrorLine }
  }
  if (clampedErrorLine !== null) {
    const startIdx = Math.min(Math.max(0, clampedErrorLine - 3), Math.max(0, totalLines - maxLines))
    const lines = all.slice(startIdx, startIdx + maxLines)
    return {
      lines,
      startLine: startIdx + 1,
      totalLines,
      hiddenCount: totalLines - lines.length,
      clampedErrorLine
    }
  }
  const lines = all.slice(0, maxLines)
  return {
    lines,
    startLine: 1,
    totalLines,
    hiddenCount: totalLines - lines.length,
    clampedErrorLine
  }
}

function parseToolCounts(value: unknown): [string, number][] {
  const map = record(value)
  const entries: [string, number][] = []
  for (const [name, count] of Object.entries(map)) {
    if (integer(count) && count > 0) entries.push([name, count])
  }
  entries.sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
  return entries
}

export function parseCodemodeData(call: ToolStep, liveNested?: ChatNestedProgress | null): CodemodeData {
  const args = record(call.arguments)
  const details = record(call.details)
  // `details.exit` is a serialized ScriptExit; parseBashDetails returns null for returned/failed and the right shape for timedOut/killed/aborted/interrupted.
  const base = parseBashDetails(call.details)
  const code = typeof args.code === 'string' ? args.code : ''
  const isAsync = args.async === true
  const calls = liveNested?.total ?? (integer(details.calls) ? details.calls : 0)
  const failedCalls = liveNested?.failed ?? (integer(details.failedCalls) ? details.failedCalls : 0)
  const peakInFlight = integer(details.peakInFlight) ? details.peakInFlight : 0
  const toolCounts = liveNested?.toolCounts ?? parseToolCounts(details.toolCounts)
  const errorLine = integer(details.errorLine) && details.errorLine > 0 ? details.errorLine : null
  const failure = typeof details.failure === 'string' && details.failure.length > 0 ? details.failure : null
  return {
    code,
    isAsync,
    calls,
    failedCalls,
    peakInFlight,
    toolCounts,
    errorLine,
    failure,
    exit: base.exit,
    durationMs: base.durationMs ?? call.result?.durationMs ?? null,
    fullOutput: base.fullOutput,
    job: base.job
  }
}

export function splitCodemodeOutput(
  rawText: string,
  isError: boolean,
  failure: string | null,
  fullOutput: string | null
): CodemodeOutputParts {
  if (rawText === '(no output)' && !fullOutput) {
    return { body: '', errorBlock: '' }
  }
  if (failure && rawText.endsWith(failure)) {
    return { body: rawText.slice(0, -failure.length).trimEnd(), errorBlock: failure }
  }
  if (isError) {
    return { body: '', errorBlock: rawText }
  }
  return { body: rawText, errorBlock: '' }
}
