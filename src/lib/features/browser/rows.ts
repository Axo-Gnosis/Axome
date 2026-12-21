import type { FolderEntry, MachineState } from '$lib/types/backend'

export type Row = { key: string; label: string; detail: string; section: string; disabled?: boolean } & (
  | { kind: 'folder'; path: string }
  | { kind: 'file'; path: string }
  | { kind: 'machine'; host: string | null; state: MachineState; lastError: string | null }
)

export const folderKey = (path: string) => `folder:${path}`
export const fileKey = (path: string) => `file:${path}`
export const machineKey = (host: string | null) => `machine:${host ?? ''}`

export function entryRow(entry: FolderEntry): Row {
  const base = { path: entry.path, label: entry.name, detail: '' }
  return entry.is_dir
    ? { ...base, key: folderKey(entry.path), kind: 'folder', section: 'Folders' }
    : { ...base, key: fileKey(entry.path), kind: 'file', section: 'Files' }
}
