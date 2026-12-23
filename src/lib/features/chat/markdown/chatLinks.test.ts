import test from 'node:test'
import assert from 'node:assert/strict'
import { codeLinkTarget, splitBareUrls } from './chatLinks'

test('codeLinkTarget links code spans that name files and session URLs', () => {
  for (const text of [
    'src/foo.ts',
    'src/foo.ts:42',
    'src/foo.ts:42-60',
    'src/foo.ts#L4-L9',
    'Cargo.toml:12',
    '/abs/path/file.rs:10:5',
    '/usr/bin',
    '~/.config/axome',
    './scripts',
    'src/lib/',
    'src/lib/utils',
    'src/routes/[id]/+page.svelte',
    'local://plan.md',
    'memory://main/a.md:3',
    'file:///tmp/a.png'
  ]) {
    assert.equal(codeLinkTarget(text), text, text)
  }
})

test('codeLinkTarget leaves other code spans alone', () => {
  for (const text of [
    'README.md',
    'foo.bar',
    'text/html',
    'origin/main',
    'and/or',
    '1/2',
    '10/12/2025',
    '/api',
    'localhost:8080',
    '--flag=a/b',
    '**/*.ts',
    '@scope/pkg',
    'https://example.com/a',
    'javascript:alert(1)',
    'a b/c.ts'
  ]) {
    assert.equal(codeLinkTarget(text), null, text)
  }
})

test('splitBareUrls keeps surrounding punctuation out of the links', () => {
  assert.deepEqual(splitBareUrls('see local://plan.md:42, then (file:///tmp/a.png).'), [
    'see ',
    { url: 'local://plan.md:42' },
    ', then (',
    { url: 'file:///tmp/a.png' },
    ').'
  ])
  for (const text of ['use local:// for scratch', 'write bare local://… in prose']) {
    assert.deepEqual(splitBareUrls(text), [text])
  }
})
