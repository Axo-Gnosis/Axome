import assert from 'node:assert/strict'
import { test } from 'node:test'
import { TurnLayout } from './turnLayout'

test('sparse focus, a contiguous selection and the reading window conserve every row and gap exactly once', () => {
  const turns = Array.from({ length: 1000 }, (_, i) => ({ id: String(i) }))
  const heights = new Map(turns.map(({ id }, i) => [id, 60 + (i % 40)]))
  const layout = new TurnLayout(turns, heights)
  const top = layout.offsets[521]
  assert.equal(layout.at(top - 1), 520)
  assert.equal(layout.at(top), 521)
  const rows = layout.rows(top, 500, ['1', '500', '999'], ['25', '22'])
  assert.ok(rows.length < 30)
  let offset = 0
  for (const { index, before, after } of rows) {
    offset += before
    assert.equal(offset, layout.offsets[index])
    offset += heights.get(String(index))! + 16 + after
  }
  assert.equal(offset, layout.offsets[1000])
  for (const i of [1, 22, 23, 24, 25, 500, 521, layout.at(top + 500), 999])
    assert.ok(rows.some((row) => row.index === i))
})
