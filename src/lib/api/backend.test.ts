import assert from 'node:assert/strict'
import test from 'node:test'
import { backend } from './backend'
import { createHostClient, registerHostClient } from './client'

const replies: Record<string, unknown> = {
  chat_move: { folderPath: '/canonical', sessionId: 'new', sourceOpen: null },
  chats_home: '/home'
}

test('the machine travels in the envelope, never in daemon arguments, except chat move endpoints', async () => {
  const calls: unknown[] = []
  const client = createHostClient(
    {
      async openControl(on) {
        return {
          connectionId: 'session',
          bufferedAmount: () => 0,
          close: on.close,
          send(message) {
            const { id, host, request } = JSON.parse(message)
            calls.push([host, request.method, request.params])
            const params = replies[request.method] ?? null
            on.text(JSON.stringify({ id, response: { Ok: { method: request.method, params } } }))
          }
        }
      },
      openStream() {
        throw new Error('Unexpected stream')
      }
    },
    {
      onConnectionState() {},
      onLspDisconnected() {},
      onReconnected() {},
      onPeerDisconnected() {},
      onPeerRecovered() {},
      onResync() {}
    }
  )
  registerHostClient(client)
  try {
    await client.ready
    await Promise.all([
      backend.integrations.getCatalog(),
      backend.settings.get('axome://peer/project'),
      backend.settings.getEffective('/project')
    ])
    assert.equal(await backend.chats.home('peer'), 'axome://peer/home')
    assert.deepEqual(await backend.chats.moveTo('axome://peer/from', 's', 'axome://other/to'), {
      folderPath: 'axome://other/canonical',
      sessionId: 'new',
      sourceOpen: null
    })
    // A scope folder on one machine and a host folder on another is a caller bug, not a silent pick.
    await assert.rejects(backend.axo.extensions('axome://peer/project', 'axome://other/'), /Invalid argument/)
    assert.deepEqual(calls, [
      [undefined, 'integrations_get_catalog', {}],
      ['peer', 'settings_get', {}],
      [undefined, 'settings_get_effective', { folder_path: '/project' }],
      ['peer', 'chats_home', {}],
      [
        undefined,
        'chat_move',
        { source_host: 'peer', folder_path: '/from', session_id: 's', target_host: 'other', target_folder: '/to' }
      ]
    ])
  } finally {
    client.dispose()
  }
})
