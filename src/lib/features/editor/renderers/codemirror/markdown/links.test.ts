import assert from 'node:assert/strict'
import { test } from 'node:test'

// Bun loads the Svelte state modules links.ts reaches without compiling runes.
const value = <T>(initial: T) => initial
Object.assign(globalThis, {
  $state: Object.assign(value, { raw: value }),
  $derived: Object.assign(value, { by: <T>(read: () => T) => read() })
})

const { collectHeadings, relativeLinkPath } = await import('./links')
const { markdownSupport } = await import('./language')

test('relativeLinkPath writes standard relative links', () => {
  assert.equal(relativeLinkPath('docs/a.md', 'docs/b.md'), 'b.md')
  assert.equal(relativeLinkPath('docs/a.md', 'docs/img/x.png'), 'img/x.png')
  assert.equal(relativeLinkPath('docs/a.md', 'README.md'), '../README.md')
  assert.equal(relativeLinkPath('docs/plan/a.md', 'src/x.ts'), '../../src/x.ts')
  assert.equal(relativeLinkPath('a.md', 'my notes/b c.md'), 'my%20notes/b%20c.md')
})

test('headings slug like the preview', () => {
  const text = '---\nname: x\n---\n## [API](./reference.md)\n\nSetext **Title**\n===\n\n```md\n# not\n```\n\n# API\n'
  const headings = collectHeadings(markdownSupport.language.parser.parse(text), (from, to) => text.slice(from, to))
  assert.deepEqual(
    headings.map((heading) => heading.slug),
    ['api', 'setext-title', 'api-1']
  )
})
