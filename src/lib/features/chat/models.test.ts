import assert from 'node:assert/strict'
import test from 'node:test'
import { backend } from '$lib/api/backend'
import { catalogHosts, refreshCatalogs } from '$lib/features/settings/state/catalogs'
import type { ChatModelCatalog } from '$lib/types/backend'
import { loadRuneModule } from '$lib/utils/runeModule'
import type * as ModelState from './models.svelte'

const { getChatModels, holdChatModels, loadChatModels, releaseChatModels } = await loadRuneModule<typeof ModelState>(
  import.meta,
  './models.svelte.ts'
)

const catalog: ChatModelCatalog = {
  models: [],
  roles: [],
  defaultModel: null,
  defaultThinking: 'off',
  defaultServiceTier: 'standard',
  keepsServiceTier: false,
  personas: [],
  defaultAgent: null
}

test('views share a catalog, refresh it while held and keep it across project switches', async (t) => {
  const requests: PromiseWithResolvers<ChatModelCatalog>[] = []
  t.mock.method(backend.chat, 'models', () => {
    const request = Promise.withResolvers<ChatModelCatalog>()
    requests.push(request)
    return request.promise
  })
  t.after(() => releaseChatModels(() => true))

  const priorHosts = new Set(catalogHosts())
  const remote = 'axome://peer/a'
  const first = holdChatModels(remote)
  const second = holdChatModels(remote)
  const state = getChatModels(remote)
  assert.equal(requests.length, 1)
  assert.equal(state.catalog, null)
  requests[0].resolve(catalog)
  await loadChatModels(remote)
  assert.deepEqual(state.catalog, catalog)
  const original = state.catalog

  assert.deepEqual(new Set(catalogHosts()), new Set([...priorHosts, 'peer']))
  await refreshCatalogs(null)
  assert.equal(requests.length, 1)
  const recovering = refreshCatalogs('peer')
  assert.equal(refreshCatalogs('peer'), recovering)
  await Promise.resolve()
  requests[1].resolve(structuredClone(catalog))
  await recovering
  assert.equal(state.catalog, original)

  const refreshed = refreshCatalogs('peer')
  await Promise.resolve()
  void refreshCatalogs('peer')
  await Promise.resolve()
  assert.equal(requests.length, 3)
  requests[2].resolve(catalog)
  await new Promise<void>((resolve) => setImmediate(resolve))
  assert.equal(requests.length, 4)
  requests[3].resolve(catalog)
  await refreshed

  first()
  second()
  await refreshCatalogs('peer')
  assert.equal(requests.length, 4)
  assert.equal(getChatModels(remote).catalog, original)
  const release = holdChatModels(remote)
  assert.equal(requests.length, 5)
  requests[4].reject(new Error('offline'))
  await loadChatModels(remote)
  assert.equal(state.error, 'offline')
  assert.equal(state.catalog, original)
  const retry = loadChatModels(remote)
  requests[5].resolve({ ...catalog, defaultModel: 'new' })
  await retry
  assert.equal(state.error, null)
  assert.equal(getChatModels(remote).catalog?.defaultModel, 'new')
  release()
  releaseChatModels((path) => path === remote)
  assert.deepEqual(new Set(catalogHosts()), priorHosts)
  assert.equal(getChatModels(remote).catalog, null)
})
