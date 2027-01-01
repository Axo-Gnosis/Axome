import { backend } from '$lib/api/backend'
import type { PtyStreamHandle } from '$lib/api/client.streams'
import type { TerminalDescriptor } from '$lib/features/terminal/identity'
import type { TerminalTab } from '$lib/features/workbench/model'
import { installPlatform, type Platform } from '$lib/platform'
import { useRunes, useScratchStorage } from './testStorage'
import assert from 'node:assert/strict'
import { test, type TestContext } from 'node:test'

using runes = { [Symbol.dispose]: useRunes() }
const { releaseAllEntries } = await import('$lib/features/chat/registry')
const { restartShell, startShell } = await import('$lib/features/shells/service.svelte')
const { closeRightTabWithChecks } = await import('./actions.svelte')
const { clearFolderFocus, getActiveFolderPath } = await import('./focus.svelte')
const { getOpenItems, getSelectedItem, reconcile, removeOpenItems, retainChat } = await import('./openItems.svelte')
const { flushWorkbench } = await import('./persistence')
const { closeRightTabs, getActiveRightTab, getRightTab, setPaneLayout } = await import('./rightPane.svelte')
const { attachTerminal, getTerminalManager } = await import('./surfaces/terminal/manager')
const { getTerminalPreview, dismissTerminalPreview, closePreviewedRun } =
  await import('./surfaces/terminal/preview.svelte')
const { clearAllNotifications } = await import('$lib/features/notifications/state.svelte')
const terminals = await import('$lib/features/terminal/registry')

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
  // Opening a folder also initializes its chat controller and view.
  const restoreRunes = useRunes()
  installPlatform({ native: null } as Platform)
  const claim = t.mock.method(backend.folders, 'claim', async () => {})
  t.mock.method(backend.folders, 'release', async () => {})
  t.mock.method(backend.projects, 'opened', async () => {})
  const host = {
    claim,
    start: t.mock.method(backend.shells, 'start', (_params: Parameters<typeof backend.shells.start>[0]) =>
      registration()
    ),
    stop: t.mock.method(backend.pty, 'stop', async () => {}),
    close: t.mock.method(backend.pty, 'close', async () => {})
  }
  const restoreStorage = useScratchStorage()
  t.after(async () => {
    try {
      const preview = getTerminalPreview()
      if (preview) dismissTerminalPreview(preview)
      terminals.releaseAll()
      await closeRightTabs(() => true)
      removeOpenItems(() => true)
      releaseAllEntries()
      await clearFolderFocus(
        () => true,
        async () => {}
      )
      clearAllNotifications()
      // Write teardown's queued saves now so no timer outlives this test's storage.
      flushWorkbench()
    } finally {
      restoreStorage()
      restoreRunes()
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
  setPaneLayout('chat', folderPath)
  await clearFolderFocus(
    () => true,
    async () => {}
  )
  assert.equal(getRightTab(tab.id), tab)
  assert.equal(host.start.mock.callCount(), 0)
  assert.equal(host.stop.mock.callCount(), 0)
  assert.equal(host.close.mock.callCount(), 0)
})

test('only a finished run with a missing folder previews, without changing focus or stealing its tab', async (t) => {
  const host = workbench(t)
  await attachTerminal(shell)
  const tab = activeTerminal()
  const manager = getTerminalManager(tab)
  const selected = getSelectedItem()
  const missing = { kind: 'folderMissing', path: folderPath, message: 'Folder not found' }
  const resolve = t.mock.method(backend.folders, 'resolve', async (path: string) => {
    throw { ...missing, path }
  })
  // The previously claimed directory disappeared while still focused.
  assert.equal(await attachTerminal(shell, true), null)
  assert.equal(getTerminalPreview(), shell)
  dismissTerminalPreview(shell)
  assert.equal(getTerminalPreview(), null)
  assert.equal(host.close.mock.callCount(), 0)

  const task = { ...shell, folderPath: 'axome://remote/gone', terminalKind: 'task', taskId: 'build' } as const
  resolve.mock.mockImplementationOnce(async () => {
    throw { kind: 'hostUnavailable', message: 'Folder not found' }
  })
  await attachTerminal(task, true)
  assert.equal(getTerminalPreview(), null)
  assert.equal(host.claim.mock.callCount(), 1, 'only the initial split claimed a folder')
  host.claim.mock.mockImplementationOnce(async () => {
    throw { ...missing, path: task.folderPath }
  })
  assert.equal(await attachTerminal(task, false), null)
  assert.equal(getTerminalPreview(), null)
  assert.equal(await attachTerminal(task, true), null)
  assert.equal(getTerminalPreview(), task)
  assert.equal(getActiveFolderPath(), folderPath)
  assert.equal(getSelectedItem(), selected)
  assert.equal(activeTerminal(), tab)
  host.close.mock.mockImplementationOnce(async () => {
    throw new Error('deletion failed')
  })
  await assert.rejects(closePreviewedRun(task), /deletion failed/)
  assert.equal(getTerminalPreview(), task)
  await closePreviewedRun(task)
  assert.equal(getTerminalPreview(), null)
  assert.deepEqual(host.close.mock.calls[1].arguments, [task.folderPath, task.runId, { type: 'task', taskId: 'build' }])
  assert.equal(getTerminalManager(tab), manager, 'equal IDs on another host stay independent')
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
  const summary = {
    running: true,
    pendingQuestions: null,
    waitingAgentText: null,
    pendingReviews: 0,
    pendingArtifactApprovals: 0,
    activeCommands: 0,
    activeChildren: 0
  }
  const retained = retainChat(folderPath, 'mine', { title: 'Old' })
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
