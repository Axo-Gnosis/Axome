import assert from 'node:assert/strict'
import { test } from 'node:test'
import { createReadQueue } from './readQueue'

test('loads join, invalidations get a fresh pass, and later activity cannot starve a waiter', async () => {
  const done: Array<() => void> = []
  const queue = createReadQueue(() => new Promise<void>((resolve) => done.push(resolve)))
  const first = queue.load()
  assert.equal(queue.load(), first)
  const afterMutation = queue.refresh()
  assert.notEqual(first, afterMutation)
  assert.equal(queue.refresh(), afterMutation)
  assert.equal(done.length, 1)
  done[0]()
  await first
  assert.equal(done.length, 2)
  const afterWatcher = queue.refresh()
  done[1]()
  await afterMutation
  assert.equal(done.length, 3)
  assert.equal(queue.busy, true)
  done[2]()
  await afterWatcher
  assert.equal(queue.busy, false)
})
