import test from 'node:test'
import assert from 'node:assert/strict'
import { coalesced } from './coalesce'

test('a burst of requests runs at most one pass and one trailing pass', async () => {
  let passes = 0
  let release!: () => void
  const recover = coalesced(async () => {
    passes++
    await new Promise<void>((resolve) => (release = resolve))
  })
  const burst = Array.from({ length: 10 }, () => recover())
  assert.equal(passes, 1)
  release()
  await Promise.resolve()
  await new Promise((resolve) => setTimeout(resolve))
  assert.equal(passes, 2)
  release()
  await Promise.all(burst)
  assert.equal(passes, 2)
  // Idle again: the next request starts a fresh pass.
  const next = recover()
  assert.equal(passes, 3)
  release()
  await next
})
