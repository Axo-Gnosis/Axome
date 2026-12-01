import assert from 'node:assert/strict'
import { test } from 'node:test'
import { completeFrontmatter, diagnoseFrontmatter, frontmatterBlock, frontmatterKind } from './schema'

function block(text: string): string[] {
  const lines = text.split('\n')
  const result = frontmatterBlock((n) => lines[n - 1], lines.length)
  assert.ok(result)
  return result
}

test('an unknown agent key warns on the key span', () => {
  const lines = block('---\nname: x\n  \nfavourite: blue\n---\nbody')
  assert.deepEqual(diagnoseFrontmatter('agent', lines), [
    { line: 3, start: 0, end: 9, severity: 'warning', message: 'Unknown key "favourite"' }
  ])
})

test('an invalid enum value errors on the value span', () => {
  const lines = block('---\nrunAs: sometimes\n---')
  const [problem] = diagnoseFrontmatter('agent', lines)
  assert.equal(problem.severity, 'error')
  assert.equal(problem.line, 1)
  assert.equal(lines[1].slice(problem.start, problem.end), 'sometimes')
  assert.match(problem.message, /^Expected one of: root, subagent, any$/)
})

test('key completion on an empty line offers keys not already present', () => {
  const lines = block('---\nname: x\n\n---')
  const labels = completeFrontmatter('agent', lines, 2, 0).map((item) => item.label)
  assert.ok(labels.includes('description'))
  assert.ok(labels.includes('runAs'))
  assert.ok(!labels.includes('name'))
  const runAs = completeFrontmatter('agent', lines, 2, 0).find((item) => item.label === 'runAs')
  assert.deepEqual(
    { insert: runAs?.insert, suggestValues: runAs?.suggestValues },
    { insert: 'runAs: ', suggestValues: true }
  )
})

test('frontmatterKind recognises axo definition paths only', () => {
  assert.equal(frontmatterKind('.axome/axo/agents/x.md'), 'agent')
  assert.equal(frontmatterKind('docs/x.md'), null)
})
