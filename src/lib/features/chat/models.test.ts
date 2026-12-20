import assert from 'node:assert/strict'
import test from 'node:test'
import { createHostClient, registerHostClient } from '$lib/api/client'
import type { ChatModelCatalog } from '$lib/types/backend'
import { loadRuneModule } from '$lib/utils/runeModule'
import type * as ModelState from './models.svelte'

const { getChatModels, holdChatModels, loadChatModels, releaseChatModels, reloadChatModels } = await loadRuneModule<
  typeof ModelState
>(import.meta, './models.svelte.ts')

const catalog: ChatModelCatalog = {
  models: [],
  roles: [],
  defaultModel: null,
  defaultThinking: 'off',
  defaultServiceTier: 'standard'
}

type Request = { resolve(catalog: ChatModelCatalog): void; reject(error: Error): void }

test('views share a catalog, refresh it while held and keep it across project switches', async () => {
  const requests: Request[] = []
  const client = createHostClient(
    {
      async openControl(on) {
        return {
          connectionId: 'session',
          bufferedAmount: () => 0,
          close: on.close,
          send(message) {
            const { id, request } = JSON.parse(message)
            assert.equal(request.method, 'chat_models')
            assert.deepEqual(request.params, { folder_path: '/a' })
            const reply = (response: unknown) => on.text(JSON.stringify({ id, response }))
            requests.push({
              resolve: (params) => reply({ Ok: { method: request.method, params } }),
              reject: (error) => reply({ Err: { kind: 'host_unavailable', host: 'peer', message: error.message } })
            })
          }
        }
      },
      openStream() {
        throw new Error('Unexpected stream')
      }
    },
    { onConnectionState() {}, onLspDisconnected() {}, onReconnected() {}, onResync() {} }
  )
  registerHostClient(client)
  await client.ready

  const first = holdChatModels('/a')
  const second = holdChatModels('/a')
  const state = getChatModels('/a')
  assert.equal(requests.length, 1)
  assert.equal(state.catalog, null)
  requests[0].resolve(catalog)
  await loadChatModels('/a')
  assert.deepEqual(state.catalog, catalog)
  const original = state.catalog

  reloadChatModels(null)
  requests[1].resolve(structuredClone(catalog))
  await loadChatModels('/a')
  assert.equal(state.catalog, original)

  reloadChatModels(null)
  reloadChatModels(null)
  reloadChatModels(null)
  assert.equal(requests.length, 3)
  const refreshed = loadChatModels('/a')
  requests[2].resolve(catalog)
  await new Promise<void>((resolve) => setImmediate(resolve))
  assert.equal(requests.length, 4)
  requests[3].resolve(catalog)
  await refreshed

  first()
  second()
  reloadChatModels(null)
  assert.equal(requests.length, 4)
  assert.equal(getChatModels('/a').catalog, original)
  const release = holdChatModels('/a')
  assert.equal(requests.length, 5)
  requests[4].reject(new Error('offline'))
  await loadChatModels('/a')
  assert.equal(state.error, 'offline')
  assert.equal(state.catalog, original)
  const retry = loadChatModels('/a')
  assert.equal(requests.length, 6)
  requests[5].resolve(catalog)
  await retry
  assert.equal(state.error, null)
  release()
  releaseChatModels((path) => path === '/a')
  assert.equal(getChatModels('/a').catalog, null)
  client.dispose()
})
