import assert from 'node:assert/strict'
import test from 'node:test'
import { backend } from './backend'
import { registerHostTransport } from './transport'

test('host routing is separate from daemon arguments except for explicit chat transfer endpoints', async () => {
  const calls: [string, object, (string | null)?][] = []
  registerHostTransport({
    async call<T>(...args: [string, object, (string | null)?]): Promise<T> {
      calls.push(args)
      if (args[0] === 'chats_home') return '/home/Axome' as T
      if (args[0] === 'chat_transfer') return { folderPath: '/canonical', sessionId: 'new' } as T
      return null as T
    },
    statuses: () => ({}),
    reconnect() {},
    readFileBytes() {
      throw new Error('Unexpected file read')
    },
    subscribe() {
      throw new Error('Unexpected subscription')
    },
    openStream() {
      throw new Error('Unexpected stream')
    }
  })

  await Promise.all([
    backend.integrations.getCatalog(),
    backend.settings.get('axome://peer/project'),
    backend.settings.getEffective('/project')
  ])

  assert.equal(await backend.chats.home('peer'), 'axome://peer/home/Axome')
  assert.deepEqual(await backend.chats.copyTo('axome://peer/from', 's', 'axome://other/to'), {
    folderPath: 'axome://other/canonical',
    sessionId: 'new'
  })
  assert.deepEqual(calls, [
    ['integrations_get_catalog', {}, null],
    ['settings_get', {}, 'axome://peer/project'],
    ['settings_get_effective', { folderPath: '/project' }],
    ['chats_home', {}, 'axome://peer/'],
    [
      'chat_transfer',
      { sourceHost: 'peer', folderPath: '/from', sessionId: 's', targetHost: 'other', targetFolder: '/to' }
    ]
  ])
})
