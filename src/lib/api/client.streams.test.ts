import test from 'node:test'
import assert from 'node:assert/strict'
import { locationKey } from '$lib/utils/location'
import type { ChatEvent } from '$lib/types/backend'
import type { StreamLink } from './carrier'
import { createStreams, EMPTY_PTY_CURSOR } from './client.streams'

const host = 'a'.repeat(64)
const folder = locationKey(host, '/p')
const unavailable = { kind: 'host_unavailable', host, message: 'unreachable' }
// The first reopen waits one second.
const afterRetry = () => new Promise<void>((resolve) => setTimeout(resolve, 1_100))
const json = (value: unknown) => new TextEncoder().encode('\0' + JSON.stringify(value))

type On = { frame(frame: Uint8Array): void; close(): void }

/** Streams over a scripted carrier: `serve` answers each open, in order. */
function harness(serve: (open: { kind: string }, on: On, index: number) => void) {
  const opens: string[] = []
  const streams = createStreams({
    rpc: async () => undefined as never,
    carrier: {
      openControl: () => Promise.reject(new Error('no control in this test')),
      async openStream(_, text, on) {
        const { open } = JSON.parse(text)
        serve(open, on, opens.push(open.kind) - 1)
        return { send: async () => {}, close: on.close } satisfies StreamLink
      }
    },
    connectionId: () => 'connection',
    onLspDisconnected() {},
    emitLocal() {}
  })
  streams.controlReady(1)
  return { streams, opens }
}

test('a refusal ends the stream with the structured error, even before the open resolves', async () => {
  const { streams, opens } = harness((open, on) => {
    // The refusal frame and the close arrive before openStream resolves.
    const error = open.kind === 'file_read' ? unavailable : { kind: 'folder_missing', path: '/p' }
    on.frame(json({ Err: error }))
    on.close()
  })
  try {
    await assert.rejects(
      streams.readFileBytes({ requestId: 'r', projectPath: folder, filePath: 'f', version: 'v', size: 1 }),
      { kind: 'hostUnavailable', host, message: 'unreachable' }
    )
    const events: ChatEvent[] = []
    const chat = streams.attachChat(
      { attachId: 'a', folderPath: folder, sessionId: 's' },
      { onEvent: (event) => events.push(event) }
    )
    await chat.ready
    assert.deepEqual(events, [
      { type: 'closed', message: `Folder not found: ${folder}`, folderMissing: true, missing: false }
    ])
    await afterRetry()
    assert.deepEqual(opens, ['file_read', 'chat'], 'a final refusal is not retried')
  } finally {
    streams.dispose()
  }
})

test('an unreachable machine is retried while the first replay waits', async () => {
  const reconnecting: boolean[] = []
  const { streams, opens } = harness((open, on, index) => {
    if (index === 0) on.frame(json({ Err: unavailable }))
    else on.frame(json({ kind: 'event', sequence: 1, event: { type: 'synced', run_id: 'run' } }))
  })
  try {
    const pty = streams.attachPty(
      {
        folderPath: folder,
        runId: 'run',
        viewId: 'v',
        cols: 80,
        rows: 24,
        terminal: { type: 'shell' },
        cursor: EMPTY_PTY_CURSOR
      },
      { onReplay: () => true, onReconnecting: (value) => reconnecting.push(value) }
    )
    // The refusal does not settle `ready`; the retried open's replay does.
    await pty.ready
    assert.deepEqual(opens, ['pty', 'pty'])
    assert.deepEqual(reconnecting, [true, false])
  } finally {
    streams.dispose()
  }
})

test('a file watch reopens after its stream closes on its own', async () => {
  const links: On[] = []
  let changes = 0
  const { streams, opens } = harness((_, on) => {
    links.push(on)
    queueMicrotask(() => on.frame(json({ kind: 'ready' })))
  })
  try {
    await streams.watchFile({ projectPath: folder, filePath: 'f' }, { onChanged: () => changes++ }).ready
    links[0].close()
    await afterRetry()
    assert.deepEqual(opens, ['file_watch', 'file_watch'])
    assert.equal(changes, 1, 'the reopened watch catches up on missed edits')
  } finally {
    streams.dispose()
  }
})

test('disposal while a retry waits cancels the retry', async () => {
  const links: On[] = []
  const events: string[] = []
  const { streams, opens } = harness((_, on) => {
    links.push(on)
    queueMicrotask(() => on.frame(json({ kind: 'event', event: { type: 'snapshot' } })))
  })
  try {
    const chat = streams.attachChat(
      { attachId: 'a', folderPath: folder, sessionId: 's' },
      { onEvent: (event) => events.push(event.type) }
    )
    await chat.ready
    links[0].close()
    chat.dispose()
    await afterRetry()
    assert.deepEqual(opens, ['chat'])
    assert.deepEqual(events, ['snapshot', 'reconnecting'])
  } finally {
    streams.dispose()
  }
})
