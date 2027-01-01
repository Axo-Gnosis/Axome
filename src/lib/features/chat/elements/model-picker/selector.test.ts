import test from 'node:test'
import assert from 'node:assert/strict'
import type { ChatModel } from '$lib/types/backend'
import {
  canonicalSelector,
  carriedTier,
  joinSelector,
  mergeModels,
  nearestStopIndex,
  resolveSelector,
  splitSelector
} from './selector'

test('effort and tier suffix orders resolve alike and join canonically', () => {
  const parts = { model: 'gpt-x', effort: 'high', tier: 'fast' } as const
  assert.deepEqual(splitSelector('gpt-x:high:fast'), parts)
  assert.deepEqual(splitSelector('gpt-x:fast:high'), parts)
  assert.equal(joinSelector(parts.model, parts.effort, parts.tier), 'gpt-x:high:fast')
  const role = splitSelector('@review:flex:xhigh')!
  assert.deepEqual(role, { model: '@review', effort: 'xhigh', tier: 'flex' })
  assert.equal(joinSelector(role.model, role.effort, role.tier), '@review:xhigh:flex')
})

test('suffix-only selectors and explicit Standard retain their meaning', () => {
  assert.deepEqual(splitSelector(''), { model: '', effort: null, tier: null })
  assert.deepEqual(splitSelector('gpt-x'), { model: 'gpt-x', effort: null, tier: null })
  assert.deepEqual(splitSelector('@review'), { model: '@review', effort: null, tier: null })
  assert.deepEqual(splitSelector(':fast'), { model: '', effort: null, tier: 'fast' })
  assert.deepEqual(splitSelector(':high:fast'), { model: '', effort: 'high', tier: 'fast' })
  assert.deepEqual(splitSelector(':standard'), { model: '', effort: null, tier: 'standard' })
  assert.equal(joinSelector('', null, 'fast'), ':fast')
  assert.equal(joinSelector('gpt-x', null, 'standard'), 'gpt-x:standard')
  assert.equal(joinSelector('gpt-x', null, null), 'gpt-x')
})

test('duplicate, unknown, empty and case-folded suffixes are invalid', () => {
  for (const selector of [
    'gpt-x:low:high',
    'gpt-x:flex:fast',
    'gpt-x:sprint',
    'gpt-x::fast',
    'gpt-x:high:',
    ':',
    'gpt-x:Fast',
    '@review:high:high',
    ':fast:standard'
  ]) {
    assert.equal(splitSelector(selector), null, selector)
  }
})

const model: ChatModel = {
  selector: 'p/m',
  provider: 'p',
  providerName: 'P',
  via: null,
  origin: null,
  backend: { kind: 'native' },
  name: 'Model',
  thinking: ['high'],
  serviceTiers: { fast: 2 },
  contextWindow: 1,
  images: false
}
const colonModel: ChatModel = { ...model, selector: 'p/m:fast' }
const models = [model, colonModel]

test('catalog model IDs take precedence over suffix parsing, including when followed by suffixes', () => {
  assert.deepEqual(splitSelector('p/m:fast', models), { model: 'p/m:fast', effort: null, tier: null })
  assert.deepEqual(splitSelector('p/m:fast:high', models), { model: 'p/m:fast', effort: 'high', tier: null })
  assert.deepEqual(splitSelector('p/m:high:fast', models), { model: 'p/m', effort: 'high', tier: 'fast' })
  assert.deepEqual(splitSelector('p/m:fast:xhigh:ultrafast', models), {
    model: 'p/m:fast',
    effort: 'xhigh',
    tier: 'ultrafast'
  })
  assert.deepEqual(splitSelector('p/custom:ultrafast', models), { model: 'p/custom', effort: null, tier: 'ultrafast' })
})

test('model lookup follows a single role target and finds nothing when the model is unknown', () => {
  const roles = [
    { name: 'review', model: 'p/m:fast:xhigh' },
    { name: 'nested', model: '@review' },
    { name: 'tier-only', model: ':flex' }
  ]
  assert.equal(resolveSelector('@review', models, roles)?.model, colonModel)
  assert.equal(resolveSelector('@nested', models, roles)?.model, undefined)
  assert.equal(resolveSelector('@tier-only', models, roles)?.model, undefined)
  assert.equal(resolveSelector('@absent', models, roles)?.model, undefined)
  assert.deepEqual(resolveSelector('@review:standard', models, roles), {
    parts: { model: '@review', effort: null, tier: 'standard' },
    model: colonModel,
    role: roles[0]
  })
  assert.equal(canonicalSelector({ model: 'p/m', effort: 'fast' as never, tier: null }, models), null)
  assert.equal(
    canonicalSelector({ model: 'p/m', effort: 'high', tier: 'fast' }, [{ ...model, selector: 'p/m:high' }]),
    'p/m:fast:high'
  )
  assert.equal(
    canonicalSelector({ model: 'p/m', effort: 'high', tier: 'fast' }, [
      { ...model, selector: 'p/m:high' },
      { ...model, selector: 'p/m:fast' }
    ]),
    null
  )
})

test('a tier follows a choice only onto a model that offers it', () => {
  const offers = { serviceTiers: { fast: 2 } } as unknown as Parameters<typeof carriedTier>[1]
  const plain = { serviceTiers: {} } as unknown as Parameters<typeof carriedTier>[1]
  assert.equal(carriedTier('fast', offers), 'fast')
  assert.equal(carriedTier('fast', plain), null)
  assert.equal(carriedTier('standard', plain), 'standard')
  // An unknown model (a role with no target, a typed selector) is not second-guessed.
  assert.equal(carriedTier('fast', undefined), 'fast')
  assert.equal(carriedTier(null, offers), null)
})

test('mergeModels keeps catalog rows and appends only driver-live ones', () => {
  const updated: ChatModel = { ...model, thinking: ['low', 'high'] }
  const added: ChatModel = {
    ...model,
    selector: 'agy/flash',
    provider: 'agy',
    backend: { kind: 'driver', driver: 'agy' }
  }
  assert.equal(mergeModels(models, []), models)
  assert.deepEqual(mergeModels(models, [updated, added]), [model, colonModel, added])
})

test('nearestStopIndex finds exact stops and clamps unlisted efforts to the closest stop', () => {
  const stops = ['off', 'low', 'medium', 'high'] as const
  assert.equal(nearestStopIndex(stops, 'medium'), 2)
  assert.equal(nearestStopIndex(stops, 'xhigh'), 3)
  assert.equal(nearestStopIndex(stops, 'minimal'), 0)
  assert.equal(nearestStopIndex([null, ...stops], null), 0)
  assert.equal(nearestStopIndex(stops, null), 0)
})
