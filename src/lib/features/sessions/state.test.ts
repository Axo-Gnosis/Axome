import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { compileModule } from 'svelte/compiler'
import ts from 'typescript'
import { registerHostTransport, type HostTransport } from '$lib/api/transport'
import type { SessionIndexSnapshot } from '$lib/types/backend'
import type * as SessionState from './state.svelte'

const source = readFileSync(new URL('./state.svelte.ts', import.meta.url), 'utf8')
const javascript = ts.transpileModule(source, {
  compilerOptions: { target: ts.ScriptTarget.ESNext, module: ts.ModuleKind.ESNext }
}).outputText
const compiled = compileModule(javascript, { filename: 'state.svelte.js', generate: 'server' }).js.code
const code = compiled.replace(
  /from (['"])([^'"]+)\1/g,
  (_match, _quote, specifier: string) => `from ${JSON.stringify(import.meta.resolve(specifier))}`
)
const { activateSessionsFolder, getSessionIndex, observeSessionsCache } = (await import(
  `data:text/javascript;base64,${Buffer.from(code).toString('base64')}`
)) as typeof SessionState

const snapshot: SessionIndexSnapshot = {
  sessions: [],
  refreshing: false,
  lastRefreshedAt: '2026-11-27T09:00:00Z',
  error: null,
  warning: null
}
const turn = () => new Promise<void>((resolve) => setImmediate(resolve))

test('session index loads are bounded, shared and dropped on final release', async () => {
  const requests: { method: string; folder: string; reply: PromiseWithResolvers<SessionIndexSnapshot> }[] = []
  let onChanged: (event: { folderPath: string }) => void = () => {}
  let subscriptions = 0
  let unsubscribes = 0
  let active = 0
  let peak = 0
  registerHostTransport({
    call<T>(method: string, { folderPath }: { folderPath: string }): Promise<T> {
      const reply = Promise.withResolvers<SessionIndexSnapshot>()
      requests.push({ method, folder: folderPath, reply })
      peak = Math.max(peak, ++active)
      return reply.promise.finally(() => active--) as Promise<T>
    },
    subscribe(event: string, handler: typeof onChanged) {
      assert.equal(event, 'sessions-changed')
      subscriptions++
      onChanged = handler
      return Promise.resolve(() => {
        unsubscribes++
      })
    },
    openStream: () => {
      throw new Error('Unexpected stream')
    }
  } as HostTransport)

  const folders = ['/a', '/b', 'axome://peer/c', '/d', '/e', '/f']
  const release = folders.map(activateSessionsFolder)
  const releaseAlias = activateSessionsFolder('/a/')
  await turn()
  assert.deepEqual(
    requests.map(({ folder }) => folder),
    folders.slice(0, 4)
  )
  assert.equal(subscriptions, 1)
  assert.equal(getSessionIndex('/f').loading, true)

  release[4]() // Queued; must never hit the transport.
  release[0]() // The alias still keeps the in-flight observation alive.
  onChanged({ folderPath: '/a/' })
  releaseAlias()
  requests[0].reply.resolve(snapshot)
  await turn()
  assert.equal(getSessionIndex('/a').snapshot, null)
  assert.equal(requests[4].folder, '/f')

  requests[2].reply.resolve(snapshot)
  await turn()
  assert.equal(requests[5].folder, folders[2])
  assert.equal(requests[5].method, 'session_index_refresh')
  onChanged({ folderPath: `${folders[2]}/` })
  onChanged({ folderPath: folders[2] })
  requests[5].reply.resolve({ ...snapshot, refreshing: true })
  await turn()
  assert.deepEqual(
    requests.slice(6).map(({ folder, method }) => [folder, method]),
    [[folders[2], 'session_index_get']]
  )
  requests[6].reply.resolve(snapshot)
  await turn()
  assert.deepEqual(getSessionIndex(folders[2]).snapshot, snapshot)

  requests[4].reply.reject(new Error('Peer offline'))
  await turn()
  assert.equal(requests[7].method, 'session_index_refresh')
  requests[7].reply.reject(new Error('Peer offline'))
  await turn()
  assert.deepEqual(getSessionIndex('/f'), { snapshot: null, loading: false, error: 'Peer offline' })

  release.forEach((stop) => stop())
  requests[1].reply.resolve(snapshot)
  requests[3].reply.resolve(snapshot)
  onChanged({ folderPath: '/b' })
  await turn()
  assert.equal(getSessionIndex('/b').snapshot, null)
  assert.equal(requests.length, 8)
  assert.equal(unsubscribes, 1)
  assert.equal(peak, 4)

  // Cache-only observers read SQLite without scanning journals, and upgrade cleanly when expanded.
  requests.length = 0
  const releaseCache = observeSessionsCache('/cached')
  await turn()
  assert.deepEqual(
    requests.map(({ folder, method }) => [folder, method]),
    [['/cached', 'session_index_get']]
  )
  requests[0].reply.resolve(snapshot)
  await turn()
  assert.equal(requests.length, 1, 'cache-only observer must not schedule session_index_refresh')
  assert.deepEqual(getSessionIndex('/cached').snapshot, snapshot)

  const releaseRefresh = activateSessionsFolder('/cached')
  await turn()
  assert.deepEqual(
    requests.slice(1).map(({ folder, method }) => [folder, method]),
    [['/cached', 'session_index_refresh']]
  )
  requests[1].reply.resolve(snapshot)
  await turn()
  releaseRefresh()
  assert.deepEqual(getSessionIndex('/cached').snapshot, snapshot, 'cache remains alive until last observer releases')
  releaseCache()
  assert.equal(getSessionIndex('/cached').snapshot, null)
})
