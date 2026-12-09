import test from 'node:test'
import assert from 'node:assert/strict'
import type { ChatFileChange } from '$lib/types/backend'
import { changeDisplayPath, changeGroups, changeNote, changeOpens } from './changes'
import type { Step, Turn } from './turns'

function turn(id: string, steps: Partial<Step>[]): Turn {
  return { id, steps } as Turn
}

function change(patch: Partial<ChatFileChange>): ChatFileChange {
  return {
    path: '/repo/src/a.ts',
    key: '/repo/src/a.ts',
    url: null,
    status: 'modified',
    before: { sessionId: 'root', sha: 'b' },
    after: { sessionId: 'root', sha: 'a' },
    binary: false,
    omitted: false,
    discontinuous: false,
    additions: 1,
    deletions: 1,
    observed: false,
    unfinished: false,
    ...patch
  }
}

// A change is anchored to the assistant entry that made its root tool call; the backend nets per group.
test('each turn groups the committed assistant entries that made its tool calls', () => {
  const groups = changeGroups([
    turn('user-1', [
      { kind: 'tool', entryId: 'a1' },
      { kind: 'text', entryId: 'a1' },
      { kind: 'tool', entryId: 'a1' },
      { kind: 'tool', entryId: 'a2' }
    ]),
    turn('user-2', [{ kind: 'text', entryId: 'a3' }]),
    // Still streaming: no entry to anchor to yet.
    turn('turn:2', [{ kind: 'tool', entryId: null }])
  ])
  assert.deepEqual(groups, [{ id: 'user-1', entries: ['a1', 'a2'] }])
})

test('a change has no diff when a side is binary, too large, or was never captured', () => {
  assert.equal(changeNote(change({})), null)
  assert.equal(changeNote(change({ status: 'added', before: null })), null)
  assert.equal(changeNote(change({ status: 'deleted', after: null })), null)
  assert.equal(changeNote(change({ binary: true, omitted: true })), 'binary')
  assert.equal(changeNote(change({ omitted: true })), 'tooLarge')
  assert.equal(changeNote(change({ before: null })), 'noDiff')
  assert.equal(changeNote(change({ status: 'deleted', before: null, after: null })), 'noDiff')
})

test('a changed file opens its diff, else the file, else nothing when it is also gone', () => {
  assert.equal(changeOpens(change({})), 'diff')
  assert.equal(changeOpens(change({ before: null })), 'file')
  assert.equal(changeOpens(change({ status: 'deleted', before: null, after: null })), null)
})

test('a scheme URL names the file only in the session that wrote it', () => {
  const local = change({ path: '/sessions/child/local/plan.md', url: 'local://plan.md' })
  assert.equal(changeDisplayPath(local, '/repo', 'root'), 'local://plan.md')
  assert.equal(
    changeDisplayPath({ ...local, after: { sessionId: 'child', sha: 'a' } }, '/repo', 'root'),
    '/sessions/child/local/plan.md'
  )
  assert.equal(changeDisplayPath(change({}), '/repo', 'root'), 'src/a.ts')
})
