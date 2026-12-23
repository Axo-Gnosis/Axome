import test from 'node:test'
import assert from 'node:assert/strict'
import { renderMarkdown } from './renderMarkdown'

const html = async (source: string) => (await renderMarkdown(source)).html

test('links keep every destination openLink handles, and nothing else', async () => {
  for (const [source, href] of [
    ['[p](LOCAL://plan.md#x)', 'local://plan.md#x'],
    ['[c](Cargo.toml:12)', './Cargo.toml:12'],
    ['[t](tel:5551234)', 'tel:5551234'],
    ['[d](doc://a.md)', 'doc://a.md'],
    ['[n](note://1)', 'note://1']
  ] as const) {
    assert.ok((await html(source)).includes(`href="${href}"`), source)
  }
  assert.ok(!(await html('[j](javascript:alert(1))')).includes('href'))
})

test('code spans and bare session URLs become links outside fenced code', async () => {
  assert.ok(
    (await html('`src/a.ts:4`')).includes('<a href="src/a.ts:4" class="axome-code-link"><code>src/a.ts:4</code></a>')
  )
  assert.ok((await html('see local://plan.md.')).includes('<a href="local://plan.md">local://plan.md</a>.'))
  // Clicks decode the href, so a literal percent has to be escaped in it.
  assert.ok((await html('see local://a%20b.md')).includes('<a href="local://a%2520b.md">local://a%20b.md</a>'))
  const fenced = await renderMarkdown('```\nlocal://plan.md\n```')
  assert.ok(!fenced.html.includes('<a'))
  assert.equal(fenced.codeBlocks[0].code, 'local://plan.md')
})

test('images link to their file, and rejected sources resolve as unavailable', async () => {
  const session = await renderMarkdown('![s](local://s.png)')
  assert.ok(session.html.includes('<a href="local://s.png"><img'))
  assert.equal(session.images.length, 1)

  assert.equal((await html('[![s](a.png)](https://e.x)')).match(/<a/g)?.length, 1)

  const rejected = await renderMarkdown('![x](javascript:alert(1))')
  assert.deepEqual(await Promise.all(rejected.images), [{ url: null, local: true }])
})
