import test from 'node:test'
import assert from 'node:assert/strict'
import { machineLabels, resolveHost } from '$lib/features/machines/identity'
import { editableLocation, locationKey, parseWorkspaceLink, shortPath, workspaceLink } from './location'

test('same-name machines have distinct labels, but only full IDs round-trip for editing', () => {
  const first = { name: 'desk', id: 'a'.repeat(64) }
  const second = { name: 'desk', id: 'b'.repeat(56) + 'a'.repeat(8) }
  const machines = [first, second, { name: first.id, id: 'c'.repeat(64) }]
  const labels = machineLabels(machines)
  assert.notEqual(labels.get(first.id), labels.get(second.id))
  assert.equal(resolveHost(machines, labels.get(second.id)!), null)
  assert.equal(resolveHost(machines, first.name), null)
  assert.equal(resolveHost(machines, first.id), first.id)
  assert.equal(resolveHost(machines, second.id.toUpperCase()), second.id)
  const path = '/repo/%23 #?'
  const link = parseWorkspaceLink(editableLocation(locationKey(second.id, path)))!
  assert.equal(resolveHost(machines, link.host), second.id)
  assert.equal(link.path, path)
  assert.equal(editableLocation(path), path)
})

test('workspace links round-trip literal path bytes', () => {
  for (const path of ['/', '/repo/a#b', '/repo/a?b=c', '/repo/100%/x', '/repo/a\\b', '/home/zoë/日本 語', '/a/%2F/b']) {
    const link = workspaceLink('desk-1', path)
    assert.deepEqual(parseWorkspaceLink(link), { host: 'desk-1', path }, link)
  }
})

test('workspace links reject raw query, fragment and NUL', () => {
  assert.equal(parseWorkspaceLink('axome://desk/a?b'), null)
  assert.equal(parseWorkspaceLink('axome://desk/a#b'), null)
  assert.equal(parseWorkspaceLink('axome://desk/a%00b'), null)
})

test('a short path names the folder and writes only the user home as ~', () => {
  const home = '/home/me'
  assert.deepEqual(shortPath('/home/me/Projects/axome', home), { prefix: '~/Projects/', name: 'axome' })
  assert.deepEqual(shortPath('/home/me', home), { prefix: '', name: '~' })
  assert.deepEqual(shortPath('/home/meow/x', home), { prefix: '/home/meow/', name: 'x' })
  assert.deepEqual(shortPath('/srv/x', null), { prefix: '/srv/', name: 'x' })
  assert.deepEqual(shortPath('/', '/'), { prefix: '', name: '/' })
})
