import type { MachineStatus } from '$lib/types/backend'
import { locationKey } from '$lib/utils/location'

// Control wire conversion. Nested domain values belong to their own schemas.
export const MAX_FRAME_BYTES = 64 * 1024 * 1024
export const DISCONNECTED = 'Disconnected from server'
export const OUTCOME_UNKNOWN = 'Disconnected from server; operation outcome may be unknown'
/** A pending request's connection closed because the local service quit on request. */
export const SERVICE_QUIT = 'The Axome service quit'

/** The connection closed after submission but before the service's reply. */
export function outcomeUnknown(error: unknown): boolean {
  return error instanceof Error && (error.message === OUTCOME_UNKNOWN || error.message === SERVICE_QUIT)
}

export function utf8ByteLength(value: string): number {
  let bytes = value.length
  for (let index = 0; index < value.length; index++) {
    const code = value.charCodeAt(index)
    if (code < 0x80) continue
    if (code < 0x800) {
      bytes++
    } else if (
      code >= 0xd800 &&
      code <= 0xdbff &&
      value.charCodeAt(index + 1) >= 0xdc00 &&
      value.charCodeAt(index + 1) <= 0xdfff
    ) {
      bytes += 2
      index++
    } else {
      bytes += 2
    }
  }
  return bytes
}

export function toWireParams(params: object): Record<string, unknown> {
  const result: Record<string, unknown> = {}
  for (const [key, value] of Object.entries(params)) {
    result[key.replace(/[A-Z]/g, (letter) => `_${letter.toLowerCase()}`)] = value
  }
  return result
}

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function field(value: Record<string, unknown>, key: string): string {
  const result = value[key]
  if (typeof result !== 'string') throw new Error(`Invalid wire error: ${key}`)
  return result
}

/** Preserve WireError's structured variants for frontend conflict/limit decisions. */
export function normalizeWireError(value: unknown, host: string | null = null): Error | Record<string, unknown> {
  if (!record(value) || typeof value.kind !== 'string') return new Error('Service error: malformed wire error')
  switch (value.kind) {
    case 'host_unavailable':
      return { kind: 'hostUnavailable', host: field(value, 'host'), message: field(value, 'message') }
    case 'share_slug_taken':
      return { kind: 'shareSlugTaken', slug: field(value, 'slug'), message: field(value, 'message') }
    case 'share_host_unavailable':
      return { kind: 'shareHostUnavailable', host: field(value, 'host'), message: field(value, 'message') }
    case 'join_accepted':
      return { kind: 'joinAccepted', message: field(value, 'message') }
    case 'run_launch_rejected':
      return { kind: 'runLaunchRejected', message: field(value, 'message') }
    case 'branch_unmerged':
      return { kind: 'branchUnmerged', branch: field(value, 'branch'), message: field(value, 'message') }
    case 'dirty_worktree':
      return { kind: 'dirtyWorktree', message: field(value, 'message') }
    case 'trash_unavailable':
      return { kind: 'trashUnavailable', message: field(value, 'message') }
    case 'no_upstream': {
      const branch = field(value, 'branch')
      return { kind: 'noUpstream', branch, message: `Branch '${branch}' has no upstream branch` }
    }
    case 'push_rejected':
      return { kind: 'pushRejected', message: field(value, 'message') }
    case 'merge_conflicts':
      return { kind: 'mergeConflicts', message: field(value, 'message') }
    case 'branch_in_worktree': {
      const branch = field(value, 'branch')
      const path = locationKey(host, field(value, 'path'))
      return {
        kind: 'branchInWorktree',
        branch,
        path,
        message: `Branch '${branch}' is checked out in the worktree at ${path}`
      }
    }
    case 'worktree_has_changes':
      return {
        kind: 'worktreeHasChanges',
        path: locationKey(host, field(value, 'path')),
        message: field(value, 'message')
      }
    case 'conflict_markers': {
      const { paths } = value
      if (!Array.isArray(paths) || !paths.every((path) => typeof path === 'string')) {
        throw new Error('Invalid wire error: paths')
      }
      return { kind: 'conflictMarkers', paths, message: `Files still contain conflict markers: ${paths.join(', ')}` }
    }
    case 'conflict':
      return { kind: 'conflict', currentVersion: field(value, 'current_version') }
    case 'deleted':
      return { kind: 'deleted', path: field(value, 'path') }
    case 'folder_missing': {
      const path = locationKey(host, field(value, 'path'))
      return { kind: 'folderMissing', path, message: `Folder not found: ${path}` }
    }
    case 'lsp_already_active':
      return { kind: 'lspAlreadyActive', sessionId: field(value, 'session_id') }
    case 'too_large': {
      const { size, limit } = value
      if (!Number.isSafeInteger(size) || !Number.isSafeInteger(limit) || Number(size) < 0 || Number(limit) < 0) {
        throw new Error('Invalid wire error: size or limit')
      }
      return { kind: 'tooLarge', size, limit, message: `File is ${size} bytes; the read limit is ${limit} bytes` }
    }
    default: {
      const prefixes: Record<string, string> = {
        database: 'Database error',
        pty: 'PTY error',
        io: 'IO error',
        not_found: 'Not found',
        invalid_argument: 'Invalid argument',
        internal: 'Internal error',
        unauthorized: 'Service error'
      }
      return new Error(`${prefixes[value.kind] ?? 'Service error'}: ${field(value, 'message')}`)
    }
  }
}

export type EventFrame =
  | { type: 'host'; host?: string; event: { kind: string; payload: unknown } }
  | { type: 'host_status'; host: string; status: MachineStatus }
  | { type: 'resync' }

type ControlMessage =
  { id: number; response: { Ok: { method: string; params: unknown } } | { Err: unknown } } | { event: EventFrame }

export function decodeControlMessage(raw: string): ControlMessage {
  if (raw.length > MAX_FRAME_BYTES || (raw.length * 3 > MAX_FRAME_BYTES && utf8ByteLength(raw) > MAX_FRAME_BYTES)) {
    throw new Error('Control message exceeds frame limit')
  }
  let value: unknown
  try {
    value = JSON.parse(raw)
  } catch {
    throw new Error('Invalid control message JSON')
  }
  if (!record(value)) throw new Error('Invalid control message')
  if ('id' in value) {
    if (
      Object.keys(value).length !== 2 ||
      !Number.isSafeInteger(value.id) ||
      Number(value.id) < 0 ||
      !record(value.response) ||
      Object.keys(value.response).length !== 1
    ) {
      throw new Error('Invalid control response ID or envelope')
    }
    const response = value.response
    if ('Ok' in response) {
      if (!record(response.Ok) || typeof response.Ok.method !== 'string' || !('params' in response.Ok)) {
        throw new Error('Invalid control success response')
      }
    } else if (!('Err' in response) || Object.keys(response).length !== 1) {
      throw new Error('Invalid control error response')
    }
    return value as ControlMessage
  }
  if (Object.keys(value).length === 1 && record(value.event)) {
    const frame = value.event
    if (frame.type === 'resync' && Object.keys(frame).length === 1) return value as ControlMessage
    if (
      frame.type === 'host_status' &&
      typeof frame.host === 'string' &&
      record(frame.status) &&
      typeof frame.status.state === 'string' &&
      ['connected', 'unreachable', 'idle'].includes(frame.status.state) &&
      (frame.status.lastError === null || typeof frame.status.lastError === 'string')
    )
      return value as ControlMessage
    if (
      frame.type === 'host' &&
      (frame.host == null || typeof frame.host === 'string') &&
      record(frame.event) &&
      typeof frame.event.kind === 'string' &&
      'payload' in frame.event
    ) {
      return value as ControlMessage
    }
  }
  throw new Error('Invalid control message')
}
