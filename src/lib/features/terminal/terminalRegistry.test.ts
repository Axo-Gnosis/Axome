import { backend } from '$lib/api/backend'
import type { PtyStreamHandle } from '$lib/api/transport'
import { normalizeWireError } from '$lib/api/transport.web.protocol'
import { installPlatform, type Platform } from '$lib/platform'
import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { TerminalDescriptor } from './identity'

// Bun loads the registry's Svelte state dependencies without compiling runes.
// Only their initial values matter here; nothing mounts or observes them.
const value = <T>(initial: T) => initial
const runes = {
  $state: Object.assign(value, { raw: value }),
  $derived: Object.assign(value, { by: <T>(read: () => T) => read() })
}
Object.assign(globalThis, runes)
const { terminalAction } = await import('./lifecycle')
const terminals = await import('./registry').finally(() => {
  for (const name of Object.keys(runes)) Reflect.deleteProperty(globalThis, name)
})

const shell = { kind: 'shell', runId: 'run', folderPath: '/project', preset: null } as const
const descriptor: TerminalDescriptor = {
  kind: 'terminal',
  runId: shell.runId,
  folderPath: shell.folderPath,
  terminalKind: 'shell',
  label: 'Shell',
  preset: null,
  taskId: null
}
const view = { update() {}, openLink() {}, canFocus: () => false }

test('releasing all views forgets managers without stopping host runs', async (t) => {
  installPlatform({ native: null } as Platform)
  const first = terminals.getOrCreate(shell, view)
  const second = terminals.getOrCreate({ ...shell, runId: 'run-2' }, view)
  const stop = t.mock.method(backend.pty, 'stop', async () => {})
  const close = t.mock.method(backend.pty, 'close', async () => {})

  terminals.releaseAll()
  await Promise.resolve() // Let any scheduled action send its request.

  assert.equal(terminals.get(first.folderPath, first.id), undefined)
  assert.equal(terminals.get(second.folderPath, second.id), undefined)
  assert.equal(stop.mock.callCount(), 0)
  assert.equal(close.mock.callCount(), 0)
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

function registration(ready = Promise.resolve()): PtyStreamHandle {
  return { ready, dispose() {}, async write() {}, async resize() {} }
}

test(
  'host actions wait for the start RPC, not the browser replay, and route by folder and kind',
  { timeout: 1000 },
  async (t) => {
    const terminal = terminals.getOrCreate(shell, view)
    t.after(terminals.releaseAll)
    const started = Promise.withResolvers<void>()
    const ready = Promise.withResolvers<void>()
    const stop = t.mock.method(backend.pty, 'stop', async () => {})
    const close = t.mock.method(backend.pty, 'close', async () => {})
    void terminal
      .launch(() => ({
        ...registration(ready.promise),
        started: started.promise,
        dispose: () => ready.reject(new DOMException('Detached', 'AbortError'))
      }))
      .catch(() => {}) // Release detaches the pending replay.
    const stopped = terminalAction(descriptor, 'stop')
    await Promise.resolve()
    assert.equal(stop.mock.callCount(), 0)

    started.resolve()
    await stopped
    const task = { ...descriptor, folderPath: 'axome://remote/project', terminalKind: 'task', taskId: 'build' } as const
    await terminalAction(task, 'close')
    assert.deepEqual(
      stop.mock.calls.map((call) => call.arguments),
      [[shell.folderPath, shell.runId, { type: 'shell', preset: null }]]
    )
    assert.deepEqual(
      close.mock.calls.map((call) => call.arguments),
      [[task.folderPath, task.runId, { type: 'task', taskId: 'build' }]]
    )
  }
)

test('a failed stop rejects without touching the view', async (t) => {
  const patches: unknown[] = []
  terminals.getOrCreate(shell, { ...view, update: (patch) => patches.push(patch) })
  t.after(terminals.releaseAll)
  const failure = new Error('host refused stop')
  t.mock.method(backend.pty, 'stop', async () => {
    throw failure
  })
  await assert.rejects(terminalAction(descriptor, 'stop'), failure)
  assert.deepEqual(patches, [])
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

test('opening a rejected launch does not request a run that never existed', async (t) => {
  const terminal = terminals.getOrCreate(shell, view)
  const attach = t.mock.method(backend.pty, 'attach', () => {
    throw new Error('no run to attach')
  })
  const rejected = normalizeWireError({ kind: 'run_launch_rejected', message: 'Unknown shell preset' })
  const font = Promise.withResolvers<void>()
  Object.assign(globalThis, { document: { fonts: { load: () => font.promise } } })
  try {
    await assert.rejects(
      terminal.launch(() => registration(Promise.reject(rejected))),
      rejected
    )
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
