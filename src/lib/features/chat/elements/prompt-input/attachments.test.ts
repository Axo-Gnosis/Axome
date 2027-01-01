import test from 'node:test'
import assert from 'node:assert/strict'
import type { ChatPart } from '$lib/types/backend'
import { relocateDraftParts } from './attachments'

const file = (path: string): ChatPart => ({ type: 'file', path })

test('a folder move preserves file targets, literal paths and directory markers without changing the source', () => {
  const source = ['README', 'src/', 'src/a#?%.ts', 'src/~/x', 'link/../x', '/new/README', '~/x'].map(file)
  assert.deepEqual(relocateDraftParts(source, 'axome://a/old', 'axome://a/old/src'), {
    parts: ['/old/README', '/old/src/', 'a#?%.ts', '/old/src/~/x', '/old/link/../x', '/new/README', '~/x'].map(file),
    incompatible: []
  })
  assert.deepEqual(source[0], file('README'))
})

test('only a changed folder requires consent to remove note, session and saved references', () => {
  const refs = ['note://id', 'note://id/file.png', 'local://plan.md', 'out://log', 'artifact://demo']
  const source: ChatPart[] = [...refs.map(file), { type: 'saved', url: 'attachment://shot.png', image: true }]
  assert.deepEqual(relocateDraftParts(source, '/repo', '/repo'), { parts: source, incompatible: [] })
  assert.deepEqual(relocateDraftParts(source, '/repo', '/other'), {
    parts: [],
    incompatible: [...refs, 'attachment://shot.png']
  })
})

test('same path on another host keeps only text, paste and inline bytes, in order', () => {
  const text: ChatPart = { type: 'text', text: 'See ' }
  const paste: ChatPart = { type: 'paste', text: '@README' }
  const image: ChatPart = { type: 'content', name: 'shot.png', bytes: 'YQ==' }
  const source = [text, file('README'), paste, file('/repo/README'), image, file('src/')]
  assert.deepEqual(relocateDraftParts(source, 'axome://a/repo', 'axome://b/repo'), {
    parts: [text, paste, image],
    incompatible: ['README', '/repo/README', 'src/']
  })
})
