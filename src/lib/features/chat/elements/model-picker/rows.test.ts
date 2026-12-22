import assert from 'node:assert/strict'
import test from 'node:test'
import type { ChatModel } from '$lib/types/backend'
import { pickerRows } from './rows'

function model(provider: string, name: string): ChatModel {
  return {
    selector: provider + '/' + name.toLowerCase().split(' ')[0],
    provider,
    providerName: provider,
    name,
    via: null,
    origin: null,
    backend: { kind: 'native' },
    thinking: [],
    serviceTiers: {},
    contextWindow: 100000,
    images: false
  }
}

const models = [model('a', 'Sonnet 5 (Latest)'), model('a', 'Opus'), model('b', 'Solar'), model('b', 'Moon')]

test('search matches whole substrings in any order, not scattered letters', () => {
  const rows = pickerRows({ models, typed: null, search: 'sol' })
  assert.deepEqual(
    rows.filter((row) => row.kind === 'model').map((row) => row.model),
    [models[2]]
  )
})

test('only providers with matches get headings', () => {
  const rows = pickerRows({ models, typed: null, search: 'latest SON' })
  assert.deepEqual(
    rows.map((row) => row.key),
    ['heading:provider:a', 'model:a/sonnet']
  )
})

test('a provider named roles does not collide with the Roles heading', () => {
  const keys = pickerRows({
    models: [model('roles', 'X')],
    roles: [{ name: 'fast', model: 'roles/x' }],
    typed: null,
    search: ''
  }).map((row) => row.key)
  assert.equal(new Set(keys).size, keys.length)
})

test('a custom selector remains available without matches', () => {
  assert.deepEqual(pickerRows({ models, typed: 'x/y', search: 'x/y' }), [{ kind: 'typed', key: 'typed', value: 'x/y' }])
})
