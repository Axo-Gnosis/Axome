import test from 'node:test'
import assert from 'node:assert/strict'
import { locationKey } from '$lib/utils/location'
import { createHostClient } from './client'
import { EMPTY_PTY_CURSOR } from './client.streams'

const host = 'a'.repeat(64)
const other = 'b'.repeat(64)
const local = { settings: { window: 1, typography: 2, machines: {}, shell: 0 }, diagnostics: [{ path: '/local' }] }
const remote = {
  settings: { window: 3, typography: 4, machines: { b: 1 }, shell: 9 },
  diagnostics: [{ path: '/remote' }]
}

function session(onResync = () => {}) {
  const calls: unknown[] = []
  const streams: unknown[] = []
  let push!: (message: string) => void
  let disconnect!: () => void
  const client = createHostClient(
    {
      async openControl(on) {
        push = on.text
        disconnect = on.close
        return {
          connectionId: 'session',
          bufferedAmount: () => 0,
          close: on.close,
          send(message) {
            const { id, host, request } = JSON.parse(message)
            calls.push([host, request.method, request.params])
            const params = request.method === 'settings_get_effective' ? (host ? remote : local) : null
            on.text(JSON.stringify({ id, response: { Ok: { method: request.method, params } } }))
          }
        }
      },
      async openStream(_, text, on) {
        const { host, open } = JSON.parse(text)
        streams.push([host, open.kind, open.folder_path])
        const frame =
          open.kind === 'pty'
            ? { kind: 'event', sequence: 1, event: { type: 'synced', run_id: open.run_id } }
            : { kind: 'ready' }
        on.frame(new TextEncoder().encode('\0' + JSON.stringify(frame)))
        return { send: async () => {}, close: on.close }
      }
    },
    { onConnectionState() {}, onLspDisconnected() {}, onReconnected() {}, onResync }
  )
  function status(state: string) {
    push(JSON.stringify({ event: { type: 'host_status', host, status: { state, lastError: null, route: null } } }))
  }
  return { client, calls, streams, status, disconnect: () => disconnect(), push }
}

test('chat changes identify the machine even without a folder claim', async () => {
  const { client, push } = session()
  const changes: unknown[] = []
  try {
    await client.ready
    await client.subscribe('chats-changed', (change) => changes.push(change))
    for (const server of [host, undefined]) {
      push(JSON.stringify({ event: { type: 'host', host: server, event: { kind: 'chats_changed', payload: null } } }))
    }
    assert.deepEqual(changes, [{ server: host }, { server: null }])
  } finally {
    client.dispose()
  }
})

test('remote effective settings overlay uses local global sections and appends local diagnostics', async () => {
  const { client, calls } = session()
  try {
    await client.ready
    const result = await client.rpc('settings_get_effective', { folderPath: locationKey(host, '/p') })
    assert.deepEqual(calls, [
      [host, 'settings_get_effective', { folder_path: '/p' }],
      [undefined, 'settings_get_effective', { folder_path: null }]
    ])
    assert.deepEqual(result, {
      settings: { ...local.settings, shell: 9 },
      diagnostics: [{ path: locationKey(host, '/remote') }, ...local.diagnostics]
    })
  } finally {
    client.dispose()
  }
})

test('a lost unreachable status is restored by the statuses that follow a resync', async () => {
  let resyncs = 0
  const { client, status, push } = session(() => resyncs++)
  const runs: boolean[] = []
  try {
    await client.ready
    await client.attachPty(
      {
        folderPath: locationKey(host, '/p'),
        runId: 'run',
        viewId: 'view',
        cols: 80,
        rows: 24,
        terminal: { type: 'shell' },
        cursor: EMPTY_PTY_CURSOR
      },
      { onReplay: () => true, onReconnecting: (reconnecting) => runs.push(reconnecting) }
    ).ready
    status('connected')
    // The service's only `unreachable` frame for this machine was lost; it resends the status after `Resync`.
    push(JSON.stringify({ event: { type: 'resync' } }))
    status('unreachable')
    assert.equal(resyncs, 1)
    assert.deepEqual(client.statuses(), { [host]: { state: 'unreachable', lastError: null, route: null } })
    // Stream recovery is armed again: the PTY waits and reattaches once the machine is back.
    assert.deepEqual(runs, [true])
    status('connected')
    await new Promise<void>((resolve) => setImmediate(resolve))
    assert.deepEqual(runs, [true, false])
  } finally {
    client.dispose()
  }
})

test('host recovery reclaims, rewatches and reattaches only that host; control recovery restores all', async () => {
  const { client, calls, streams, status, disconnect } = session()
  const runs: unknown[] = []
  const flush = () => new Promise<void>((resolve) => setImmediate(resolve))
  try {
    await client.ready
    for (const machine of [null, host, other]) {
      const folderPath = locationKey(machine, '/p')
      await client.claimFolder(folderPath)
      await client.watchDirs(folderPath, ['src'])
      await client.watchFile({ folderPath, filePath: 'file' }, { onChanged() {} }).ready
      await client.attachPty(
        {
          folderPath,
          runId: 'run',
          viewId: 'view',
          cols: 80,
          rows: 24,
          terminal: { type: 'shell' },
          cursor: EMPTY_PTY_CURSOR
        },
        { onReplay: () => true, onReconnecting: (reconnecting) => runs.push([machine, reconnecting]) }
      ).ready
    }
    calls.length = streams.length = 0
    status('connected')
    status('unreachable')
    status('connected')
    status('connected')
    await flush()
    assert.deepEqual(client.statuses(), { [host]: { state: 'connected', lastError: null, route: null } })
    assert.deepEqual(calls, [
      [host, 'folder_claim', { folder_path: '/p' }],
      [host, 'files_watch_dirs', { folder_path: '/p', dirs: ['src'] }]
    ])
    assert.deepEqual(streams, [
      [host, 'file_watch', '/p'],
      [host, 'pty', '/p']
    ])
    assert.deepEqual(runs, [
      [host, true],
      [host, false]
    ])
    calls.length = streams.length = 0
    disconnect()
    client.reconnect(true)
    await flush()
    assert.equal(calls.length, 6)
    assert.equal(streams.length, 6)
  } finally {
    client.dispose()
  }
})
