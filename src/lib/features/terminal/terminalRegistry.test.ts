import { backend } from '$lib/api/backend'
import { installPlatform, type Platform } from '$lib/platform'
import assert from 'node:assert/strict'
import { test } from 'node:test'

// Bun loads the registry's Svelte state dependencies without compiling runes.
// Only their initial values matter here; nothing mounts or observes them.
const value = <T>(initial: T) => initial
const runes = {
  $state: Object.assign(value, { raw: value }),
  $derived: Object.assign(value, { by: <T>(read: () => T) => read() })
}
Object.assign(globalThis, runes)
const { stopTerminalProcess } = await import('./lifecycle')
const terminals = await import('./registry').finally(() => {
  for (const name of Object.keys(runes)) Reflect.deleteProperty(globalThis, name)
})

const shell = { kind: 'shell', runId: 'run', folderPath: '/project', preset: null } as const
const view = { update() {}, openLink() {}, canFocus: () => false }

test('releasing all views forgets managers without stopping host runs', async (t) => {
  const first = terminals.getOrCreate(shell, view)
  const second = terminals.getOrCreate({ ...shell, runId: 'run-2' }, view)
  const stopFirst = t.mock.method(first.behavior, 'stop', async () => {})
  const stopSecond = t.mock.method(second.behavior, 'stop', async () => {})

  terminals.releaseAll()
  await Promise.resolve() // Let any scheduled stop send its request.

  assert.equal(terminals.get(first.folderPath, first.id), undefined)
  assert.equal(terminals.get(second.folderPath, second.id), undefined)
  assert.equal(stopFirst.mock.callCount(), 0)
  assert.equal(stopSecond.mock.callCount(), 0)
})

test('equal run IDs on different hosts keep separate managers', () => {
  installPlatform({ native: null } as Platform)
  const first = terminals.getOrCreate(shell, view)
  const second = terminals.getOrCreate({ ...shell, folderPath: 'axome://remote/project' }, view)
  try {
    terminals.release(first.folderPath, first.id)
    assert.equal(terminals.get(first.folderPath, first.id), undefined)
    assert.equal(terminals.get(second.folderPath, second.id), second)
  } finally {
    terminals.releaseAll()
  }
})

test('explicit disposal stops a pending start once', async (t) => {
  const terminal = terminals.getOrCreate(shell, view)
  const starting = Promise.withResolvers<void>()
  const stop = t.mock.method(terminal.behavior, 'stop', async () => {})

  const started = terminal.launch(() => ({
    ready: starting.promise,
    dispose() {},
    async write() {},
    async resize() {}
  }))
  terminals.dispose(terminal.folderPath, terminal.id)
  assert.equal(terminals.get(terminal.folderPath, terminal.id), undefined)
  assert.equal(stop.mock.callCount(), 0)

  starting.resolve()
  await started
  await terminal.stopPty()
  await terminal.stopPty()
  assert.deepEqual(
    stop.mock.calls.map((call) => call.arguments),
    [[terminal.id]]
  )
})

test('folder-routed stop shares one manager request; failure leaves the view unchanged and allows retry', async (t) => {
  const patches: unknown[] = []
  const terminal = terminals.getOrCreate(shell, { ...view, update: (patch) => patches.push(patch) })
  const pending = Promise.withResolvers<void>()
  const stop = t.mock.method(backend.shells, 'stop', () => pending.promise)
  try {
    const first = stopTerminalProcess(shell.folderPath, shell.runId, 'shell')
    const second = stopTerminalProcess(`${shell.folderPath}/`, shell.runId, 'shell')
    const failure = new Error('host refused stop')
    pending.reject(failure)
    await assert.rejects(first, failure)
    await assert.rejects(second, failure)
    assert.deepEqual(
      stop.mock.calls.map((call) => call.arguments),
      [[shell.folderPath, shell.runId]]
    )
    assert.deepEqual(patches, [])

    stop.mock.mockImplementation(async () => {})
    await stopTerminalProcess(shell.folderPath, shell.runId, 'shell')
    assert.equal(stop.mock.callCount(), 2)
    assert.deepEqual(patches, [{ live: false, exitCode: null }])
  } finally {
    terminals.releaseAll()
  }
})

test('stop without a matching view routes to the requested folder and terminal kind', async (t) => {
  const terminal = terminals.getOrCreate(shell, view)
  const remoteFolder = 'axome://remote/project'
  const reject = new Error('wrong host or run')
  const managerStop = t.mock.method(terminal.behavior, 'stop', async () => {})
  const taskStop = t.mock.method(backend.tasks, 'stop', async () => {
    throw reject
  })
  const shellStop = t.mock.method(backend.shells, 'stop', async () => {})
  try {
    await assert.rejects(stopTerminalProcess(shell.folderPath, shell.runId, 'task'), reject)
    await stopTerminalProcess(remoteFolder, shell.runId, 'shell')
    assert.deepEqual(
      taskStop.mock.calls.map((call) => call.arguments),
      [[shell.folderPath, shell.runId]]
    )
    assert.deepEqual(
      shellStop.mock.calls.map((call) => call.arguments),
      [[remoteFolder, shell.runId]]
    )
    assert.equal(managerStop.mock.callCount(), 0)
  } finally {
    terminals.releaseAll()
  }
})

test('restart does not update the view or launch a replacement if stopping the old run fails', async (t) => {
  const patches: unknown[] = []
  const terminal = terminals.getOrCreate(shell, { ...view, update: (patch) => patches.push(patch) })
  const launch = () => ({ ready: Promise.resolve(), dispose() {}, async write() {}, async resize() {} })
  const failure = new Error('host refused stop')
  t.mock.method(terminal.behavior, 'stop', async () => {
    throw failure
  })
  try {
    await terminal.launch(launch)
    patches.length = 0
    await assert.rejects(
      terminal.launch(() => {
        throw new Error('replacement should not start')
      }),
      failure
    )
    assert.deepEqual(patches, [])
  } finally {
    terminals.releaseAll()
  }
})

test('a stale mount does not install DOM or detach a newer mount on the same element', async () => {
  const terminal = terminals.getOrCreate(shell, view)
  const font = Promise.withResolvers<void>()
  const reachedDom = new Error('current mount reached DOM initialization')
  const container = {} as HTMLElement
  Object.assign(globalThis, {
    document: {
      fonts: { load: () => font.promise },
      createElement: () => {
        throw reachedDom
      }
    }
  })
  try {
    const old = terminal.attach(container)
    const current = terminal.attach(container)
    old.dispose()
    font.resolve()
    assert.equal(await old.ready, false)
    await assert.rejects(current.ready, reachedDom)
  } finally {
    terminals.releaseAll()
    Reflect.deleteProperty(globalThis, 'document')
  }
})

test('opening a stopped run does not request a missing archive', async (t) => {
  const terminal = terminals.getOrCreate(shell, view)
  t.mock.method(terminal.behavior, 'stop', async () => {})
  const attach = t.mock.method(backend.pty, 'attach', () => {
    throw new Error('archive is missing')
  })
  const font = Promise.withResolvers<void>()
  Object.assign(globalThis, { document: { fonts: { load: () => font.promise } } })
  try {
    await terminal.stopPty()
    const mount = terminal.attach({} as HTMLElement)
    await mount.attachRun()
    assert.equal(attach.mock.callCount(), 0)
    mount.dispose()
    font.resolve()
    assert.equal(await mount.ready, false)
  } finally {
    terminals.releaseAll()
    Reflect.deleteProperty(globalThis, 'document')
  }
})
