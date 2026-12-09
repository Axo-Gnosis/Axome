import assert from 'node:assert/strict'
import test, { afterEach, beforeEach, mock } from 'node:test'
import { installPlatform, type Platform } from '$lib/platform'
import type { DiffSource, OpenChatItem, RightTab } from './model'
import {
  flushWorkbench,
  loadLastActiveProject,
  loadOpenItems,
  loadRightPanes,
  saveLastActiveProject,
  saveOpenItems,
  saveRightPanes,
  stopWorkbenchPersistence
} from './persistence'

function storage(): Storage {
  const entries = new Map<string, string>()
  return {
    get length() {
      return entries.size
    },
    key: (index) => [...entries.keys()][index] ?? null,
    getItem: (key) => entries.get(key) ?? null,
    setItem: (key, value) => void entries.set(key, value),
    removeItem: (key) => void entries.delete(key),
    clear: () => entries.clear()
  }
}

const storageNames = ['localStorage', 'sessionStorage'] as const
const descriptors = storageNames.map((name) => Object.getOwnPropertyDescriptor(globalThis, name))

function useStorage(name: (typeof storageNames)[number], value: Storage): void {
  Object.defineProperty(globalThis, name, { configurable: true, value })
}

function useClient(clientId: string, session: Storage | null): void {
  useStorage('sessionStorage', session ?? storage())
  // Persistence uses only the native discriminator and, on desktop, the label.
  installPlatform({ clientId, native: session ? null : {} } as Platform)
}

beforeEach(() => useStorage('localStorage', storage()))
afterEach(() => {
  mock.timers.reset()
  storageNames.forEach((name, index) => {
    const descriptor = descriptors[index]
    if (descriptor) Object.defineProperty(globalThis, name, descriptor)
    else Reflect.deleteProperty(globalThis, name)
  })
})

function queuePanes(name: string): void {
  saveRightPanes(() => ({
    [`/${name}`]: { tabs: [], activeTabId: null, splitOpen: false, workMode: true }
  }))
}

function queueChats(name: string): void {
  saveOpenItems(() => [
    {
      kind: 'chat',
      key: `chat:${name}`,
      folderPath: `/${name}`,
      sessionId: `host-${name}`,
      title: name
    }
  ])
}

function writeLayout(name: string): void {
  queuePanes(name)
  queueChats(name)
  saveLastActiveProject(`/${name}`)
  flushWorkbench()
}

function assertLayout(panes: string | null, chats = panes, active = panes): void {
  assert.deepEqual(Object.keys(loadRightPanes()), panes ? [`/${panes}`] : [])
  assert.deepEqual(
    loadOpenItems().map(({ key }) => key),
    chats ? [`chat:${chats}`] : []
  )
  assert.equal(loadLastActiveProject(), active ? `/${active}` : null)
}

test('ignores legacy keys and initializes a seedless web tab only once', () => {
  localStorage.setItem(
    'axome:right-pane:v1',
    JSON.stringify({ '/legacy': { tabs: [], activeTabId: null, splitOpen: false, workMode: true } })
  )
  localStorage.setItem(
    'axome:open-items:v1',
    JSON.stringify([{ kind: 'chat', folderPath: '/legacy', sessionId: 'legacy', title: 'Legacy' }])
  )
  localStorage.setItem('axome:active-project:v1', JSON.stringify({ target: 'local', folderPath: '/legacy' }))

  useClient('desktop-window', null)
  assertLayout(null)

  const emptyTab = storage()
  useClient('document-1', emptyTab)
  assertLayout(null)

  useClient('document-2', storage())
  writeLayout('new')
  useClient('document-1-reloaded', emptyTab)
  assertLayout(null)
})

test('desktop windows restore independently after either window flushes', () => {
  useClient('window-a', null)
  writeLayout('a')
  useClient('window-b', null)
  assertLayout(null)
  writeLayout('b')

  useClient('window-a', null)
  assertLayout('a')
  writeLayout('a-updated')
  saveLastActiveProject(null)
  useClient('window-b', null)
  assertLayout('b')
  useClient('window-a', null)
  assertLayout('a-updated', 'a-updated', null)
})

test('web tabs diverge and a fresh tab receives the last writer’s whole snapshot', () => {
  const tabA = storage()
  const tabB = storage()

  useClient('document-a', tabA)
  writeLayout('a')
  useClient('document-b', tabB)
  assertLayout('a')
  writeLayout('b')

  useClient('document-a', tabA)
  saveLastActiveProject(null)
  useClient('document-b', tabB)
  queueChats('b-updated')
  flushWorkbench()

  useClient('document-a-reloaded', tabA)
  assertLayout('a', 'a', null)
  queuePanes('a-updated')
  flushWorkbench()
  useClient('document-b-reloaded', tabB)
  assertLayout('b', 'b-updated', 'b')

  assert.equal(localStorage.length, 1)
  const seed = JSON.parse(localStorage.getItem(localStorage.key(0)!)!)
  assert.equal(seed.activeProject, null)
  useClient('document-c', storage())
  assertLayout('a-updated', 'a', null)
})

test('local and remote folders with the same path keep separate panes and focus', () => {
  const paths = ['/repo', 'axome://host1/repo', 'axome://host2/repo']
  useClient('window', null)
  saveRightPanes(() =>
    Object.fromEntries(
      paths.map((path) => [
        path,
        {
          tabs: [],
          activeTabId: null,
          splitOpen: false,
          workMode: true
        }
      ])
    )
  )
  flushWorkbench()
  for (const path of paths) {
    saveLastActiveProject(path)
    assert.equal(loadLastActiveProject(), path)
  }
  assert.deepEqual(Object.keys(loadRightPanes()), paths)
})

test('restores pane order, selection and disk authority without persisting claims or terminal runtime state', () => {
  useClient('window', null)
  const folderPath = '/repo'
  const sources: DiffSource[] = [
    { kind: 'working', staged: false, scopePath: null, revealNonce: 30 },
    { kind: 'commit', commitHash: 'commit', shortHash: 'short', message: 'message' },
    { kind: 'stash', stashIndex: 1, message: 'stash' },
    { kind: 'range', base: 'base', baseLabel: 'Base', target: null, targetLabel: 'Working Tree' },
    { kind: 'compare', left: { kind: 'file', path: 'left' }, right: { kind: 'file', path: 'right' } },
    {
      kind: 'chat',
      sessionId: 'session',
      scope: 'turn',
      label: 'Turn',
      files: [
        {
          path: 'file.txt',
          status: 'added',
          before: null,
          after: { sessionId: 'child', sha: 'new' },
          note: null,
          additions: 2,
          deletions: null,
          unfinished: false
        }
      ],
      revealNonce: 31
    },
    { kind: 'compare', left: { kind: 'clipboard', content: 'not saved' }, right: { kind: 'file', path: 'right' } }
  ]
  const file: RightTab = {
    kind: 'text',
    id: 'file',
    folderPath,
    target: { kind: 'disk', path: 'axome://elsewhere/file\\name.txt#L2:3' },
    claimPath: 'axome://elsewhere/file\\name.txt#L2:3',
    temporary: false
  }
  const snapshot: RightTab = {
    kind: 'text',
    folderPath,
    id: 'snapshot',
    temporary: false,
    target: { kind: 'snapshot', filePath: 'sub/file.txt', gitRef: 'revision', refLabel: 'Snapshot' }
  }
  const terminal: RightTab = {
    kind: 'terminal',
    folderPath,
    id: 'terminal',
    runId: 'shell-run',
    terminalKind: 'shell',
    preset: 'interactive',
    taskId: null,
    label: 'Shell',
    temporary: false,
    status: 'running',
    exitCode: 0
  }
  // Local desktop runs end with the app; only host runs are worth reattaching.
  const remote = 'axome://host/repo'
  const remoteTerminal: RightTab = { ...terminal, folderPath: remote, id: 'remote-terminal', runId: 'remote-run' }
  const tabs: RightTab[] = [
    file,
    snapshot,
    ...sources.map((source): RightTab => ({
      kind: 'diff',
      id: source.kind,
      folderPath,
      source,
      initialFile: 'file.txt',
      temporary: source.kind !== 'compare'
    })),
    terminal,
    { kind: 'text', id: 'untitled', folderPath, target: { kind: 'untitled', name: 'Untitled-1' }, temporary: false }
  ]
  saveRightPanes(() => ({
    [folderPath]: { tabs, activeTabId: snapshot.id, splitOpen: true, workMode: true },
    '/empty': { tabs: [], activeTabId: null, splitOpen: true, workMode: true },
    [remote]: { tabs: [remoteTerminal], activeTabId: null, splitOpen: false, workMode: false }
  }))
  flushWorkbench()

  const raw = JSON.parse(localStorage.getItem('axome:workbench:desktop:v1:window:rightPanes')!)
  assert.equal('activeTabId' in raw[folderPath], false)
  assert.equal(raw[folderPath].tabs.length, 8)
  assert.equal('claim' in raw[folderPath].tabs[0], false)
  assert.deepEqual(raw[remote].tabs, [
    {
      kind: 'terminal',
      folderPath: remote,
      runId: 'remote-run',
      terminalKind: 'shell',
      preset: 'interactive',
      taskId: null,
      label: 'Shell'
    }
  ])
  assert.equal('revealNonce' in raw[folderPath].tabs[2].source, false)
  assert.equal('revealNonce' in raw[folderPath].tabs[7].source, false)

  const restored = loadRightPanes()
  const pane = restored[folderPath]
  assert.equal(pane.activeTabId, pane.tabs[1].id)
  assert.equal(pane.splitOpen, true)
  assert.equal(pane.workMode, true)
  assert.equal(restored['/empty'].splitOpen, false)
  const ids = pane.tabs.map((tab) => tab.id)
  assert.equal(new Set(ids).size, tabs.length - 3)
  const [restoredTerminal] = restored[remote].tabs
  assert.ok(restoredTerminal.kind === 'terminal')
  assert.deepEqual(
    [restoredTerminal.runId, restoredTerminal.status, restoredTerminal.exitCode],
    ['remote-run', 'unknown', null]
  )
  assert.ok(ids.every((id) => id.startsWith('tab-') && !tabs.some((tab) => tab.id === id)))
  assert.deepEqual(
    pane.tabs.map((tab) => {
      if (tab.kind === 'text') return tab.target
      assert.ok(tab.kind === 'diff')
      assert.equal(tab.initialFile, 'file.txt')
      return tab.source
    }),
    [
      file.target,
      snapshot.target,
      ...sources.slice(0, -1).map((source) => ('revealNonce' in source ? { ...source, revealNonce: 0 } : source))
    ]
  )
})

test('migrates relative text and rejects malformed or cross-pane records without losing their neighbors', () => {
  useClient('window', null)
  const folderPath = '/repo'
  const diff = (source: unknown) => ({ kind: 'diff', folderPath, source, initialFile: null, temporary: false })
  const file = (path: string) => ({ kind: 'file', path })
  const compare = { kind: 'compare', left: file('left.txt'), right: file('right.txt') }
  localStorage.setItem(
    'axome:workbench:desktop:v1:window:rightPanes',
    JSON.stringify({
      [folderPath]: {
        splitOpen: true,
        tabs: [
          diff({ kind: 'unknown' }),
          diff({ kind: 'working', staged: false }),
          diff({ kind: 'working', staged: 'false' }),
          diff({ kind: 'commit', commitHash: 'hash', message: 'Missing short hash' }),
          diff({ kind: 'stash', stashIndex: -1, message: 'Invalid index' }),
          { kind: 'text', folderPath, filePath: 'file.txt', temporary: false },
          { kind: 'text', folderPath, filePath: '../invalid', temporary: false },
          { kind: 'text', folderPath, filePath: 'snapshot.txt', gitRef: 'rev', temporary: false },
          { kind: 'text', folderPath, target: { kind: 'disk', path: 'axome:///ambiguous' } },
          { kind: 'text', folderPath: '/other', target: { kind: 'disk', path: '/valid' } },
          diff({ kind: 'range', base: 'base', baseLabel: 'Base', target: [], targetLabel: 'Head' }),
          diff({ kind: 'compare', left: file('left.txt') }),
          diff({ ...compare, left: { kind: 'clipboard', content: 'Never persisted' } }),
          diff(compare),
          diff({ kind: 'turn', sessionId: 'session', turnId: 'turn', label: 'Turn', files: [] }),
          diff({ kind: 'chat', sessionId: 'session', scope: 'turn', label: 'Turn', files: [{ path: 'file.txt' }] }),
          diff(null)
        ]
      },
      '/other': { workMode: true, tabs: [] }
    })
  )

  const panes = loadRightPanes()
  const pane = panes[folderPath]
  assert.deepEqual(
    pane.tabs.map((tab) => (tab.kind === 'text' ? tab.target : tab.kind === 'diff' ? tab.source : tab)),
    [
      { kind: 'working', staged: false, scopePath: null, revealNonce: 0 },
      { kind: 'disk', path: '/repo/file.txt' },
      { kind: 'snapshot', filePath: 'snapshot.txt', gitRef: 'rev', refLabel: undefined },
      compare
    ]
  )
  assert.equal(pane.activeTabId, pane.tabs.at(-1)?.id)
  assert.equal(pane.splitOpen, true)
  assert.equal(panes['/other'].workMode, true)
})

test('reads the previous shape from scoped storage only', () => {
  useClient('window', null)
  const key = 'axome:workbench:desktop:v1:window:'
  localStorage.setItem(`${key}activeProject`, JSON.stringify({ target: 'host', folderPath: 'axome://host/repo/' }))
  localStorage.setItem(
    `${key}rightPanes`,
    JSON.stringify({
      'local:/repo': { tabs: [{ kind: 'text', folderPath: '/repo', filePath: 'legacy.txt' }], workMode: true },
      'host:/repo': {
        tabs: [{ kind: 'text', folderPath: 'axome://host/repo', filePath: 'legacy.txt' }],
        workMode: true
      }
    })
  )
  assert.equal(loadLastActiveProject(), 'axome://host/repo')
  assert.deepEqual(Object.keys(loadRightPanes()), ['/repo', 'axome://host/repo'])
})

test('restores client IDs and keeps equal session IDs on separate hosts', () => {
  useClient('window', null)
  const items: OpenChatItem[] = [
    { kind: 'chat', key: 'chat:local', folderPath: '/repo', sessionId: 'same', title: 'Local' },
    { kind: 'chat', key: 'chat:remote-a', folderPath: 'axome://a/repo', sessionId: 'same', title: 'Remote' },
    {
      kind: 'chat',
      key: 'chat:remote-b',
      folderPath: 'axome://b/repo',
      sessionId: 'same',
      title: 'Child',
      isChild: true
    }
  ]
  saveOpenItems(() => [
    ...items,
    { ...items[1], key: 'chat:duplicate', folderPath: 'axome://a/repo/' },
    { ...items[0], key: 'chat:unbound', sessionId: null }
  ])
  flushWorkbench()
  assert.deepEqual(loadOpenItems(), items)
})

test('assigns legacy retained chats a client ID once', () => {
  useClient('window', null)
  localStorage.setItem(
    'axome:workbench:desktop:v1:window:openItems',
    JSON.stringify([{ kind: 'chat', folderPath: 'axome://host/repo/', sessionId: 'saved', title: 'Saved Chat' }])
  )
  const [item] = loadOpenItems()
  assert.match(item.key, /^chat:/)
  assert.notEqual(item.key, 'chat:saved')
  assert.equal(item.folderPath, 'axome://host/repo')
  assert.deepEqual(loadOpenItems(), [item])
})

test('retries a failed debounced write on close without retrying its successful sibling', () => {
  useClient('window', null)
  mock.timers.enable({ apis: ['setTimeout'] })
  const store = localStorage
  const setItem = store.setItem
  const attempts: string[] = []
  const panesKey = 'axome:workbench:desktop:v1:window:rightPanes'
  const chatsKey = 'axome:workbench:desktop:v1:window:openItems'
  let writable = false
  store.setItem = (key, value) => {
    attempts.push(key)
    if (key === panesKey && !writable) throw new Error('Pane storage unavailable')
    setItem(key, value)
  }

  queuePanes('panes')
  mock.timers.tick(200)
  mock.timers.tick(1000)
  assert.deepEqual(attempts, [panesKey])

  queueChats('chats')
  assert.throws(flushWorkbench, /Pane storage unavailable/)
  assertLayout(null, 'chats')
  assert.deepEqual(attempts, [panesKey, panesKey, chatsKey])

  // Cancel leaves the dirty producer eligible for the next close attempt.
  writable = true
  flushWorkbench()
  mock.timers.tick(200)
  assertLayout('panes', 'chats', null)
  assert.deepEqual(attempts, [panesKey, panesKey, chatsKey, panesKey])
})

test('a throwing producer stays dirty and produces the latest state on retry', () => {
  useClient('window', null)
  mock.timers.enable({ apis: ['setTimeout'] })
  let item: OpenChatItem | undefined
  saveOpenItems(() => {
    if (!item) throw new Error('Chat layout not ready')
    return [item]
  })

  mock.timers.tick(200)
  assert.throws(flushWorkbench, /Chat layout not ready/)
  assertLayout(null)

  item = { kind: 'chat', key: 'chat:latest', folderPath: '/latest', sessionId: 'session', title: 'Latest' }
  flushWorkbench()
  assertLayout(null, 'latest')
})

test('a web seed write failure stays dirty even after the tab snapshot was updated', () => {
  const tab = storage()
  useClient('document', tab)
  const seed = localStorage
  Object.defineProperty(globalThis, 'localStorage', {
    configurable: true,
    get: () => {
      throw new Error('Seed storage unavailable')
    }
  })

  queueChats('chat')
  assert.throws(flushWorkbench, /Seed storage unavailable/)
  assertLayout(null, 'chat')
  assert.equal(seed.length, 0)

  useStorage('localStorage', seed)
  flushWorkbench()
  useClient('new-document', storage())
  assertLayout(null, 'chat')
  assert.equal(seed.length, 1)
})

// Keep this last: a committed teardown is terminal for this document.
test('committed teardown discards queued writes and prevents future saves', () => {
  useClient('window', null)
  mock.timers.enable({ apis: ['setTimeout'] })
  writeLayout('working')
  assertLayout('working')

  queuePanes('pending')
  queueChats('pending')
  stopWorkbenchPersistence()
  mock.timers.tick(200)
  flushWorkbench()
  writeLayout('too-late')
  assertLayout('working')

  const tab = storage()
  useClient('document', tab)
  assertLayout(null)
  assert.equal(tab.length, 0)
})
