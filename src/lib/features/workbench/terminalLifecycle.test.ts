import { backend } from '$lib/api/backend'
import type { PtyStreamHandle } from '$lib/api/transport'
import type { TerminalDescriptor } from '$lib/features/terminal/identity'
import type { TerminalTab } from '$lib/features/workbench/model'
import { installPlatform, type Platform } from '$lib/platform'
import { useScratchStorage } from './testStorage'
import assert from 'node:assert/strict'
import { test, type TestContext } from 'node:test'

// Bun loads these Svelte state modules without compiling runes.
const value = <T>(initial: T) => initial
const runes = {
  $state: Object.assign(value, { raw: value }),
  $derived: Object.assign(value, { by: <T>(read: () => T) => read() })
}
Object.assign(globalThis, runes)

const { releaseAllEntries } = await import('$lib/features/chat/registry')
const { restartShell, startShell } = await import('$lib/features/shells/service.svelte')
const { closeRightTabWithChecks } = await import('./actions.svelte')
const { clearActiveProject } = await import('./focus.svelte')
const { getOpenItems, reconcile, removeOpenItems, retainChat } = await import('./openItems.svelte')
const { flushWorkbench } = await import('./persistence')
const { closeRightTabs, getActiveRightTab, getRightTab, toggleSplit } = await import('./rightPane.svelte')
const { attachTerminal } = await import('./state.svelte')
const { getTerminalManager } = await import('./surfaces/terminal/manager')
const { clearAllNotifications } = await import('$lib/features/notifications/state.svelte')
const terminals = await import('$lib/features/terminal/registry').finally(() => {
  for (const name of Object.keys(runes)) Reflect.deleteProperty(globalThis, name)
})

const folderPath = '/project'
const shell: TerminalDescriptor = {
  kind: 'terminal',
  runId: 'run',
  folderPath,
  terminalKind: 'shell',
  label: 'Shell',
  preset: null,
  taskId: null
}

function registration(): PtyStreamHandle {
  return { ready: Promise.resolve(), dispose() {}, async write() {}, async resize() {} }
}

function workbench(t: TestContext) {
  // Opening a project also initializes its chat controller and view.
  Object.assign(globalThis, runes)
  installPlatform({ native: null } as Platform)
  t.mock.method(backend.folders, 'claim', async () => {})
  t.mock.method(backend.folders, 'release', async () => {})
  t.mock.method(backend.projects, 'touch', async () => [])
  const host = {
    start: t.mock.method(backend.shells, 'start', (_params: Parameters<typeof backend.shells.start>[0]) =>
      registration()
    ),
    stop: t.mock.method(backend.pty, 'stop', async () => {}),
    close: t.mock.method(backend.pty, 'close', async () => {})
  }
  const restoreStorage = useScratchStorage()
  t.after(async () => {
    try {
      terminals.releaseAll()
      await closeRightTabs(() => true)
      removeOpenItems(() => true)
      releaseAllEntries()
      await clearActiveProject(
        () => true,
        async () => {}
      )
      clearAllNotifications()
      // Write teardown's queued saves now so no timer outlives this test's storage.
      flushWorkbench()
    } finally {
      restoreStorage()
      for (const name of Object.keys(runes)) Reflect.deleteProperty(globalThis, name)
    }
  })
  return host
}

function activeTerminal(): TerminalTab {
  const tab = getActiveRightTab(folderPath)
  assert.ok(tab?.kind === 'terminal')
  return tab
}

test('attach reveals one tab and hiding or unmounting it never launches or stops', async (t) => {
  const host = workbench(t)
  const id = await attachTerminal(shell)
  assert.equal(await attachTerminal(shell), id)
  const tab = activeTerminal()
  assert.equal(tab.id, id)
  assert.equal(tab.status, 'unknown')

  Object.assign(globalThis, { document: { fonts: { load: () => new Promise(() => {}) } } })
  t.after(() => Reflect.deleteProperty(globalThis, 'document'))
  getTerminalManager(tab)
    .attach({} as HTMLElement)
    .dispose()
  toggleSplit(folderPath)
  await clearActiveProject(
    () => true,
    async () => {}
  )
  assert.equal(getRightTab(tab.id), tab)
  assert.equal(host.start.mock.callCount(), 0)
  assert.equal(host.stop.mock.callCount(), 0)
  assert.equal(host.close.mock.callCount(), 0)
})

test('tab close removes the tab only after the host run closes', async (t) => {
  const host = workbench(t)
  await attachTerminal(shell)
  const tab = activeTerminal()
  host.close.mock.mockImplementationOnce(async () => {
    throw new Error('host unreachable')
  })
  assert.equal(await closeRightTabWithChecks(tab.id), false)
  assert.equal(getRightTab(tab.id), tab)

  assert.equal(await closeRightTabWithChecks(tab.id), true)
  assert.equal(getRightTab(tab.id), undefined)
  assert.deepEqual(
    host.close.mock.calls.map((call) => call.arguments),
    [
      [folderPath, shell.runId, { type: 'shell', preset: null }],
      [folderPath, shell.runId, { type: 'shell', preset: null }]
    ]
  )
})

test('restart closes the old run and starts a new run ID in the same tab', async (t) => {
  const host = workbench(t)
  const firstRun = await startShell(folderPath)
  const first = activeTerminal()
  assert.equal(first.runId, firstRun)
  assert.equal(first.status, 'running')

  await restartShell(first)
  const second = activeTerminal()
  assert.equal(second.id, first.id)
  assert.notEqual(second.runId, firstRun)
  assert.deepEqual(
    host.close.mock.calls.map((call) => call.arguments[1]),
    [firstRun]
  )
  assert.deepEqual(
    host.start.mock.calls.map((call) => call.arguments[0].runId),
    [firstRun, second.runId]
  )
})

test('host snapshots rename retained chats but never add another client’s chat', (t) => {
  workbench(t)
  const summary = { running: true, pendingQuestions: 0, pendingReviews: 0, activeCommands: 0, activeChildren: 0 }
  const retained = retainChat(folderPath, 'mine', { title: 'Old', reuseDraft: false })
  reconcile(null, {
    chats: [
      { sessionId: 'mine', folderPath, title: 'Renamed', icon: 'bug', updatedAt: 1, summary },
      { sessionId: 'theirs', folderPath, title: 'Elsewhere', icon: null, updatedAt: 1, summary }
    ],
    terminals: []
  })
  assert.deepEqual(
    getOpenItems().map((item) => [item.key, item.title, item.icon]),
    [[retained.key, 'Renamed', 'bug']]
  )
})
