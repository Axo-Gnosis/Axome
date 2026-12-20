export function getErrorMessage(error: unknown): string {
  if (error instanceof Error) return error.message
  // Structured backend errors arrive as plain objects; file races have no message field.
  const structured = error as { message?: unknown; kind?: unknown } | null
  if (typeof structured?.message === 'string') return structured.message
  if (structured?.kind === 'conflict') return 'File changed on disk'
  if (structured?.kind === 'deleted') return 'File deleted on disk'
  return String(error)
}

/** The folder does not exist; an unreadable folder or an unreachable machine is a different error. */
export function isFolderMissing(error: unknown): error is { kind: 'folderMissing'; path: string; message: string } {
  return (error as { kind?: unknown } | null)?.kind === 'folderMissing'
}

/** Only a routing failure for this specific peer permits skipping remote cleanup. */
export function isHostUnavailable(error: unknown, host: string | null): boolean {
  const failure = error as { kind?: unknown; host?: unknown } | null
  return host !== null && failure?.kind === 'hostUnavailable' && failure.host === host
}

export function describeClientError(error: unknown): string {
  if (error instanceof Error) {
    return error.stack ? `${error.name}: ${error.message}\n${error.stack}` : `${error.name}: ${error.message}`
  }

  if (typeof error === 'string') {
    return error
  }

  try {
    return JSON.stringify(error, null, 2)
  } catch {
    return String(error)
  }
}

export function logClientError(label: string, detail: Record<string, unknown>): void {
  console.error(`[axome] ${label}`, detail)
  if (typeof window !== 'undefined') {
    ;(window as Window & { __AXOME_LAST_CLIENT_ERROR__?: Record<string, unknown> }).__AXOME_LAST_CLIENT_ERROR__ = detail
  }
}
