import assert from 'node:assert/strict'
import test, { afterEach, beforeEach, mock } from 'node:test'
import { installPlatform, type Platform } from '$lib/platform'
import type { DiffSource, RightPane, RightTab } from './model'
import {
  flushWorkbench,
  forgetLastChat,
  loadLastChat,
  loadRightPanes,
  saveLastChat,
  saveRightPanes,
  stopWorkbenchPersistence
} from './persistence'

import { storage, useScratchStorage, useStorage } from './testStorage'

function useClient(clientId: string, session: Storage | null): void {
  useStorage('sessionStorage', session ?? storage())
  // Persistence uses only the native discriminator and, on desktop, the label.
  installPlatform({ clientId, native: session ? null : {} } as Platform)
}

let restoreStorage: () => void
beforeEach(() => {
  restoreStorage = useScratchStorage()
})
afterEach(() => {
  mock.timers.reset()
  restoreStorage()
})

/** Only a pane with tabs is saved. */
function pane(folderPath: string): RightPane {
  const target = { kind: 'disk' as const, path: `${folderPath}/file.txt` }
  return {
    tabs: [{ kind: 'text', id: 'tab', folderPath, target, temporary: false }],
    activeTabId: 'tab',
    layout: 'chat'
  }
}

function queuePanes(name: string): void {
  saveRightPanes(() => ({ [`/${name}`]: pane(`/${name}`) }))
}

function chat(name: string) {
  return { folderPath: '/' + name, sessionId: 'host-' + name }
}

function writeLayout(name: string): void {
  queuePanes(name)
  saveLastChat(chat(name))
  flushWorkbench()
}

function assertLayout(panes: string | null, last = panes): void {
  assert.deepEqual(Object.keys(loadRightPanes()), panes ? ['/' + panes] : [])
  assert.deepEqual(loadLastChat(), last ? chat(last) : null)
}

test('ignores legacy keys and initializes a seedless web tab only once', () => {
  localStorage.setItem('axome:right-pane:v1', JSON.stringify({ '/legacy': pane('/legacy') }))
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

test('a restored child keeps its root for inbox selection', () => {
  useClient('window', null)
  const child = { ...chat('child'), rootSessionId: 'root' }
  saveLastChat(child)
  assert.deepEqual(loadLastChat(), child)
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
  forgetLastChat(() => true)
  useClient('window-b', null)
  assertLayout('b')
  useClient('window-a', null)
  assertLayout('a-updated', null)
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
  forgetLastChat(() => true)
  useClient('document-b', tabB)
  saveLastChat(chat('b-updated'))

  useClient('document-a-reloaded', tabA)
  assertLayout('a', null)
  queuePanes('a-updated')
  flushWorkbench()
  useClient('document-b-reloaded', tabB)
  assertLayout('b', 'b-updated')

  assert.equal(localStorage.length, 1)
  const seed = JSON.parse(localStorage.getItem(localStorage.key(0)!)!)
  assert.equal(seed.lastChat, null)
  useClient('document-c', storage())
  assertLayout('a-updated', null)
})

test('local and remote folders with the same path keep separate panes and focus', () => {
  const paths = ['/repo', 'axome://host1/repo', 'axome://host2/repo']
  useClient('window', null)
  saveRightPanes(() => Object.fromEntries(paths.map((path) => [path, pane(path)])))
  flushWorkbench()
  for (const path of paths) {
    const target = { folderPath: path, sessionId: 'same' }
    saveLastChat(target)
    assert.deepEqual(loadLastChat(), target)
  }
  assert.deepEqual(Object.keys(loadRightPanes()), paths)
})

test('restores pane order, selection and disk authority without persisting terminal runtime state', () => {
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
  // Every run lives in a service, so local and remote terminals both reattach.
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
    [folderPath]: { tabs, activeTabId: snapshot.id, layout: 'tabs' },
    [remote]: { tabs: [remoteTerminal], activeTabId: null, layout: 'chat' }
  }))
  flushWorkbench()

  const raw = JSON.parse(localStorage.getItem('axome:workbench:desktop:v1:window:rightPanes')!)
  assert.equal('activeTabId' in raw[folderPath], false)
  assert.equal(raw[folderPath].tabs.length, 9)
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
  assert.equal(raw[folderPath].layout, 'tabs')
  assert.equal(raw[remote].layout, 'chat')

  const restored = loadRightPanes()
  const pane = restored[folderPath]
  assert.equal(pane.activeTabId, pane.tabs[1].id)
  assert.equal(pane.layout, 'tabs')
  assert.equal(restored[remote].layout, 'chat')
  const ids = pane.tabs.map((tab) => tab.id)
  assert.equal(new Set(ids).size, tabs.length - 2)
  const [restoredTerminal] = restored[remote].tabs
  assert.ok(restoredTerminal.kind === 'terminal')
  assert.deepEqual(
    [restoredTerminal.runId, restoredTerminal.status, restoredTerminal.exitCode],
    ['remote-run', 'unknown', null]
  )
  assert.ok(ids.every((id) => id.startsWith('tab-') && !tabs.some((tab) => tab.id === id)))
  const localTerminal = pane.tabs.at(-1)
  assert.ok(localTerminal?.kind === 'terminal')
  assert.deepEqual([localTerminal.runId, localTerminal.status], ['shell-run', 'unknown'])
  assert.deepEqual(
    pane.tabs.slice(0, -1).map((tab) => {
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

test('rejects malformed or cross-pane records without losing their neighbors', () => {
  useClient('window', null)
  const folderPath = '/repo'
  const diff = (source: unknown) => ({ kind: 'diff', folderPath, source, initialFile: null, temporary: false })
  const file = (path: string) => ({ kind: 'file', path })
  const compare = { kind: 'compare', left: file('left.txt'), right: file('right.txt') }
  localStorage.setItem(
    'axome:workbench:desktop:v1:window:rightPanes',
    JSON.stringify({
      [folderPath]: {
        layout: 'split',
        tabs: [
          diff({ kind: 'unknown' }),
          diff({ kind: 'working', staged: false }),
          diff({ kind: 'working', staged: 'false' }),
          diff({ kind: 'commit', commitHash: 'hash', message: 'Missing short hash' }),
          diff({ kind: 'stash', stashIndex: -1, message: 'Invalid index' }),
          { kind: 'text', folderPath, filePath: 'file.txt', temporary: false },
          { kind: 'text', folderPath, target: { kind: 'snapshot', filePath: '../invalid', gitRef: 'rev' } },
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
      'local:/repo': { tabs: [] },
      '/other': { tabs: [], layout: 'tabs' },
      '/legacy': {
        splitOpen: true,
        chatHidden: true,
        tabs: [
          { kind: 'text', folderPath: '/legacy', target: { kind: 'disk', path: '/legacy/a.ts' }, temporary: false }
        ]
      }
    })
  )

  const panes = loadRightPanes()
  const pane = panes[folderPath]
  assert.deepEqual(
    pane.tabs.map((tab) => (tab.kind === 'diff' ? tab.source : tab)),
    [{ kind: 'working', staged: false, scopePath: null, revealNonce: 0 }, compare]
  )
  assert.equal(pane.activeTabId, pane.tabs.at(-1)?.id)
  assert.equal(pane.layout, 'split')
  assert.equal(panes['/other'].layout, 'chat')
  assert.equal(panes['/legacy'].layout, 'chat')
  assert.deepEqual(Object.keys(panes), [folderPath, '/other', '/legacy'])
})

test('round-trips agentChat tabs as pinned and rejects invalid agentChat records', () => {
  useClient('window', null)
  const folderPath = '/repo'
  const agentTab: RightTab = {
    kind: 'agentChat',
    id: 'agent-1',
    folderPath,
    sessionId: 'child-session',
    rootSessionId: 'root-session',
    label: 'auth',
    temporary: false
  }
  saveRightPanes(() => ({
    [folderPath]: { tabs: [agentTab], activeTabId: agentTab.id, layout: 'split' }
  }))
  flushWorkbench()

  const raw = JSON.parse(localStorage.getItem('axome:workbench:desktop:v1:window:rightPanes')!)
  assert.deepEqual(raw[folderPath].tabs, [
    {
      kind: 'agentChat',
      folderPath,
      sessionId: 'child-session',
      rootSessionId: 'root-session',
      label: 'auth',
      temporary: false
    }
  ])

  const restored = loadRightPanes()[folderPath]
  assert.equal(restored.tabs.length, 1)
  assert.equal(restored.activeTabId, restored.tabs[0].id)
  assert.equal(restored.layout, 'split')
  assert.equal(restored.tabs[0].kind, 'agentChat')
  assert.equal(restored.tabs[0].sessionId, 'child-session')
  assert.equal(restored.tabs[0].rootSessionId, 'root-session')
  assert.equal(restored.tabs[0].label, 'auth')
  assert.equal(restored.tabs[0].temporary, false)

  localStorage.setItem(
    'axome:workbench:desktop:v1:window:rightPanes',
    JSON.stringify({
      [folderPath]: {
        layout: 'split',
        tabs: [
          { kind: 'agentChat', folderPath, sessionId: '', rootSessionId: 'root', label: 'a', temporary: false },
          { kind: 'agentChat', folderPath, sessionId: 'c1', label: 'a', temporary: false },
          {
            kind: 'agentChat',
            folderPath,
            sessionId: 'pinned-child',
            rootSessionId: 'root',
            label: 'tests',
            temporary: true
          }
        ]
      }
    })
  )
  const cleaned = loadRightPanes()[folderPath]
  assert.equal(cleaned.tabs.length, 1)
  assert.equal(cleaned.tabs[0].kind, 'agentChat')
  assert.equal(cleaned.tabs[0].sessionId, 'pinned-child')
  assert.equal(cleaned.tabs[0].temporary, false)
})

test('persists and restores browser tabs, rejecting incomplete entries', () => {
  useClient('window', null)
  const folderPath = '/repo'
  const tab = {
    kind: 'browser' as const,
    id: 'tab-browser-1',
    folderPath,
    url: 'http://localhost:5173',
    title: 'Dev App',
    temporary: false as const
  }
  saveRightPanes(() => ({
    [folderPath]: { tabs: [tab], activeTabId: tab.id, layout: 'split' }
  }))
  flushWorkbench()

  const restored = loadRightPanes()[folderPath]
  assert.equal(restored.tabs.length, 1)
  assert.equal(restored.tabs[0].kind, 'browser')
  assert.equal(restored.tabs[0].url, 'http://localhost:5173')
  assert.equal(restored.tabs[0].title, 'Dev App')
  assert.equal(restored.tabs[0].temporary, false)

  localStorage.setItem(
    'axome:workbench:desktop:v1:window:rightPanes',
    JSON.stringify({
      [folderPath]: {
        layout: 'split',
        tabs: [
          { kind: 'browser', folderPath, url: 42, title: 'Bad', temporary: false },
          { kind: 'browser', folderPath, url: 'http://localhost:3000', title: 'Good', temporary: true }
        ]
      }
    })
  )
  const cleaned = loadRightPanes()[folderPath]
  assert.equal(cleaned.tabs.length, 1)
  assert.equal(cleaned.tabs[0].kind, 'browser')
  assert.equal(cleaned.tabs[0].url, 'http://localhost:3000')
  assert.equal(cleaned.tabs[0].temporary, false)
})

test('rejects incomplete last chat identities', () => {
  useClient('window', null)
  localStorage.setItem('axome:workbench:desktop:v1:window:lastChat', JSON.stringify({ folderPath: '/repo' }))
  assert.equal(loadLastChat(), null)
})

test('forgets the last chat only when it matches', () => {
  useClient('window', null)
  saveLastChat(chat('repo'))
  forgetLastChat((saved) => saved.folderPath === '/other')
  assert.deepEqual(loadLastChat(), chat('repo'))
  forgetLastChat((saved) => saved.sessionId === 'host-repo')
  assert.equal(loadLastChat(), null)
})

test('retries a failed debounced write on close', () => {
  useClient('window', null)
  mock.timers.enable({ apis: ['setTimeout'] })
  const store = localStorage
  const setItem = store.setItem
  const attempts: string[] = []
  const panesKey = 'axome:workbench:desktop:v1:window:rightPanes'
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

  assert.throws(flushWorkbench, /Pane storage unavailable/)
  assertLayout(null)
  assert.deepEqual(attempts, [panesKey, panesKey])

  // Cancel leaves the dirty producer eligible for the next close attempt.
  writable = true
  flushWorkbench()
  mock.timers.tick(200)
  assertLayout('panes', null)
  assert.deepEqual(attempts, [panesKey, panesKey, panesKey])
})

test('a throwing producer stays dirty and produces the latest state on retry', () => {
  useClient('window', null)
  mock.timers.enable({ apis: ['setTimeout'] })
  let ready = false
  saveRightPanes(() => {
    if (!ready) throw new Error('Layout not ready')
    return { '/latest': pane('/latest') }
  })

  mock.timers.tick(200)
  assert.throws(flushWorkbench, /Layout not ready/)
  assertLayout(null)

  ready = true
  flushWorkbench()
  assertLayout('latest', null)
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

  queuePanes('panes')
  assert.throws(flushWorkbench, /Seed storage unavailable/)
  assertLayout('panes', null)
  assert.equal(seed.length, 0)

  useStorage('localStorage', seed)
  flushWorkbench()
  useClient('new-document', storage())
  assertLayout('panes', null)
  assert.equal(seed.length, 1)
})

test('round-trips readOnly: true on a persisted DiskTarget', () => {
  useClient('window', null)
  const folderPath = '/repo'
  const readOnlyTab: RightTab = {
    kind: 'text',
    id: 'ro',
    folderPath,
    target: { kind: 'disk', path: '/repo/readonly.md', readOnly: true },
    temporary: false
  }
  const writableTab: RightTab = {
    kind: 'text',
    id: 'rw',
    folderPath,
    target: { kind: 'disk', path: '/repo/writable.md' },
    temporary: false
  }
  saveRightPanes(() => ({
    [folderPath]: { tabs: [readOnlyTab, writableTab], activeTabId: readOnlyTab.id, layout: 'split' }
  }))
  flushWorkbench()

  const restored = loadRightPanes()[folderPath]
  assert.equal(restored.tabs.length, 2)
  assert.ok(restored.tabs[0].kind === 'text' && restored.tabs[0].target.kind === 'disk')
  assert.equal(restored.tabs[0].target.readOnly, true)
  assert.ok(restored.tabs[1].kind === 'text' && restored.tabs[1].target.kind === 'disk')
  assert.equal('readOnly' in restored.tabs[1].target, false)
})

// Keep this last: a committed teardown is terminal for this document.
test('committed teardown discards queued writes and prevents future saves', () => {
  useClient('window', null)
  mock.timers.enable({ apis: ['setTimeout'] })
  writeLayout('working')
  assertLayout('working')

  queuePanes('pending')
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
