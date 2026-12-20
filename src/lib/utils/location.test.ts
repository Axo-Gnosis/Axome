import test from 'node:test'
import assert from 'node:assert/strict'
import { parseWorkspaceLink, workspaceLink } from './location'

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
