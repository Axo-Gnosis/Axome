import assert from 'node:assert/strict'
import { test } from 'node:test'
import { diskLocation, diskProjectRelative, textDocumentKey } from './document'
import type { TextTab } from './model'
import {
  forgetTab,
  getTextDiskBase,
  isLastTextReference,
  isTextSurfaceDirty,
  markTextSurfaceSaved,
  retainTextTab,
  setTextSurfaceDirty
} from './surfaces/text/buffers.svelte'

const name = 'literal\\name#L5:4'

test('disk locations preserve literal filenames and distinguish filesystem roots by authority', () => {
  assert.deepEqual(diskLocation(`/${name}`), { folderPath: '/', filePath: name })
  assert.deepEqual(diskLocation(`axome://peer/${name}`), { folderPath: 'axome://peer/', filePath: name })
  assert.equal(diskProjectRelative('axome://peer/', `axome://peer/${name}`), name)
  assert.equal(diskProjectRelative('/repo', `axome://peer/repo/${name}`), null)
  assert.equal(diskProjectRelative('/repo', `/repository/${name}`), null)
})

test('two panes share one disk base and only closing the last reference discards it', () => {
  const first: TextTab = {
    id: 'first',
    kind: 'text',
    folderPath: '/project',
    target: { kind: 'disk', path: '/src/file' },
    temporary: false
  }
  const second: TextTab = { ...first, id: 'second', folderPath: '/another' }
  const remote: TextTab = { ...first, id: 'remote', target: { kind: 'disk', path: 'axome://peer/src/file' } }
  for (const tab of [first, second, remote]) retainTextTab(tab)
  assert.equal(textDocumentKey(first.target, first.id), textDocumentKey(second.target, second.id))
  markTextSurfaceSaved('/src/file', 'before', 'v1')
  setTextSurfaceDirty(first.id, true)
  assert.equal(isTextSurfaceDirty(second.id), true)
  assert.equal(isTextSurfaceDirty(remote.id), false)
  assert.equal(isLastTextReference(first), false)
  assert.equal(isLastTextReference(first, new Set([first.id, second.id])), true)
  forgetTab(first)
  assert.equal(isLastTextReference(second), true)
  assert.equal(isTextSurfaceDirty(second.id), true)
  assert.deepEqual(getTextDiskBase('/src/file'), { value: 'before', version: 'v1' })
  forgetTab(second)
  forgetTab(remote)
  assert.equal(getTextDiskBase('/src/file'), undefined)
})
