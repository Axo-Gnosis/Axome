import test from 'node:test'
import assert from 'node:assert/strict'
import { loadRuneModule } from '$lib/utils/runeModule'
import type * as Pairing from './pairing.svelte'

const { parsePairLink } = await loadRuneModule<typeof Pairing>(import.meta, './pairing.svelte.ts')

test('pairing previews preserve address order and show relay URLs only on join links', () => {
  const id = 'ab'.repeat(32)
  const link = `axome-pair://${id}/one_time-token`
  const plain = { id, join: false, addresses: [], relays: [], name: 'machine' }
  assert.deepEqual(parsePairLink(link), plain)
  const addresses = ['rune.local:7420', '[2001:db8::1]:1234']
  assert.deepEqual(parsePairLink(`${link}?a=${addresses.map(encodeURIComponent).join('&a=')}`), {
    ...plain,
    addresses,
    name: 'rune-local'
  })
  const url = 'https://relay.example'
  const relay = Buffer.from(JSON.stringify({ url, token: 'secret', pin: null, quicPort: null })).toString('base64url')
  assert.deepEqual(parsePairLink(`${link}?join&r=${relay}`), { ...plain, join: true, relays: [{ url }] })
  assert.equal(parsePairLink(link.replace(id, id.toUpperCase())), null)
  assert.equal(parsePairLink(`${link}?a=[fe80::1]:7420`), null)
  assert.equal(parsePairLink(`${link}?r=${relay}`), null)
  assert.equal(parsePairLink(`${link}?join&unknown`), null)
})
