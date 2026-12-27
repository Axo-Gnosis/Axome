import test from 'node:test'
import assert from 'node:assert/strict'
import { locationKey } from '$lib/utils/location'
import type { ChatBoardEvent, ChatEvent } from '$lib/types/backend'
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
      streams.readFileBytes({ requestId: 'r', folderPath: folder, filePath: 'f', version: 'v', size: 1 }),
      { kind: 'hostUnavailable', host, message: 'unreachable' }
    )
    const events: ChatEvent[] = []
    const chat = streams.attachChat(
      { attachId: 'a', folderPath: folder, sessionId: 's' },
      { onEvent: (event) => events.push(event) }
    )
    await chat.ready
    assert.deepEqual(events, [{ type: 'closed', message: `Folder not found: ${folder}`, missing: false }])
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
    await streams.watchFile({ folderPath: folder, filePath: 'f' }, { onChanged: () => changes++ }).ready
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

test('attachBoard handles snapshot, reconnect, closed, and dispose without colliding with attachChat', async () => {
  const links: On[] = []
  const boardEvents: string[] = []
  const chatEvents: string[] = []
  const { streams, opens } = harness((open, on, index) => {
    links.push(on)
    if (open.kind === 'chat') {
      queueMicrotask(() => on.frame(json({ kind: 'event', event: { type: 'snapshot' } })))
      return
    }
    if (index === 2) {
      queueMicrotask(() => on.frame(json({ kind: 'closed', error: { kind: 'not_found', message: 'gone' } })))
      return
    }
    queueMicrotask(() =>
      on.frame(
        json({
          kind: 'event',
          event: {
            type: 'snapshot',
            snapshot: { rootSessionId: 'root', readOnly: false, participants: [], messages: [], hasMore: false }
          }
        })
      )
    )
  })
  try {
    // Same attachId for both streams verifies `${label}:${attachId}` keys do not collide.
    const chat = streams.attachChat(
      { attachId: 'shared', folderPath: folder, sessionId: 'root' },
      { onEvent: (event) => chatEvents.push(event.type) }
    )
    const board = streams.attachBoard(
      { attachId: 'shared', folderPath: folder, rootSessionId: 'root' },
      { onEvent: (event: ChatBoardEvent) => boardEvents.push(event.type) }
    )
    await Promise.all([chat.ready, board.ready])
    assert.deepEqual(opens, ['chat', 'chat_board'])
    assert.deepEqual(chatEvents, ['snapshot'])
    assert.deepEqual(boardEvents, ['snapshot'])

    links[1].close()
    await afterRetry()
    assert.deepEqual(opens, ['chat', 'chat_board', 'chat_board'])
    assert.deepEqual(boardEvents, ['snapshot', 'reconnecting', 'closed'])

    board.dispose()
    await afterRetry()
    assert.deepEqual(opens, ['chat', 'chat_board', 'chat_board'], 'a closed board is not reopened')
    assert.deepEqual(chatEvents, ['snapshot'], 'disposing the board leaves the chat stream alone')
  } finally {
    streams.dispose()
  }
})
