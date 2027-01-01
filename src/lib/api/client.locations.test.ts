import assert from 'node:assert/strict'
import test from 'node:test'
import { isFolderMissing } from '$lib/utils/client-error'
import { locationKey } from '$lib/utils/location'
import { dispatchHostEvent, qualifyReply, routeRequest } from './client.locations'
import { normalizeWireError } from './client.protocol'

const host = 'a'.repeat(64)
const path = '/p#?%'
const key = locationKey(host, path)
const other = locationKey('b'.repeat(64), path)

test('only location arguments determine the destination, and nested schemas keep their casing', () => {
  const cases: [string, object, object][] = [
    ['folder_resolve', { path: key }, { path }],
    ['file_write', { folderPath: key, content: other }, { folder_path: path, content: other }],
    ['chat_prompt', { folderPath: key, parts: [{ path: other }] }, { folder_path: path, parts: [{ path: other }] }],
    ['axo_extensions_get', { scopeFolder: key }, { scope_folder: path }],
    [
      'file_paste',
      { folderPath: key, sources: [key], renameMap: { [key]: 'new' } },
      { folder_path: path, sources: [path], rename_map: { [path]: 'new' } }
    ],
    ['file_paste_collisions', { folderPath: key, sources: [key] }, { folder_path: path, sources: [path] }],
    ['git_worktree_default_path', { path: key, root: key }, { path, root: path }],
    [
      'git_worktree',
      { path: key, op: { kind: 'add', destination: key } },
      { path, op: { kind: 'add', destination: path } }
    ],
    ['lsp_start', { folderPath: key, rootPath: key }, { folder_path: path, root_path: path }],
    ['lsp_start', { folderPath: key, rootPath: other }, { folder_path: path, root_path: other }]
  ]
  for (const kind of ['remove', 'migrate']) {
    cases.push([
      'git_worktree',
      { path: key, op: { kind, worktreePath: key } },
      { path, op: { kind, worktreePath: path } }
    ])
  }
  for (const [method, values, params] of cases) assert.deepEqual(routeRequest(method, values), { host, params }, method)
  const transfer = { sourceHost: host, folderPath: path, sessionId: 's', targetHost: null, targetFolder: '/to' }
  assert.deepEqual(routeRequest('chat_move', transfer), {
    host: null,
    params: { source_host: host, folder_path: path, session_id: 's', target_host: null, target_folder: '/to' }
  })
  for (const method of ['folder_home', 'chats_list', 'active_work_list', 'list_completed_terminals'])
    assert.deepEqual(routeRequest(method, {}, host), { host, params: {} }, method)
  assert.deepEqual(routeRequest('lsp_stop', { sessionId: 's' }, host), { host, params: { session_id: 's' } })
})

test('an explicit host owns unqualified paths and refuses locations on another machine', () => {
  assert.deepEqual(routeRequest('axo_extensions_get', { scopeFolder: key }, host), {
    host,
    params: { scope_folder: path }
  })
  assert.deepEqual(routeRequest('axo_extensions_get', { scopeFolder: path }, host), {
    host,
    params: { scope_folder: path }
  })
  for (const explicit of [null, 'b'.repeat(64)])
    assert.throws(() => routeRequest('axo_extensions_get', { scopeFolder: key }, explicit), /Invalid argument/)
})

test('paste and worktree operations reject mixed machines, including unqualified paths', () => {
  for (const foreign of [path, other]) {
    const cases: [string, object][] = [
      ['file_paste', { folderPath: key, sources: [key], renameMap: { [foreign]: 'new' } }],
      ['file_paste_collisions', { folderPath: key, sources: [foreign] }],
      ['file_paste', { folderPath: foreign, sources: [key] }],
      ['git_worktree_default_path', { path: key, root: foreign }],
      ['git_worktree', { path: key, op: { kind: 'add', destination: foreign } }],
      ['git_worktree', { path: key, op: { kind: 'migrate', worktreePath: foreign } }]
    ]
    for (const [method, values] of cases) assert.throws(() => routeRequest(method, values), /Invalid argument/, method)
  }
})

test('remote results qualify only documented locations, including structured errors', () => {
  const cases: [string, unknown, unknown][] = [
    ['folder_resolve', { path }, { path: key }],
    ['folder_home', path, key],
    ['folder_working_directory', path, key],
    ['chats_home', path, key],
    ['memory_ensure_bank', path, key],
    ['folder_path_root', { path }, { path: key }],
    ['folder_list_entries', [{ path }], [{ path: key }]],
    ['chat_resolve_link', { kind: 'file', path }, { kind: 'file', path: key }],
    ['chat_resolve_link', { kind: 'virtual', path }, { kind: 'virtual', path }],
    ['file_paste', [{ source: path, destination: path }], [{ source: key, destination: path }]],
    ['file_paste_collisions', [{ source: path, destination: path }], [{ source: key, destination: path }]],
    ['settings_open_folder_file', { path }, { path: key }],
    ['list_completed_terminals', [{ folderPath: path }], [{ folderPath: key }]],
    ['chats_list', { chats: [{ folderPath: path }] }, { chats: [{ folderPath: key }] }],
    [
      'active_work_list',
      { chats: [{ folderPath: path }], terminals: [{ folderPath: path }] },
      { chats: [{ folderPath: key }], terminals: [{ folderPath: key }] }
    ],
    [
      'git_worktree_list',
      { commonDir: path, mainPath: path, worktrees: [{ path }] },
      { commonDir: key, mainPath: key, worktrees: [{ path: key }] }
    ],
    ['git_worktree_default_path', path, key],
    ['git_worktree', { kind: 'added', path }, { kind: 'added', path: key }],
    ['git_worktree', { kind: 'migrated', mainPath: path }, { kind: 'migrated', mainPath: key }],
    [
      'git_list_branches',
      [{ worktreePath: path }, { worktreePath: null }],
      [{ worktreePath: key }, { worktreePath: null }]
    ]
  ]
  for (const [method, input, expected] of cases) assert.deepEqual(qualifyReply(method, host, input), expected, method)
  assert.deepEqual(normalizeWireError({ kind: 'branch_in_worktree', branch: 'dev', path }, host), {
    kind: 'branchInWorktree',
    branch: 'dev',
    path: key,
    message: `Branch 'dev' is checked out in the worktree at ${key}`
  })
  assert.deepEqual(normalizeWireError({ kind: 'worktree_has_changes', path, message: 'dirty' }, host), {
    kind: 'worktreeHasChanges',
    path: key,
    message: 'dirty'
  })
  assert.deepEqual(normalizeWireError({ kind: 'deleted', path }, host), { kind: 'deleted', path })
  // Only a folder that does not exist may offer Continue / Fork elsewhere.
  const missing = normalizeWireError({ kind: 'folder_missing', path }, host)
  assert.deepEqual(missing, { kind: 'folderMissing', path: key, message: `Folder not found: ${key}` })
  assert.ok(isFolderMissing(missing))
  for (const kind of ['not_found', 'io', 'invalid_argument'])
    assert.ok(!isFolderMissing(normalizeWireError({ kind, message: 'x' }, host)), kind)
  assert.ok(!isFolderMissing(normalizeWireError({ kind: 'host_unavailable', host, message: 'x' }, host)))
  assert.deepEqual(normalizeWireError({ kind: 'share_slug_taken', slug: 'demo', message: 'taken' }, host), {
    kind: 'shareSlugTaken',
    slug: 'demo',
    message: 'taken'
  })
  assert.deepEqual(
    normalizeWireError({ kind: 'share_host_unavailable', host: 'share.example', message: 'down' }, host),
    {
      kind: 'shareHostUnavailable',
      host: 'share.example',
      message: 'down'
    }
  )
})

test('host events retain relative fields and filter remote machine changes', () => {
  const events: [string, unknown, unknown][] = [
    ['files_changed', { folder_path: path, dirs: ['src'] }, { folder_path: key, dirs: ['src'] }],
    ['git_changed', { folder_path: path }, { folder_path: key }],
    ['file_deleted', path, { filePath: key }],
    [
      'settings_changed',
      { folder_path: path, diagnostics: [{ path }] },
      { folder_path: key, diagnostics: [{ path: key }] }
    ],
    ['settings_changed', { diagnostics: [{ path }] }, { diagnostics: [{ path: key }] }],
    ['tasks_changed', path, key],
    ['nix_changed', path, { folderPath: key }],
    ['chats_changed', null, { server: host }],
    ['projects_changed', null, { server: host }],
    ['notes_changed', path, { folderPath: key }],
    ['active_work_changed', null, { server: host }],
    ['models_changed', null, { server: host }],
    ['usage_changed', null, { server: host }],
    ['extensions_changed', null, { server: host }],
    ['extension_stopped', { folder: path, problem: path }, { folder: key, problem: path, server: host }],
    ['memory_capture_changed', { capture: { folderPath: path } }, { capture: { folderPath: path }, server: host }]
  ]
  const received: unknown[] = []
  const emit = (...args: unknown[]) => received.push(args)
  for (const [kind, payload, expected] of events) {
    dispatchHostEvent(host, { kind, payload }, emit)
    assert.deepEqual(received.splice(0), [[kind.replaceAll('_', '-'), expected]], kind)
  }
  dispatchHostEvent(
    host,
    { kind: 'file_moved', payload: { folder_path: path, old_path: '/old', new_path: path, replace_destination: true } },
    emit
  )
  assert.deepEqual(received.splice(0), [
    ['file-deleted', { filePath: key }],
    ['file-path-changed', { folderPath: key, oldPath: locationKey(host, '/old'), newPath: key }]
  ])
  for (const source of [host, null]) {
    dispatchHostEvent(source, { kind: 'machines_changed', payload: null }, emit)
  }
  assert.deepEqual(received.splice(0), [['machines-changed', null]])
  for (const source of [host, null]) {
    dispatchHostEvent(source, { kind: 'shares_changed', payload: null }, emit)
  }
  assert.deepEqual(received.splice(0), [
    ['shares-changed', { server: host }],
    ['shares-changed', { server: null }]
  ])
  dispatchHostEvent(host, { kind: 'from_a_newer_peer', payload: null }, emit)
  assert.deepEqual(received, [])
})
