import test from 'node:test'
import assert from 'node:assert/strict'
import { denseModelRules, providerRuleCount } from './policyRules'

// The host omits empty lists and maps; editors and counts need every list present.
test('denseModelRules fills omitted lists at both levels', () => {
  assert.deepEqual(denseModelRules({}), { allow: [], block: [], providers: {} })
  const rules = denseModelRules({
    allow: ['^a/'],
    providers: {
      empty: {},
      allowOnly: { allow: ['x'] },
      blockOnly: { block: ['y'] },
      mixed: { allow: ['p'], block: ['q'] }
    }
  })
  assert.deepEqual(rules, {
    allow: ['^a/'],
    block: [],
    providers: {
      empty: { allow: [], block: [] },
      allowOnly: { allow: ['x'], block: [] },
      blockOnly: { allow: [], block: ['y'] },
      mixed: { allow: ['p'], block: ['q'] }
    }
  })
  assert.deepEqual(
    ['empty', 'allowOnly', 'blockOnly', 'mixed', 'absent'].map((id) => providerRuleCount(id, rules)),
    [0, 1, 1, 2, 0]
  )
})
