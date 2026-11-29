import assert from 'node:assert/strict'
import test from 'node:test'
import { computeCodeWindow, splitCodemodeOutput } from './codemodePayload'

test('codemode code windowing folds to 4 lines and centers around errorLine', () => {
  const code = ['l1', 'l2', 'l3', 'l4', 'l5', 'l6', 'l7', 'l8'].join('\n')
  const folded = computeCodeWindow(code, { streaming: false, expanded: false, errorLine: null })
  assert.deepEqual(folded.lines, ['l1', 'l2', 'l3', 'l4'])
  assert.equal(folded.startLine, 1)
  assert.equal(folded.hiddenCount, 4)

  const aroundErr = computeCodeWindow(code, { streaming: false, expanded: false, errorLine: 6 })
  assert.deepEqual(aroundErr.lines, ['l4', 'l5', 'l6', 'l7'])
  assert.equal(aroundErr.startLine, 4)
  assert.equal(aroundErr.clampedErrorLine, 6)

  const liveStream = computeCodeWindow(code, { streaming: true, expanded: false, errorLine: null })
  assert.equal(liveStream.lines.length, 8)
  assert.equal(liveStream.hiddenCount, 0)
})

test('splitCodemodeOutput splits typed failure suffix and preserves printed prose', () => {
  assert.deepEqual(splitCodemodeOutput('(no output)', false, null, null), {
    body: '',
    errorBlock: ''
  })

  const failure = 'Script failed: boom (line 3)\nCompleted before the failure: read ×2.'
  const err = splitCodemodeOutput(`hello\nworld\n\n${failure}`, true, failure, null)
  assert.equal(err.body, 'hello\nworld')
  assert.equal(err.errorBlock, failure)

  const toolErr = splitCodemodeOutput('Tool blocked by policy', true, null, null)
  assert.equal(toolErr.body, '')
  assert.equal(toolErr.errorBlock, 'Tool blocked by policy')

  const printedProse = splitCodemodeOutput('TypeError: printed by script', false, null, null)
  assert.equal(printedProse.body, 'TypeError: printed by script')
  assert.equal(printedProse.errorBlock, '')
})
