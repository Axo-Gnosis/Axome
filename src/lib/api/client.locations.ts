import type {
  ActiveWorkSnapshot,
  BranchSummary,
  ChatLinkTarget,
  EffectiveSettingsPayload,
  GitWorktreeList,
  GitWorktreeOp,
  GitWorktreeResult,
  SettingsDiagnostic
} from '$lib/types/backend'
import { hostOf, locationKey, splitLocation } from '$lib/utils/location'
import { toWireParams } from './client.protocol'

type Host = string | null
export type Owners = { runHosts: Map<string, Host>; lspHosts: Map<string, Host> }

function sameHost(host: Host, key: string): string {
  const location = splitLocation(key)
  if (location.host !== host) throw new Error('Invalid argument: paths must be on the same machine')
  return location.path
}

function owner(hosts: Map<string, Host>, id: unknown): Host {
  const host = hosts.get(id as string)
  if (host === undefined) throw new Error('Invalid argument: unknown stream owner')
  return host
}

/** Only route arguments are locations. Content, URLs, refs and project-relative paths
 * are domain data, even if their text happens to look like a location key. */
export function routeRequest(method: string, values: object, owners: Owners, hostFolder?: string | null) {
  const params = toWireParams(values)
  switch (method) {
    case 'project_add':
    case 'project_remove':
    case 'project_touch':
      return { host: null, params }
    case 'active_work_list':
      return { host: typeof params.server === 'string' ? params.server : hostOf(hostFolder), params: {} }
    case 'lsp_stop':
      return { host: owner(owners.lspHosts, params.session_id), params }
    case 'run_status':
      return { host: owner(owners.runHosts, params.run_id), params }
  }

  let host: Host = null
  for (const key of ['path', 'folder_path', 'project_path']) {
    const value = params[key]
    if (typeof value !== 'string') continue
    const location = splitLocation(value)
    if (location.host !== null) {
      host ??= location.host
      params[key] = sameHost(host, value)
    }
  }
  host ??= hostOf(hostFolder)
  switch (method) {
    case 'file_paste':
    case 'file_paste_collisions':
      params.sources = (params.sources as string[]).map((source) => sameHost(host, source))
      if (params.rename_map) {
        params.rename_map = Object.fromEntries(
          Object.entries(params.rename_map).map(([key, name]) => [sameHost(host, key), name])
        )
      }
      break
    case 'git_worktree': {
      const op = params.op as GitWorktreeOp
      if (op.kind === 'add') params.op = { ...op, destination: sameHost(host, op.destination) }
      if (op.kind === 'remove' || op.kind === 'migrate')
        params.op = { ...op, worktreePath: sameHost(host, op.worktreePath) }
      break
    }
    case 'git_worktree_default_path':
      if (typeof params.root === 'string') params.root = sameHost(host, params.root)
      break
    case 'lsp_start': {
      const root = splitLocation(params.root_path as string)
      if (root.host === host) params.root_path = root.path
      break
    }
  }
  return { host, params }
}

export function routeOpen(open: Record<string, unknown>, owners: Owners) {
  if (open.kind === 'lsp') return { host: owner(owners.lspHosts, open.session_id) ?? undefined, open }
  const key = 'project_path' in open ? 'project_path' : 'folder_path'
  const { host, path } = splitLocation(open[key] as string)
  return { host: host ?? undefined, open: { ...open, [key]: path } }
}

function qualifyDiagnostics(host: string, diagnostics: SettingsDiagnostic[]) {
  for (const diagnostic of diagnostics) {
    diagnostic.origin = 'host'
    diagnostic.path = locationKey(host, diagnostic.path)
  }
}

/** Mutate only fresh, decoded replies; no recursive path guessing. */
export function qualifyReply(method: string, host: string, value: unknown): unknown {
  const key = (path: string) => locationKey(host, path)
  switch (method) {
    case 'folder_resolve':
    case 'folder_path_root':
    case 'settings_open_folder_file': {
      const row = value as { path: string }
      row.path = key(row.path)
      break
    }
    case 'folder_list_entries':
      for (const entry of value as { path: string }[]) entry.path = key(entry.path)
      break
    case 'chat_resolve_link': {
      const target = value as ChatLinkTarget
      if (target.kind === 'file') target.path = key(target.path)
      break
    }
    case 'file_paste':
    case 'file_paste_collisions':
      for (const row of value as { source: string }[]) row.source = key(row.source)
      break
    case 'settings_get_effective':
      qualifyDiagnostics(host, (value as EffectiveSettingsPayload).diagnostics)
      break
    case 'list_completed_terminals':
      for (const item of value as { folderPath: string }[]) item.folderPath = key(item.folderPath)
      break
    case 'active_work_list': {
      const snapshot = value as ActiveWorkSnapshot
      for (const item of [...snapshot.chats, ...snapshot.terminals]) item.folderPath = key(item.folderPath)
      break
    }
    case 'git_worktree_list': {
      const list = value as GitWorktreeList
      list.commonDir = key(list.commonDir)
      if (list.mainPath != null) list.mainPath = key(list.mainPath)
      for (const tree of list.worktrees) tree.path = key(tree.path)
      break
    }
    case 'git_worktree_default_path':
      return key(value as string)
    case 'git_list_branches':
      for (const branch of value as BranchSummary[]) {
        if (branch.worktreePath != null) branch.worktreePath = key(branch.worktreePath)
      }
      break
    case 'git_worktree': {
      const result = value as GitWorktreeResult
      if (result.kind === 'added') result.path = key(result.path)
      if (result.kind === 'migrated') result.mainPath = key(result.mainPath)
      break
    }
  }
  return value
}

export function overlaySettings(remote: EffectiveSettingsPayload, local: EffectiveSettingsPayload) {
  const { window, typography, remotes } = local.settings
  Object.assign(remote.settings, { window, typography, remotes })
  remote.diagnostics.push(...local.diagnostics)
  return remote
}

export function dispatchHostEvent(
  host: Host,
  { kind, payload }: { kind: string; payload: unknown },
  emit: (name: string, payload: unknown) => void
): void {
  const key = (path: string) => locationKey(host, path)
  const data = payload as Record<string, unknown>
  switch (kind) {
    case 'machines_changed':
      if (host === null) emit('machines-changed', payload)
      return
    case 'service_config_changed':
      if (host === null) emit('service-config-changed', payload)
      return
    case 'projects_changed': {
      if (host !== null || !Array.isArray(data?.projects)) return
      if (
        data.projects.every(
          (project) =>
            typeof project?.path === 'string' &&
            Number.isInteger(project.addedAt) &&
            Number.isInteger(project.lastOpenedAt)
        )
      ) {
        emit('projects-changed', data.projects)
      }
      return
    }
    case 'file_moved': {
      if (!data) return
      const { folder_path, old_path, new_path, replace_destination } = data
      if (
        typeof folder_path !== 'string' ||
        typeof old_path !== 'string' ||
        typeof new_path !== 'string' ||
        typeof replace_destination !== 'boolean'
      )
        return
      const newPath = key(new_path)
      if (replace_destination) emit('file-deleted', { filePath: newPath })
      emit('file-path-changed', { folderPath: key(folder_path), oldPath: key(old_path), newPath })
      return
    }
    case 'file_deleted':
      if (typeof payload === 'string') emit('file-deleted', { filePath: key(payload) })
      return
    case 'files_changed':
    case 'git_changed':
    case 'settings_changed':
      if (typeof data.folder_path === 'string') data.folder_path = key(data.folder_path)
      if (kind === 'settings_changed' && host) qualifyDiagnostics(host, data.diagnostics as SettingsDiagnostic[])
      break
    case 'tasks_changed':
      if (typeof payload !== 'string') return
      payload = key(payload)
      break
    case 'nix_changed':
    case 'sessions_changed':
    case 'notes_changed':
      if (typeof payload !== 'string') return
      payload = { folderPath: key(payload) }
      break
    case 'active_work_changed':
    case 'models_changed':
    case 'usage_changed':
    case 'extensions_changed':
      payload = { server: host }
      break
    case 'extension_stopped':
    case 'memory_capture_changed':
      if (kind === 'extension_stopped' && typeof data.folder === 'string') data.folder = key(data.folder)
      payload = { ...data, server: host }
      break
    default:
      throw new Error(`Unknown host event: ${kind}`)
  }
  emit(kind.replaceAll('_', '-'), payload)
}
