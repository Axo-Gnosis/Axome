import assert from 'node:assert/strict'
import test from 'node:test'
import { backend } from './backend'
import { registerHostTransport } from './transport'

test('startup keeps desktop host routing out of daemon RPC arguments', async () => {
  const calls: [string, object, (string | null)?][] = []
  registerHostTransport({
    async call<T>(...args: [string, object, (string | null)?]): Promise<T> {
      calls.push(args)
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

  assert.deepEqual(calls, [
    ['integrations_get_catalog', {}, null],
    ['settings_get', {}, 'axome://peer/project'],
    ['settings_get_effective', { folderPath: '/project' }]
  ])
})
