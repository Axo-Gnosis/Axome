import { locationKey, splitLocation } from '$lib/utils/location'
import { isPathWithin } from '$lib/utils/paths'

export type DiskTarget = { kind: 'disk'; path: string; readOnly?: boolean }
export type SnapshotTarget = { kind: 'snapshot'; filePath: string; gitRef: string; refLabel?: string }
export type TextTarget = DiskTarget | SnapshotTarget | { kind: 'untitled'; name: string }

/** Filesystem paths, not URLs: backslashes, fragments and colons are literal. */
export function isRelativeDocumentPath(value: unknown): value is string {
  return (
    typeof value === 'string' &&
    !value.includes('\0') &&
    value.split('/').every((part) => part !== '' && part !== '.' && part !== '..')
  )
}

export function isAbsoluteDocumentPath(value: unknown): value is string {
  if (typeof value !== 'string') return false
  const remote = splitLocation(value)
  if (remote.host && !/^[\w.-]+$/.test(remote.host)) return false
  const path = remote.path
  return path.startsWith('/') && (path === '/' || isRelativeDocumentPath(path.slice(1)))
}

export function projectDiskTarget(folderPath: string, filePath: string): DiskTarget {
  if (!isRelativeDocumentPath(filePath)) throw new Error(`Invalid project file path: ${filePath}`)
  return { kind: 'disk', path: `${folderPath.replace(/\/$/, '')}/${filePath}` }
}

export function diskLocation(path: string): { folderPath: string; filePath: string } {
  const remote = splitLocation(path)
  const hostPath = remote.path
  const slash = hostPath.lastIndexOf('/')
  return {
    folderPath: locationKey(remote.host, hostPath.slice(0, slash) || '/'),
    filePath: hostPath.slice(slash + 1)
  }
}

export function diskProjectRelative(folderPath: string, path: string): string | null {
  if (!isPathWithin(folderPath, path)) return null
  const relative = path.slice(folderPath.replace(/\/$/, '').length + 1)
  return relative || null
}

export function textProjectFile({ folderPath, target }: { folderPath: string; target: TextTarget }): string | null {
  if (target.kind === 'snapshot') return target.filePath
  return target.kind === 'disk' ? diskProjectRelative(folderPath, target.path) : null
}

export function textTargetName(target: TextTarget): string {
  if (target.kind === 'untitled') return target.name
  const path = target.kind === 'disk' ? target.path : target.filePath
  return path.slice(path.lastIndexOf('/') + 1)
}

/** Disk identity belongs to the host-qualified entry, not its pane. */
export function textDocumentKey(target: TextTarget, tabId: string): string {
  return target.kind === 'disk' ? target.path : tabId
}
