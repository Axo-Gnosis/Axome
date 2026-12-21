import assert from 'node:assert/strict'
import test from 'node:test'
import { iconExists } from '@hugeicons/core-free-icons/loader'
import { CHAT_ICONS } from './icons'

const key = (slug: string) =>
  slug
    .split('-')
    .map((part) => part[0].toUpperCase() + part.slice(1))
    .join('') + 'Icon'

test('every offered chat icon exists in the installed Hugeicons set, once', () => {
  const missing = CHAT_ICONS.filter((slug) => !iconExists(key(slug)) && !iconExists(key(`${slug}-01`)))
  assert.deepEqual(missing, [])
  assert.equal(new Set(CHAT_ICONS).size, CHAT_ICONS.length)
})
