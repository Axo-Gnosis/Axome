import test from 'node:test'
import assert from 'node:assert/strict'
import {
  normalizeNestedMarkdownFences,
  splitMessageBlocks,
  splitMessageBlocksFrom,
  type MessageSplit
} from './markdownBlocks'

test('splitMessageBlocks extracts top-level fenced code blocks alongside markdown slices', () => {
  const source = 'Intro\n\n```markdown\n# Plan\n```\n\nOutro\n'
  assert.deepEqual(splitMessageBlocks(source), [
    { kind: 'markdown', source: 'Intro\n\n' },
    { kind: 'code', lang: 'markdown', code: '# Plan' },
    { kind: 'markdown', source: 'Outro\n' }
  ])
})

test('splitMessageBlocks keeps empty-language code blocks and reference-definition docs intact', () => {
  assert.deepEqual(splitMessageBlocks('```\nhello\n```\n'), [{ kind: 'code', lang: '', code: 'hello' }])
  const withRef = '```ts\nx\n```\n\n[x]: https://e.x\n'
  assert.deepEqual(splitMessageBlocks(withRef), [{ kind: 'markdown', source: withRef }])
})

test('splitMessageBlocks keeps naive nested 3-backtick fences inside markdown blocks intact', () => {
  const source = ['```markdown', '```mermaid', 'flowchart TD', '  A --> B', '```', '```'].join('\n')
  assert.deepEqual(splitMessageBlocks(source), [
    {
      kind: 'code',
      lang: 'markdown',
      code: ['```mermaid', 'flowchart TD', '  A --> B', '```'].join('\n')
    }
  ])
})

test('normalizeNestedMarkdownFences handles streaming, multiple inner blocks, CRLF, and non-markdown fences', () => {
  const streaming = '```markdown\r\n```mermaid\r\nA --> B'
  assert.equal(normalizeNestedMarkdownFences(streaming), '````markdown\r\n```mermaid\r\nA --> B')

  const validFour = '````markdown\n```ts\nconst x = 1\n```\n````\n'
  assert.equal(normalizeNestedMarkdownFences(validFour), validFour)

  const insideRust = '```rust\nlet s = "```markdown\\n```ts\\n";\n```\n'
  assert.equal(normalizeNestedMarkdownFences(insideRust), insideRust)
})

test('splitMessageBlocksFrom matches a full split at every streamed prefix', () => {
  const message = [
    'Intro\n\nTitle\n===\n\n- a\n- b\n\n  continued\n\n',
    '```ts\nconst a = 1\n\n\nconst b = 2\n```\n\n',
    '```markdown\n```mermaid\nA-->B\n```\n```\n\n',
    '> quote\nlazy\n\n<div>\nhtml\n</div>\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n',
    'tail\nsetext\n---\n\nend [^1]\n\n[^1]: note\n'
  ].join('')
  let previous: MessageSplit | null = null
  for (let length = 1; length <= message.length; length++) {
    const source = message.slice(0, length)
    previous = splitMessageBlocksFrom(source, previous)
    assert.deepEqual(previous.blocks, splitMessageBlocks(source), `prefix of ${length}`)
  }
})
