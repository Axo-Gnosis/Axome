import test from 'node:test'
import assert from 'node:assert/strict'
import {
  basename,
  dirname,
  folderName,
  isEqualOrParent,
  isPathWithin,
  normalizeAbsolutePath,
  parentFolder,
  resolveProjectFile,
  toProjectRelativePath
} from './paths'

test('folder names omit the machine and trailing slashes but preserve the root', () => {
  assert.equal(folderName('/repo/src//'), 'src')
  assert.equal(folderName('axome://h/repo/'), 'repo')
  assert.equal(folderName('axome://h/'), '/')
})

test('remote image parents keep the host and literal filename bytes, including at the root', () => {
  assert.equal(dirname('axome://h/a#/x.png'), 'axome://h/a#')
  assert.equal(dirname('axome://h/x.png'), 'axome://h/')
  assert.equal(parentFolder('axome://h/'), 'axome://h/')
  assert.equal(dirname('x.png'), '')
})

test('Linux backslashes survive normalization and project-relative round trips', () => {
  for (const root of ['/repo', 'axome://h/repo']) {
    const file = 'a\\b#?%20.png'
    const key = `${root}/${file}`
    assert.equal(normalizeAbsolutePath(`${root}//${file}/`), key)
    assert.equal(resolveProjectFile(root, file), key)
    assert.equal(toProjectRelativePath(root, key), file)
    assert.equal(basename(key), file)
    assert.equal(isEqualOrParent(`${root}/a`, key), false)
  }
})

test('containment requires matching hosts and whole path components', () => {
  const root = 'axome://h/repo'
  for (const other of ['/repo/file', 'axome://other/repo/file', 'axome://h/repository/file']) {
    assert.equal(isEqualOrParent(root, other), false)
    assert.equal(isPathWithin(root, other), false)
    assert.equal(toProjectRelativePath(root, other), null)
  }
  assert.equal(isEqualOrParent('/', root), false)
  assert.equal(isPathWithin('/', root), false)
  assert.equal(isEqualOrParent('axome://h/', root), true)
  assert.equal(isPathWithin('axome://h/', root), true)
})
