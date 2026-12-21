import assert from 'node:assert/strict'
import test from 'node:test'
import { GREETINGS, activeBuckets, pickGreeting } from './greetings'

// 2026-12-16 is a Wednesday, 2026-12-19 a Saturday.
const at = (time: string, day = '2026-12-16') => new Date(`${day}T${time}:00`)
const rolls =
  (...values: number[]) =>
  () =>
    values.shift() ?? 0

test('special windows start inclusive and end exclusive, and the weekend stacks on them', () => {
  assert.deepEqual(activeBuckets(at('04:29')), ['goblin'])
  assert.deepEqual(activeBuckets(at('04:30')), ['dawn'])
  assert.deepEqual(activeBuckets(at('07:30')), [])
  assert.deepEqual(activeBuckets(at('12:00')), [])
  assert.deepEqual(activeBuckets(at('22:00')), ['late'])
  assert.deepEqual(activeBuckets(at('00:59')), ['late'])
  assert.deepEqual(activeBuckets(at('01:00')), ['goblin'])
  assert.deepEqual(activeBuckets(at('23:00', '2026-12-19')), ['late', 'weekend'])
})

test('a special window is an even roll against the anytime lines', () => {
  const night = at('02:00')
  assert.equal(pickGreeting(night, rolls(0.49, 0), { agents: true }), GREETINGS.goblin[0])
  assert.equal(pickGreeting(night, rolls(0.5, 0), { agents: true }), GREETINGS.anytime[0])
  assert.equal(pickGreeting(at('12:00'), rolls(0.999), { agents: true }), GREETINGS.anytime.at(-1))
  const pooled = [...GREETINGS.late, ...GREETINGS.weekend]
  assert.equal(pickGreeting(at('23:00', '2026-12-19'), rolls(0, 0.999), { agents: true }), pooled.at(-1))
})

test('lines about picking an agent need agents, and the last pair is not repeated', () => {
  // Outside the special windows there is nothing to roll against, so the one roll picks the line.
  const noon = at('12:00')
  const plain = GREETINGS.anytime.filter((greeting) => !greeting.agents)
  assert.equal(plain.length, GREETINGS.anytime.length - 2)
  for (let index = 0; index < GREETINGS.anytime.length; index++) {
    const roll = index / GREETINGS.anytime.length
    assert.ok(!pickGreeting(noon, rolls(roll), { agents: false }).agents)
  }
  assert.equal(pickGreeting(noon, rolls(0), { agents: false, avoid: plain[0] }), plain[1])
})
