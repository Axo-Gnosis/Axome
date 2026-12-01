import test, { describe } from 'node:test'
import assert from 'node:assert/strict'
import { parseDiffFromFile } from '@pierre/diffs'
import { applyLineChanges, lineChangesFromHunks } from './lineChanges'

const lines = (...values: (string | number)[]) => values.map((value) => `${value}\n`).join('')
const changesBetween = (old: string, next: string) =>
  lineChangesFromHunks(parseDiffFromFile({ name: 'a', contents: old }, { name: 'a', contents: next }).hunks)

// Staging writes `applyLineChanges` output to the index; a drifted line number corrupts it silently.
describe('lineChangesFromHunks', () => {
  const twelve = Array.from({ length: 12 }, (_, index) => index + 1)
  const pairs: [string, string, string][] = [
    ['edit in the middle', lines(...twelve), lines(...twelve.map((n) => (n === 6 ? 'six' : n)))],
    ['insert at top, delete at bottom', lines(...twelve), lines('zero', ...twelve.slice(0, 11))],
    ['empty to two lines', '', lines('a', 'b')]
  ]
  for (const [name, old, next] of pairs) {
    test(name, () => {
      const changes = changesBetween(old, next)
      assert.ok(changes.length > 0)
      assert.equal(applyLineChanges(old, next, changes), next)
    })
  }

  test('one block of two applies alone', () => {
    const old = lines(...twelve)
    const next = lines(...twelve.map((n) => (n === 2 ? 'two' : n === 11 ? 'eleven' : n)))
    const changes = changesBetween(old, next)
    assert.equal(changes.length, 2)
    assert.equal(applyLineChanges(old, next, [changes[0]]), lines(...twelve.map((n) => (n === 2 ? 'two' : n))))
    assert.equal(applyLineChanges(old, next, [changes[1]]), lines(...twelve.map((n) => (n === 11 ? 'eleven' : n))))
  })

  // The diff view refuses a line action when this check fails: its hunks describe an older file.
  test('changes no longer rebuild a file edited since', () => {
    const old = lines(...twelve)
    const next = lines(...twelve.map((n) => (n === 6 ? 'six' : n)))
    const changes = changesBetween(old, next)
    assert.notEqual(applyLineChanges(old, 'top\n' + next, changes), 'top\n' + next)
  })
})
