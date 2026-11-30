import { backend } from '$lib/api/backend'
import type { PtyStreamHandle } from '$lib/api/transport'
import { normalizeWireError, OUTCOME_UNKNOWN } from '$lib/api/transport.web.protocol'
import { buildOpenSessionItem } from '$lib/features/sessions/items'
import { installPlatform, type Platform } from '$lib/platform'
import type { TaskDefinition } from '$lib/types/backend'
import assert from 'node:assert/strict'
import { test, type TestContext } from 'node:test'
import { terminalItemKey } from '$lib/features/terminal/identity'

// Bun loads the registry's Svelte state dependencies without compiling runes.
// Only their initial values matter here; nothing mounts or observes them.
const value = <T>(initial: T) => initial
const runes = {
  $state: Object.assign(value, { raw: value }),
  $derived: Object.assign(value, { by: <T>(read: () => T) => read() })
}
Object.assign(globalThis, runes)

const { restartShell } = await import('$lib/features/shells/service.svelte')
const { openTaskRun, restartTaskRun } = await import('$lib/features/tasks/service.svelte')
const { refreshTasks } = await import('$lib/features/tasks/state.svelte')
const { closeOpenItem, dismissOpenItem } = await import('$lib/features/workbench/actions.svelte')
const { clearActiveProject } = await import('$lib/features/workbench/focus.svelte')
const { getOpenItem, getOpenItems, removeOpenItems, retainTerminal, reconcile } =
  await import('$lib/features/workbench/openItems.svelte')
const { stopWorkbenchPersistence } = await import('$lib/features/workbench/persistence')
const { clearAllNotifications } = await import('$lib/features/notifications/state.svelte')
const terminals = await import('$lib/features/terminal/registry').finally(() => {
  for (const name of Object.keys(runes)) Reflect.deleteProperty(globalThis, name)
})

const shell = { kind: 'shell', runId: 'run', folderPath: '/project', preset: null } as const
const view = { update() {}, openLink() {}, canFocus: () => false }

function registration(ready = Promise.resolve()): PtyStreamHandle {
  return { ready, dispose() {}, async write() {}, async resize() {} }
}

test('an ambiguous shell start must be stopped before a same-ID restart', async (t) => {
  const patches: unknown[] = []
  const terminal = terminals.getOrCreate(shell, { ...view, update: (patch) => patches.push(patch) })
  t.after(terminals.releaseAll)
  const disconnect = new Error(OUTCOME_UNKNOWN)
  const denied = new Error('host refused stop')
  const start = t.mock.method(backend.shells, 'start', (_params: Parameters<typeof backend.shells.start>[0]) =>
    registration()
  )
  const stop = t.mock.method(backend.shells, 'stop', async () => {
    throw denied
  })

  await assert.rejects(
    terminal.launch(() => registration(Promise.reject(disconnect))),
    disconnect
  )
  assert.deepEqual(patches, [{ status: 'unknown' }])
  await assert.rejects(restartShell(shell.folderPath, shell.runId, shell.preset), denied)
  assert.deepEqual(patches, [{ status: 'unknown' }])
  assert.equal(start.mock.callCount(), 0)
  assert.deepEqual(
    stop.mock.calls.map((call) => call.arguments),
    [[shell.folderPath, shell.runId]]
  )

  stop.mock.mockImplementation(async () => {})
  await restartShell(shell.folderPath, shell.runId, shell.preset)
  assert.equal(stop.mock.callCount(), 2)
  assert.equal(start.mock.callCount(), 1)
  assert.equal(start.mock.calls[0].arguments[0].runId, shell.runId)
})

function workbench(t: TestContext): void {
  installPlatform({ native: null } as Platform)
  stopWorkbenchPersistence()
  t.mock.method(backend.folders, 'claim', async () => {})
  t.mock.method(backend.folders, 'release', async () => {})
  t.mock.method(backend.projects, 'touch', async () => [])
  t.after(async () => {
    terminals.releaseAll()
    removeOpenItems(() => true)
    await clearActiveProject(
      () => true,
      async () => {}
    )
    clearAllNotifications()
  })
}

const task = { id: 'build', label: 'Build', command: 'echo hello', shell: 'custom' } satisfies TaskDefinition
const tick = () => new Promise<void>((resolve) => setImmediate(resolve))
const openTerminal = (runId: string) => getOpenItem(terminalItemKey(shell.folderPath, runId))

test('a rejected task stays failed; fixing its preset allows exactly one fresh restart without stop', async (t) => {
  workbench(t)
  const stop = t.mock.method(backend.tasks, 'stop', async () => {
    assert.fail('rejected run did not spawn')
  })
  t.mock.method(backend.tasks, 'list', async () => [task])
  await refreshTasks(shell.folderPath)
  const rejected = normalizeWireError({ kind: 'run_launch_rejected', message: 'Unknown shell preset: custom' })
  const start = t.mock.method(backend.tasks, 'start', (_params: Parameters<typeof backend.tasks.start>[0]) =>
    registration(Promise.reject(rejected))
  )
  const runId = await openTaskRun(shell.folderPath, task)
  assert.ok(runId)
  await tick()

  // A subsequent successful host listing does not erase the retained failure.
  reconcile(null, { chats: [], terminals: [] })
  const failed = openTerminal(runId)
  assert.equal(failed?.kind === 'terminal' && failed.status, 'failed')
  assert.ok(failed)
  assert.equal(buildOpenSessionItem(failed).activeStatus?.label, 'Failed to start')
  assert.equal(terminals.get(shell.folderPath, runId)?.getLastError(), 'Unknown shell preset: custom')

  start.mock.mockImplementation(() => registration())
  await Promise.all([
    restartTaskRun(shell.folderPath, runId, task.id),
    restartTaskRun(shell.folderPath, runId, task.id)
  ])
  assert.equal(stop.mock.callCount(), 0)
  assert.equal(start.mock.callCount(), 2)
  const replacement = start.mock.calls[1].arguments[0]
  assert.notEqual(replacement.runId, runId)
  assert.equal(replacement.taskId, task.id)
  assert.equal(openTerminal(runId), undefined)
  assert.equal(getOpenItems().length, 1)
})

test('an ambiguous task start and denied stop retain the old row and prevent replacement', async (t) => {
  workbench(t)
  t.mock.method(backend.tasks, 'list', async () => [task])
  await refreshTasks(shell.folderPath)
  const start = t.mock.method(backend.tasks, 'start', () => registration(Promise.reject(new Error(OUTCOME_UNKNOWN))))
  const stop = t.mock.method(backend.tasks, 'stop', async () => {
    throw new Error('host denied stop')
  })
  const runId = await openTaskRun(shell.folderPath, task)
  assert.ok(runId)
  await tick()
  const uncertain = openTerminal(runId)
  assert.equal(uncertain?.kind === 'terminal' && uncertain.status, 'unknown')
  await restartTaskRun(shell.folderPath, runId, task.id)
  assert.deepEqual(
    stop.mock.calls.map((call) => call.arguments),
    [[shell.folderPath, runId]]
  )
  assert.equal(start.mock.callCount(), 1)
  assert.equal(openTerminal(runId), uncertain)
})

test('closing a finished terminal releases its archive; dismissing one only removes the view', async (t) => {
  workbench(t)
  const finished = retainTerminal(shell.folderPath, {
    runId: shell.runId,
    folderPath: shell.folderPath,
    terminalKind: 'shell',
    label: 'Finished',
    status: 'exited'
  })
  const stop = t.mock.method(backend.shells, 'stop', async () => {
    throw new Error('archive unavailable')
  })
  assert.equal(await closeOpenItem(finished), false)
  assert.equal(getOpenItem(finished.key), finished)

  stop.mock.mockImplementation(async () => {})
  assert.equal(await closeOpenItem(finished), true)
  assert.equal(getOpenItem(finished.key), undefined)
  assert.deepEqual(
    stop.mock.calls.map((call) => call.arguments),
    Array(2).fill([shell.folderPath, shell.runId])
  )

  const other = retainTerminal(shell.folderPath, { ...finished, runId: 'another' })
  terminals.getOrCreate({ ...shell, runId: other.runId }, view)
  await dismissOpenItem(other.key)
  assert.equal(stop.mock.callCount(), 2)
  assert.equal(terminals.get(shell.folderPath, other.runId), undefined)
})
