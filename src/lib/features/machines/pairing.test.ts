import test from 'node:test'
import assert from 'node:assert/strict'
import { loadRuneModule } from '$lib/utils/runeModule'
import type * as Pairing from './pairing.svelte'

const { machineNameError, parsePairLink, pairingFailure } = await loadRuneModule<typeof Pairing>(
  import.meta,
  './pairing.svelte.ts'
)

test('pair cannot alias a direct ID or take a managed name, but can replace a direct name', () => {
  const direct = { id: 'a'.repeat(64), name: 'desk', source: 'direct' as const, addresses: [] }
  const managed = { id: 'b'.repeat(64), name: 'lab', source: 'coordinator' as const, addresses: [] }
  const machines = [direct, managed]
  const fresh = 'c'.repeat(64)
  assert.match(machineNameError(machines, direct.id, 'alias', 'pair')!, /Rename/)
  assert.equal(machineNameError(machines, direct.id, direct.name, 'pair'), null)
  assert.equal(machineNameError(machines, fresh, direct.name, 'pair'), null)
  assert.equal(machineNameError(machines, managed.id, managed.name, 'pair'), null)
  assert.equal(machineNameError(machines, managed.id, 'direct-lab', 'pair'), null)
  for (const action of ['pair', 'rename'] as const) {
    assert.ok(machineNameError(machines, fresh, 'lab', action))
    assert.ok(machineNameError(machines, fresh, 'not valid', action))
    assert.equal(machineNameError(machines, fresh, direct.id, action), null)
  }
  assert.ok(machineNameError(machines, fresh, direct.name, 'rename'))
})

test('accepted join failures explain partial success without showing server secrets', () => {
  const secret = 'axome-pair://secret'
  const message = 'The coordinator accepted this invitation, but this computer could not save its membership.'
  assert.equal(pairingFailure({ kind: 'joinAccepted', message }), message)
  assert.doesNotMatch(pairingFailure(new Error(`${message} ${secret}`)), /secret|accepted/)
  assert.doesNotMatch(pairingFailure({ kind: 'hostUnavailable', message: secret }), /secret/)
})

test('pairing previews preserve address order and show relay URLs on join and share links', () => {
  const id = 'ab'.repeat(32)
  const link = `axome-pair://${id}/one_time-token`
  const plain = { id, join: false, share: false, baseDomain: null, addresses: [], relays: [], name: 'machine' }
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
  assert.deepEqual(parsePairLink(`${link}?share&u=share.example.com&a=host:7424&r=${relay}`), {
    ...plain,
    share: true,
    baseDomain: 'share.example.com',
    addresses: ['host:7424'],
    relays: [{ url }],
    name: 'host'
  })
  assert.equal(parsePairLink(link.replace(id, id.toUpperCase())), null)
  assert.equal(parsePairLink(`${link}?a=[fe80::1]:7420`), null)
  assert.equal(parsePairLink(`${link}?r=${relay}`), null)
  assert.equal(parsePairLink(`${link}?join&unknown`), null)
  assert.equal(parsePairLink(`${link}?join&share&u=share.example.com`), null)
  assert.equal(parsePairLink(`${link}?u=share.example.com`), null)
  assert.equal(parsePairLink(`${link}?share`), null)
  assert.equal(parsePairLink(`${link}?share&u=`), null)
  assert.equal(parsePairLink(`${link}?share&u=https%3A%2F%2Fbad`), null)
  assert.equal(parsePairLink(`${link}?share&u=-bad.example`), null)
  assert.equal(parsePairLink(`${link}?share&u=share.example:7425`), null)
  assert.equal(parsePairLink(`${link}?share&u=a.example&u=b.example`), null)
})
