import { backend } from '$lib/api/backend'
import { createStreams, EMPTY_PTY_CURSOR, type PtySinks } from '$lib/api/client.streams'
import { Terminal } from '@xterm/xterm'
import { installPlatform, type Platform } from '$lib/platform'
import assert from 'node:assert/strict'
import { test, type TestContext } from 'node:test'

// Bun does not compile the settings module's Svelte runes.
const value = <T>(initial: T) => initial
const runes = {
  $state: Object.assign(value, { raw: value }),
  $derived: Object.assign(value, { by: <T>(read: () => T) => read() })
}
Object.assign(globalThis, runes)
const { TerminalManager, applyCtrlModifier } = await import('./TerminalManager').finally(() => {
  for (const name of Object.keys(runes)) Reflect.deleteProperty(globalThis, name)
})

const run_id = 'shell'
const encode = (value: string) => new TextEncoder().encode(value)
const cursor = (output_offset = 0, event_sequence = 0, incarnation = 'old') => ({
  incarnation,
  output_offset,
  event_sequence
})

function registration(ready = Promise.resolve()) {
  let sinks: PtySinks
  let disposed = false
  return {
    get disposed() {
      return disposed
    },
    open(_params: unknown, listeners: PtySinks) {
      sinks = listeners
      return {
        ready,
        dispose() {
          disposed = true
        },
        async write() {},
        async resize() {}
      }
    },
    frame: (frame: Parameters<PtySinks['onReplay']>[0]) => sinks.onReplay(frame),
    reset(next = cursor(), lost_bytes = 0) {
      assert.equal(this.frame({ kind: 'reset', cursor: next, lost_bytes }), true)
    },
    output(start_offset: number, bytes: Uint8Array) {
      assert.equal(this.frame({ kind: 'output', start_offset, bytes }), true)
    },
    sync(sequence: number, exited = false) {
      assert.equal(this.frame({ kind: 'event', sequence, event: { type: 'synced', run_id, exited } }), true)
    }
  }
}

function mockAttach(t: TestContext, ...registrations: ReturnType<typeof registration>[]) {
  return t.mock.method(backend.pty, 'attach', (...args: Parameters<typeof backend.pty.attach>) => {
    const next = registrations.shift()
    assert.ok(next, 'unexpected replay registration')
    return next.open(...args)
  })
}

function harness(t: TestContext, font = Promise.resolve()) {
  const renderers: Terminal[] = []
  const titles: string[] = []
  const events: string[] = []
  // Keep xterm's real parser and buffer; only bypass its browser rendering and addons.
  t.mock.method(Terminal.prototype, 'open', function (this: Terminal) {
    this.options.allowProposedApi = true
    renderers.push(this)
  })
  t.mock.method(Terminal.prototype, 'loadAddon', () => {})
  t.mock.method(Terminal.prototype, 'registerCharacterJoiner', () => 0)
  t.mock.method(Terminal.prototype, 'registerLinkProvider', () => ({ dispose() {} }))
  Object.assign(globalThis, {
    document: { fonts: { load: () => font }, createElement: () => ({ style: {}, contains: () => false, remove() {} }) },
    ResizeObserver: class {
      observe() {}
      disconnect() {}
    },
    requestAnimationFrame: () => 0
  })
  const manager = new TerminalManager(
    run_id,
    '/project',
    {
      identity: { type: 'shell', preset: null },
      onTitle: (title) => titles.push(title),
      onEvent: (event) => events.push(event.type),
      renderErrors: false,
      canInteract: () => true
    },
    { update() {}, openLink() {}, canFocus: () => false }
  )
  t.after(() => {
    manager.release()
    for (const name of ['document', 'ResizeObserver', 'requestAnimationFrame']) Reflect.deleteProperty(globalThis, name)
  })
  return {
    manager,
    renderers,
    titles,
    events,
    mount: () => manager.attach({ append() {} } as unknown as HTMLElement)
  }
}

async function lines(terminal: Terminal): Promise<string[]> {
  await new Promise<void>((resolve) => terminal.write('', resolve))
  const buffer = terminal.buffer.active
  return Array.from({ length: buffer.length }, (_, i) => buffer.getLine(i)?.translateToString(true) ?? '').filter(
    Boolean
  )
}

test('startup replay received during font loading is re-registered from empty after mount', async (t) => {
  const font = Promise.withResolvers<void>()
  const starting = Promise.withResolvers<void>()
  const { manager, mount, renderers } = harness(t, font.promise)
  const launch = registration(starting.promise)
  const fresh = registration()
  const attach = mockAttach(t, fresh)

  const surface = mount()
  const started = manager.launch(launch.open)
  const bytes = encode('prompt after mount')
  const beforeMount = bytes.subarray(0, 'prompt'.length)
  launch.reset(cursor(4), 4)
  launch.output(4, beforeMount)
  font.resolve()
  assert.equal(await surface.ready, true)
  const attached = surface.attachRun() // Startup still owns the initial registration.
  launch.output(4 + beforeMount.length, bytes.subarray(beforeMount.length))
  launch.sync(0)
  starting.resolve()
  await started
  await attached

  assert.equal(attach.mock.callCount(), 1)
  assert.equal(launch.disposed, true)
  assert.deepEqual(attach.mock.calls[0].arguments[0].cursor, EMPTY_PTY_CURSOR)
  assert.deepEqual(await lines(renderers[0]), [])
  fresh.reset(cursor(4), 4)
  fresh.output(4, bytes)
  fresh.sync(0)
  assert.deepEqual(await lines(renderers[0]), ['[4 bytes of terminal history were lost]', 'prompt after mount'])
  surface.dispose()
  assert.equal(fresh.disposed, true)
})

test('isolated replay renders output but cannot launch, write to a PTY or run clipboard escapes', async (t) => {
  const { renderers } = harness(t)
  const writeText = t.mock.fn(async () => {})
  const clipboard: Platform['clipboard'] = { writeText, readText: async () => '' }
  installPlatform({ clipboard } as Platform)
  const manager = TerminalManager.preview({
    kind: 'terminal',
    runId: run_id,
    folderPath: 'axome://remote/gone',
    label: 'Shell',
    terminalKind: 'shell',
    preset: 'fish',
    taskId: null
  })
  t.after(() => manager.release())
  await assert.rejects(
    manager.launch(() => assert.fail('launched preview')),
    /Cannot launch/
  )
  const run = registration()
  const attach = mockAttach(t, run)
  const mount = manager.attach({ append() {} } as unknown as HTMLElement)
  await mount.attachRun()
  const params = attach.mock.calls[0].arguments[0]
  assert.equal(params.folderPath, manager.folderPath)
  assert.deepEqual(params.terminal, { type: 'shell', preset: 'fish' })
  const stream = attach.mock.calls[0].result!
  const write = t.mock.method(stream, 'write', async () => {})
  run.reset()
  run.output(0, encode('saved\x1b]52;c;YmFk\x07'))
  run.sync(0)
  manager.sendText('input')
  assert.equal(write.mock.callCount(), 0)
  assert.equal(renderers[0].options.disableStdin, true)
  assert.deepEqual(await lines(renderers[0]), ['saved'])
  assert.equal(writeText.mock.callCount(), 0)
  manager.release()
  assert.equal(run.disposed, true)
})

test('a detached launch releases its registration after startup', async (t) => {
  const { manager } = harness(t)
  const launch = registration()
  await manager.launch(launch.open)
  assert.equal(launch.disposed, true)
})

test('delta and idle remounts retain split UTF-8/OSC state without accepting stale deliveries', async (t) => {
  const { manager, mount, renderers, titles, events } = harness(t)
  const first = registration()
  const delta = registration()
  const idle = registration()
  const attach = mockAttach(t, delta, idle)
  const surface = mount()
  await surface.ready
  await manager.launch(first.open)
  const xtermTitles: string[] = []
  renderers[0].onTitleChange((title) => xtermTitles.push(title))
  const prefix = encode('banner\r\n\x1b]2;λ')
  const split = prefix.length - 1
  first.reset()
  assert.equal(first.frame({ kind: 'event', sequence: 1, event: { type: 'started', run_id } }), true)
  first.output(0, prefix.subarray(0, split))
  first.sync(1)
  assert.deepEqual(await lines(renderers[0]), ['banner'])
  surface.dispose()

  const remount = mount()
  await remount.ready
  await remount.attachRun()
  assert.deepEqual(attach.mock.calls[0].arguments[0].cursor, cursor(split, 1))
  assert.equal(first.disposed, true)
  assert.equal(first.frame({ kind: 'reset', cursor: cursor(0, 0, 'stale'), lost_bytes: 0 }), false)
  assert.equal(first.frame({ kind: 'event', sequence: 2, event: { type: 'exit', run_id } }), false)
  assert.equal(first.frame({ kind: 'output', start_offset: split, bytes: encode('stale') }), false)
  assert.equal(first.frame({ kind: 'closed', message: 'stale' }), false)
  const suffix = Uint8Array.of(prefix[split], ...encode('\x07after'))
  delta.output(split, suffix)
  delta.sync(1)
  assert.equal(delta.frame({ kind: 'event', sequence: 2, event: { type: 'exit', run_id } }), true)
  remount.dispose()

  const idleMount = mount()
  await idleMount.ready
  await idleMount.attachRun()
  assert.deepEqual(attach.mock.calls[1].arguments[0].cursor, cursor(split + suffix.length, 2))
  assert.notEqual(attach.mock.calls[0].arguments[0].viewId, attach.mock.calls[1].arguments[0].viewId)
  idle.sync(2, true)
  assert.equal(renderers.length, 1)
  assert.deepEqual(await lines(renderers[0]), ['banner', 'after', '[Process exited]'])
  assert.deepEqual(titles, ['λ'])
  assert.deepEqual(xtermTitles, ['λ'])
  assert.deepEqual(events, ['started', 'exit'])
  assert.equal(manager.getLastError(), null)
})

test('a launch refused by an unreachable machine stays attached through the retry', async (t) => {
  const { manager, mount, renderers } = harness(t)
  const json = (value: unknown) => new TextEncoder().encode('\0' + JSON.stringify(value))
  const opens: number[] = []
  const streams = createStreams({
    rpc: async () => undefined as never,
    carrier: {
      openControl: () => Promise.reject(new Error('no control in this test')),
      async openStream(_, _open, on) {
        if (opens.push(opens.length) === 1) {
          on.frame(json({ Err: { kind: 'host_unavailable', host: 'a'.repeat(64), message: 'unreachable' } }))
        } else {
          on.frame(json({ kind: 'reset', cursor: cursor(0, 0, 'live'), lost_bytes: 0 }))
          on.frame(Uint8Array.of(1, 0, 0, 0, 0, 0, 0, 0, 0, ...encode('prompt')))
          on.frame(json({ kind: 'event', sequence: 0, event: { type: 'synced', run_id } }))
        }
        return { send: async () => {}, close: on.close }
      }
    },
    connectionId: () => 'connection',
    onLspDisconnected() {},
    emitLocal() {}
  })
  streams.controlReady(1)
  t.after(() => streams.dispose())
  const reconnecting: boolean[] = []
  manager.registerReconnectListener((value) => reconnecting.push(value))
  const surface = mount()
  await surface.ready

  // The first replay waits out the refusal and the one-second reopen.
  await manager.launch((params, sinks) =>
    streams.attachPty({ ...params, terminal: { type: 'shell' }, cursor: EMPTY_PTY_CURSOR }, sinks)
  )

  assert.deepEqual(opens, [0, 1])
  assert.deepEqual(reconnecting, [false, true, false], 'registration reports the idle state first')
  assert.equal(manager.getLastError(), null)
  assert.deepEqual(await lines(renderers[0]), ['prompt'])
})

test('a new incarnation under the same shell ID replaces the renderer and drops incomplete parser state', async (t) => {
  const { manager, mount, renderers, titles } = harness(t)
  const surface = mount()
  await surface.ready
  const old = registration()
  await manager.launch(old.open)
  old.reset()
  const partial = encode('old screen\r\n\x1b]2;old λ')
  old.output(0, partial.subarray(0, -1))
  assert.deepEqual(await lines(renderers[0]), ['old screen'])
  const xtermTitles: string[] = []
  renderers[0].onTitleChange((title) => xtermTitles.push(title))

  const replacement = registration()
  await manager.launch(replacement.open)
  assert.equal(old.disposed, true)
  replacement.reset(cursor(0, 0, 'new'))
  assert.equal(renderers.length, 2)
  renderers[1].onTitleChange((title) => xtermTitles.push(title))
  replacement.output(0, Uint8Array.of(partial[partial.length - 1], ...encode('\x07new screen\r\n\x1b]2;new title\x07')))
  assert.deepEqual(await lines(renderers[1]), ['new screen'])
  assert.deepEqual(titles, ['new title'])
  assert.deepEqual(xtermTitles, ['new title'])
})

test('applyCtrlModifier converts ASCII control characters and leaves other input untouched', () => {
  assert.equal(applyCtrlModifier('c'), '\x03')
  assert.equal(applyCtrlModifier('C'), '\x03')
  assert.equal(applyCtrlModifier('d'), '\x04')
  assert.equal(applyCtrlModifier('l'), '\x0c')
  assert.equal(applyCtrlModifier('['), '\x1b')
  assert.equal(applyCtrlModifier('@'), '\x00')
  assert.equal(applyCtrlModifier('1'), null)
  assert.equal(applyCtrlModifier('ab'), null)
  assert.equal(applyCtrlModifier(''), null)
})

test('sendText disarms sticky Ctrl and notifies listeners', (t) => {
  const { manager } = harness(t)
  const states: boolean[] = []
  const off = manager.registerCtrlListener((armed) => states.push(armed))
  try {
    manager.setCtrlArmed(true)
    manager.sendText('\x1b')
    assert.deepEqual(states, [false, true, false])
  } finally {
    off()
  }
})
