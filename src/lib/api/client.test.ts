import test from 'node:test'
import assert from 'node:assert/strict'
import { locationKey } from '$lib/utils/location'
import { createHostClient, type HostClientOptions } from './client'
import type { CloseReason, ConnectMode } from './carrier'
import { OUTCOME_UNKNOWN, SERVICE_QUIT } from './client.protocol'
import { EMPTY_PTY_CURSOR } from './client.streams'

const host = 'a'.repeat(64)
const other = 'b'.repeat(64)
const local = { settings: { window: 1, typography: 2, machines: {}, shell: 0 }, diagnostics: [{ path: '/local' }] }
const remote = {
  settings: { window: 3, typography: 4, machines: { b: 1 }, shell: 9 },
  diagnostics: [{ path: '/remote' }]
}

const flush = () => new Promise<void>((resolve) => setImmediate(resolve))
const resync = JSON.stringify({ event: { type: 'resync' } })

function session(options: Partial<HostClientOptions> = {}, opening?: (push: (message: string) => void) => void) {
  const intercept: ((reply: (fail?: boolean) => void) => void)[] = []
  const calls: unknown[] = []
  const streams: unknown[] = []
  let push!: (message: string) => void
  const modes: ConnectMode[] = []
  let disconnect!: (reason?: CloseReason) => void
  const client = createHostClient(
    {
      async openControl(on, mode) {
        modes.push(mode)
        push = on.text
        disconnect = on.close
        opening?.(push)
        return {
          connectionId: 'session',
          bufferedAmount: () => 0,
          close: on.close,
          send(message) {
            const { id, host, request } = JSON.parse(message)
            calls.push([host, request.method, request.params])
            const params = request.method === 'settings_get_effective' ? (host ? remote : local) : null
            const reply = (fail = false) => {
              const response = fail
                ? { Err: { kind: 'host_unavailable', host, message: 'try again' } }
                : { Ok: { method: request.method, params } }
              on.text(JSON.stringify({ id, response }))
            }
            const next = intercept.shift()
            if (next) next(reply)
            else reply()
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
    {
      onConnectionState() {},
      onLspDisconnected() {},
      onReconnected() {},
      onResync() {},
      onPeerDisconnected() {},
      onPeerRecovered() {},
      ...options
    }
  )
  function status(state: string, route: 'direct' | 'relay' | null = null) {
    push(JSON.stringify({ event: { type: 'host_status', host, status: { state, lastError: null, route } } }))
  }
  return {
    client,
    calls,
    streams,
    status,
    modes,
    disconnect: (reason?: CloseReason) => disconnect(reason),
    push: (text: string) => push(text),
    intercept,
    holdReply() {
      const pending = Promise.withResolvers<() => void>()
      intercept.push((reply) => pending.resolve(reply))
      return pending.promise
    }
  }
}

test('a requested shutdown settles Stop even when it beats the reply; only Retry may restart', async () => {
  const { client, modes, disconnect, intercept } = session()
  try {
    await client.ready
    intercept.push(() => disconnect('quit'))
    await assert.rejects(client.rpc('service_quit'), { message: SERVICE_QUIT })
    client.reconnect(false)
    await flush()
    disconnect()
    client.reconnect(true)
    await flush()
    assert.deepEqual(modes, ['bootstrap', 'discover', 'retry'])
  } finally {
    client.dispose()
  }
})

test('chat changes identify the machine even without a folder claim', async () => {
  const { client, push } = session()
  const changes: unknown[] = []
  try {
    await client.ready
    await client.subscribe('chats-changed', (change) => changes.push(change))
    const changed = (server?: string) =>
      push(JSON.stringify({ event: { type: 'host', host: server, event: { kind: 'chats_changed', payload: null } } }))
    changed(host)
    client.setInventory(new Set())
    changed(host) // buffered before removal
    changed()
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
  const { client, status, push } = session({ onResync: () => resyncs++ })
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
    push(resync)
    status('unreachable')
    assert.equal(resyncs, 1)
    assert.deepEqual(client.statuses(), { [host]: { state: 'unreachable', lastError: null, route: null } })
    // Stream recovery is armed again: the PTY waits and reattaches once the machine is back.
    assert.deepEqual(runs, [true])
    status('connected')
    await flush()
    assert.deepEqual(runs, [true, false])
  } finally {
    client.dispose()
  }
})

test('host recovery reclaims, rewatches and reattaches only that host; control recovery restores all', async () => {
  const { client, calls, streams, status, disconnect } = session()
  const runs: unknown[] = []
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

test('first Retry drains early Resync only after ready; subsequent opens recover once', async (t) => {
  const events: string[] = []
  let stopped = true
  const { client, disconnect } = session(
    {
      onConnectionState: (state) => events.push(state),
      onReconnected: () => events.push('full'),
      onResync: () => events.push('resync')
    },
    (push) => {
      if (stopped) throw new Error('service stopped')
      push(resync)
    }
  )
  t.after(client.dispose)
  await flush()
  stopped = false
  client.reconnect(true)
  await client.ready
  assert.deepEqual(events, ['connecting', 'reconnecting', 'connected', 'resync'])
  events.length = 0
  disconnect()
  client.reconnect(false)
  await flush()
  assert.deepEqual(events, ['reconnecting', 'connected', 'full'])
})

test('only the latest connection restores declarations, even if Connected beats the re-add', async (t) => {
  const events: string[] = []
  const { client, status, holdReply, calls } = session({
    onPeerDisconnected: () => events.push('lost'),
    onPeerRecovered: () => events.push('ready')
  })
  t.after(client.dispose)
  await client.ready
  const inventory = new Set([host])
  client.setInventory(inventory)
  const path = locationKey(host, '/p')
  await client.claimFolder(path)
  await client.watchDirs(path, ['src'])
  status('connected', 'relay')
  status('connected', 'direct')
  assert.deepEqual(events, [])

  calls.length = 0
  const claim = holdReply()
  const read = holdReply()
  status('unreachable')
  status('connected')
  const lateClaim = await claim
  const snapshot = client.rpc('shell_list', {}, host)
  status('unreachable')
  await assert.rejects(snapshot, { message: OUTCOME_UNKNOWN })
  status('connected')
  lateClaim()
  const lateSnapshot = await read
  lateSnapshot()
  await flush()
  assert.deepEqual(events, ['lost', 'lost', 'ready'])
  assert.equal(calls.length, 4, 'only the latest claim arms its watch')
  client.setInventory(new Set())
  status('connected')
  assert.deepEqual(client.statuses(), {})
  client.setInventory(inventory)
  await flush()
  assert.equal(calls.length, 6)
  status('idle') // A rapid remove/re-add never disappeared from the list.
  client.setInventory(inventory)
  status('connected')
  await flush()
  assert.equal(calls.length, 8)
})

test('changing folders during restore waits for the current claim and ignores stale replies', async (t) => {
  const events: (string | null)[] = []
  const { client, status, holdReply, disconnect } = session({ onPeerRecovered: (id) => events.push(id) })
  t.after(client.dispose)
  await client.ready
  const path = locationKey(host, '/old')
  await client.claimFolder(path)
  const old = holdReply()
  const current = holdReply()
  status('unreachable')
  status('connected')
  const oldReply = await old
  const release = client.releaseFolder(path)
  const claim = client.claimFolder(locationKey(host, '/new'))
  oldReply()
  await release
  const currentReply = await current
  assert.deepEqual(events, [])
  currentReply()
  await claim
  await flush()
  assert.deepEqual(events, [host])

  const stale = holdReply()
  disconnect()
  client.reconnect(false)
  const lateReply = await stale
  disconnect()
  client.reconnect(false)
  lateReply()
  await flush()
  assert.deepEqual(events, [host, host])
})

test('one failed claim cannot block another host or lose a pending Resync', async (t) => {
  const events: unknown[] = []
  const recovered = Promise.withResolvers<void>()
  const { client, intercept, push, disconnect } = session({
    onPeerRecovered(id) {
      events.push(id)
      if (id === host) recovered.resolve()
    },
    onReconnected: (peers) => events.push(['full', ...peers]),
    onResync: (peers) => events.push(['resync', ...peers])
  })
  t.after(client.dispose)
  await client.ready
  await client.claimFolder(locationKey(host, '/p'))
  await client.claimFolder('/local')
  intercept.push((reply) => reply(true))
  disconnect()
  client.reconnect(true)
  await flush()
  push(resync)
  assert.deepEqual(events, [['full', host, null], null, ['resync', host]])
  await recovered.promise
  assert.equal(events.at(-1), host)
})
