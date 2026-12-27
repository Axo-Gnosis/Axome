import type { ChatBoardScope } from '$lib/types/backend'
import type { ToolStep } from '../../turns'
import { parseBashDetails } from './bashOutput'
import { fileRecords } from './payload'
import { record } from '$lib/utils/record'

const RECEIPT_TOOLS: Record<string, true> = {
  spawn: true,
  wait: true,
  kill: true,
  send: true,
  yield: true,
  enter_mode: true
}

export function isReceiptTool(call: ToolStep): boolean {
  if (call.name === 'codemode' && parseBashDetails(call.details).job !== null) return true
  const receipt =
    (call.name === 'bash' && parseBashDetails(call.details).job !== null) || RECEIPT_TOOLS[call.name] === true
  return receipt && fileRecords(call.result?.details).length === 0
}

// Mirrors axo's typed tool receipts (`crates/axo/src/coordination.rs`), which the
// coordination tools serialize into `details` verbatim.
const WAIT_REASONS = ['results', 'mail', 'interrupted', 'idle'] as const
type WaitReason = (typeof WAIT_REASONS)[number]

type SpawnReceipt = { kind: 'child'; job: string } | { kind: 'team'; team: string; members: [string, string][] }
type WaitReceipt = { reason: WaitReason; jobs: string[] }
type KillReceipt = { id: string; stopping: boolean }
export type SendReceiptStatus =
  | { kind: 'queued' }
  | { kind: 'queuedAfterTurn' }
  | { kind: 'delivered'; atMs: number }
  | { kind: 'skippedIdle' }
  | { kind: 'skippedStopped' }
  | { kind: 'skippedUnsupported' }
  | { kind: 'dropped' }

export type SendReceiptDelivery = {
  sessionId: string
  label: string
  submissionId: string | null
  messageRef: string | null
  status: SendReceiptStatus
}

export type SendReceipt = {
  to: string
  scope: ChatBoardScope
  messageId: string
  seq: number | null
  held: boolean
  deliveries: SendReceiptDelivery[]
}

export function spawnReceipt(details: unknown): SpawnReceipt | null {
  const value = record(details)
  if (typeof value.team === 'string') {
    const members = Object.entries(record(value.jobs)).flatMap(([name, job]) =>
      typeof job === 'string' ? [[name, job] as [string, string]] : []
    )
    return { kind: 'team', team: value.team, members }
  }
  return typeof value.job === 'string' ? { kind: 'child', job: value.job } : null
}

export function waitReceipt(details: unknown): WaitReceipt | null {
  const value = record(details)
  if (typeof value.reason !== 'string' || !WAIT_REASONS.some((reason) => reason === value.reason)) return null
  const jobs = Array.isArray(value.jobs) ? value.jobs.filter((job): job is string => typeof job === 'string') : []
  return { reason: value.reason as WaitReason, jobs }
}

export function killReceipt(details: unknown): KillReceipt | null {
  const value = record(details)
  return typeof value.id === 'string' && typeof value.stopping === 'boolean'
    ? { id: value.id, stopping: value.stopping }
    : null
}

function parseBoardScope(raw: unknown): ChatBoardScope | null {
  const value = record(raw)
  if (value.kind === 'board') return { kind: 'board' }
  if (value.kind === 'team' && typeof value.ownerSessionId === 'string' && typeof value.teamId === 'string') {
    return {
      kind: 'team',
      ownerSessionId: value.ownerSessionId,
      teamId: value.teamId,
      name: typeof value.name === 'string' ? value.name : null
    }
  }
  return null
}

function parseRecipientStatus(raw: unknown): SendReceiptStatus | null {
  const value = record(raw)
  switch (value.kind) {
    case 'queued':
    case 'queuedAfterTurn':
    case 'skippedIdle':
    case 'skippedStopped':
    case 'skippedUnsupported':
    case 'dropped':
      return { kind: value.kind }
    case 'delivered':
      return typeof value.atMs === 'number' && Number.isFinite(value.atMs)
        ? { kind: 'delivered', atMs: value.atMs }
        : null
    default:
      return null
  }
}

function parseRecipientDelivery(raw: unknown): SendReceiptDelivery | null {
  const value = record(raw)
  const status = parseRecipientStatus(value.status)
  if (typeof value.sessionId !== 'string' || typeof value.label !== 'string' || !status) return null
  return {
    sessionId: value.sessionId,
    label: value.label,
    submissionId: typeof value.submissionId === 'string' ? value.submissionId : null,
    messageRef: typeof value.messageRef === 'string' ? value.messageRef : null,
    status
  }
}

export function sendReceipt(details: unknown): SendReceipt | null {
  const value = record(details)
  const scope = parseBoardScope(value.scope)
  if (
    typeof value.to !== 'string' ||
    !scope ||
    typeof value.messageId !== 'string' ||
    !Array.isArray(value.deliveries)
  ) {
    return null
  }
  const seq = typeof value.seq === 'number' && Number.isFinite(value.seq) ? value.seq : null
  const held = value.held === true
  const deliveries = value.deliveries.flatMap((entry) => {
    const parsed = parseRecipientDelivery(entry)
    return parsed ? [parsed] : []
  })
  return { to: value.to, scope, messageId: value.messageId, seq, held, deliveries }
}
