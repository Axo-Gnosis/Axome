import test from 'node:test'
import assert from 'node:assert/strict'
import { artifactMentionAt, matchShareUrl, mentionAt } from './mentions'

test('mentionAt and artifactMentionAt stay strictly separated', () => {
  assert.equal(mentionAt.exec('@')?.[1], '')
  assert.equal(mentionAt.exec('@src/app.ts')?.[1], 'src/app.ts')
  assert.equal(mentionAt.exec('see @README.md')?.[1], 'README.md')
  assert.equal(artifactMentionAt.exec('@'), null)
  assert.equal(artifactMentionAt.exec('@src/app.ts'), null)
  assert.equal(artifactMentionAt.exec('see @README.md'), null)

  assert.equal(mentionAt.exec('@@'), null)
  assert.equal(mentionAt.exec('@@demo'), null)
  assert.equal(mentionAt.exec('see @@my-report'), null)
  assert.equal(mentionAt.exec('@@@nested'), null)
  assert.equal(artifactMentionAt.exec('@@')?.[1], '')
  assert.equal(artifactMentionAt.exec('@@demo')?.[1], 'demo')
  assert.equal(artifactMentionAt.exec('see @@my-report')?.[1], 'my-report')

  assert.equal(mentionAt.exec('user@example.com'), null)
  assert.equal(artifactMentionAt.exec('foo@@bar'), null)
})

test('matchShareUrl extracts single-label slug for configured share hosts', () => {
  const hosts = [{ baseDomain: 'share.example.com' }]
  assert.equal(matchShareUrl('https://demo-1.share.example.com', hosts), 'demo-1')
  assert.equal(matchShareUrl('https://demo-1.share.example.com/view/index.html?x=1', hosts), 'demo-1')
  assert.equal(matchShareUrl('  https://abc.share.example.com/  ', hosts), 'abc')
  assert.equal(matchShareUrl('http://abc.share.example.com', hosts), null)
  assert.equal(matchShareUrl('https://a.b.share.example.com', hosts), null)
  assert.equal(matchShareUrl('https://share.example.com', hosts), null)
  assert.equal(matchShareUrl('https://abc.other.example.com', hosts), null)
  assert.equal(matchShareUrl('check https://demo-1.share.example.com', hosts), null)
  assert.equal(matchShareUrl('https://demo-1.share.example.com', []), null)
})
