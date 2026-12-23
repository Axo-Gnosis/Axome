import test from 'node:test'
import assert from 'node:assert/strict'
import { isLoadableImageSrc, markdownImageSrc, resolveMarkdownImagePath } from './mediaAssets'
import { parseNoteUrl } from './urls'

const local = '/repo/rust/Axome'
const remote = 'axome://server/repo'
const home = '/home/toph'

test('local desktop chat resolves explicit host paths and keeps relative images project-relative', () => {
  const cases = [
    [`${local}/src-tauri/icons/icon.png`, `${local}/src-tauri/icons/icon.png`],
    ['/usr/share/pixmaps/example.png', '/usr/share/pixmaps/example.png'],
    ['/tmp/icon%20name.png?x#y', '/tmp/icon name.png?x#y'],
    ['file:///tmp/icon.png', '/tmp/icon.png'],
    ['file:///tmp/my%20icon.png', '/tmp/my icon.png'],
    ['FiLe://LOCALHOST/tmp/icon.png', '/tmp/icon.png'],
    ['file://other-host/tmp/icon.png', null],
    ['file:/tmp/icon.png', null],
    ['file:icon.png', null],
    ['~/icon.png', `${home}/icon.png`],
    ['~/my%20icon.png', `${home}/my icon.png`],
    ['images/icon.png', 'images/icon.png'],
    ['../outside.png', null],
    ['', null]
  ] as const
  for (const [href, expected] of cases) {
    assert.equal(resolveMarkdownImagePath(href, local, undefined, true, `${home}/`), expected, href)
  }
  for (const invalidHome of [undefined, '', 'relative']) {
    assert.equal(resolveMarkdownImagePath('~/icon.png', local, null, true, invalidHome), null)
  }
  for (const folder of [undefined, '']) {
    assert.equal(resolveMarkdownImagePath('/images/icon.png', folder, null, true, home), null)
  }
})

test('web and remote chats keep project-root paths and reject host-only references', () => {
  for (const [folder, native] of [
    [local, false],
    [remote, true]
  ] as const) {
    assert.equal(resolveMarkdownImagePath('/images/icon.png', folder, null, native, home), 'images/icon.png')
    for (const href of ['~/icon.png', 'file:///tmp/icon.png', 'file://localhost/tmp/icon.png']) {
      assert.equal(resolveMarkdownImagePath(href, folder, null, native, home), null, href)
    }
  }
})

test('file previews retain document and project-root resolution on every platform', () => {
  const cases = [
    ['docs/README.md', 'images/icon.png', 'docs/images/icon.png'],
    ['docs/README.md', '../icon.png', 'icon.png'],
    ['README.md', '/static/favicon.png', 'static/favicon.png'],
    ['', '/static/favicon.png', 'static/favicon.png'],
    ['README.md', 'file:///tmp/icon.png', null],
    ['README.md', '~/icon.png', null]
  ] as const
  for (const [folder, native] of [
    [local, true],
    [local, false],
    [remote, true]
  ] as const) {
    for (const [file, href, expected] of cases) {
      assert.equal(resolveMarkdownImagePath(href, folder, file, native, home), expected, `${folder}: ${href}`)
    }
  }
})

test('markdownImageSrc classifies external and local links before platform resolution', async () => {
  for (const href of [null, undefined, '', '   ']) {
    assert.deepEqual(await markdownImageSrc(href), { url: null, local: true })
  }
  for (const [href, expected] of [
    ['//cdn.example.com/a.png', '//cdn.example.com/a.png'],
    ['  //cdn.example.com/a.png  ', '//cdn.example.com/a.png'],
    ['https://example.com/a.png', 'https://example.com/a.png'],
    ['data:image/png;base64,abc', 'data:image/png;base64,abc']
  ] as const) {
    assert.deepEqual(await markdownImageSrc(href), { url: expected, local: false })
  }
  for (const href of ['file:///tmp/a.png', './local.png', '/abs/a.png']) {
    assert.deepEqual(await markdownImageSrc(href), { url: null, local: true })
  }
})

test('markdownImageSrc hands decoded session URLs to the loader', async () => {
  const load = async (key: string) => key
  assert.deepEqual(await markdownImageSrc('local://a%20b.png', local, null, load), {
    url: 'local://a b.png',
    local: true
  })
  assert.deepEqual(await markdownImageSrc('local://a%20b.png', local, null), { url: null, local: true })
})

test('isLoadableImageSrc allows paths, http(s), file, session and image data URLs only', () => {
  for (const src of [
    'img/a.png',
    'https://x/y.png',
    'FILE:///a.png',
    'data:image/png;base64,AA==',
    'local://a.png',
    'note://1/a.png'
  ]) {
    assert.equal(isLoadableImageSrc(src), true, src)
  }
  for (const src of ['data:text/html,<b>', 'javascript:alert(1)', 'tauri://localhost/x']) {
    assert.equal(isLoadableImageSrc(src), false, src)
  }
})

test('parseNoteUrl handles case-insensitive scheme and percent-decoded segments safely', () => {
  assert.deepEqual(parseNoteUrl('NOTE://abc/img%201.png'), { id: 'abc', name: 'img 1.png' })
  assert.deepEqual(parseNoteUrl('note://abc/'), { id: 'abc', name: null })
  assert.deepEqual(parseNoteUrl('note://abc/bad%ZZ.png'), { id: 'abc', name: 'bad%ZZ.png' })
  assert.deepEqual(parseNoteUrl('note://'), null)
  assert.deepEqual(parseNoteUrl('https://abc/img.png'), null)
})
