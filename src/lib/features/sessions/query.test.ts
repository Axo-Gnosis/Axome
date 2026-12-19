import test from 'node:test'
import assert from 'node:assert/strict'
import { projectActiveChats } from '$lib/features/active-work/projection'
import { chatHostKey } from '$lib/features/chat/identity'
import type { ActiveChatItem, ChatRow } from '$lib/types/backend'
import { buildSessionItems, sectionOf, type SessionItem } from './items'
import { highlightSegments, matchesSessionItem, parseSessionQuery, sortSessionItems } from './query'

const folderPath = '/repo/axome'
const remote = `axome://remote${folderPath}`
const now = new Date(2026, 10, 27, 18).getTime()
const daysAgo = (days: number) => new Date(2026, 10, 27 - days, 12).toISOString()
const view = {
  machineName: (host: string | null) => host ?? 'This Machine',
  locationLabel: (path: string) => path,
  isConnected: (host: string | null) => host !== 'other',
  isChatSelected: (path: string, id: string) => path === remote && id === 'same'
}

function row(sessionId: string, changes: Partial<ChatRow> = {}): ChatRow {
  return {
    folderPath,
    sessionId,
    title: 'Chat',
    icon: null,
    updatedAt: daysAgo(0),
    lastMessage: null,
    messageCount: 5,
    model: 'anthropic/claude-sonnet-4-5',
    pinned: false,
    done: false,
    unseen: false,
    ...changes
  }
}

test('host-qualified keys join only the corresponding live chats, not active drafts', () => {
  const other = `axome://other${folderPath}`
  const rows = [folderPath, remote, other].map((folderPath) => row('same', { folderPath }))
  const active = [folderPath, `${remote}/`, '/draft'].map((folderPath, index): ActiveChatItem => ({
    folderPath,
    sessionId: 'same',
    updatedAt: now,
    title: 'New Chat',
    icon: null,
    summary: {
      running: true,
      pendingQuestions: index === 0 ? 1 : 0,
      pendingReviews: 0,
      activeChildren: 0,
      activeCommands: 0
    }
  }))
  const items = buildSessionItems(rows, [...projectActiveChats(active).values()], view)
  assert.deepEqual(
    items.map(({ key, tone, selected, offline }) => [key, tone, selected, offline]),
    [
      [chatHostKey(folderPath, 'same'), 'waiting', false, false],
      [chatHostKey(remote, 'same'), 'working', true, false],
      [chatHostKey(other, 'same'), 'idle', false, true]
    ]
  )
})

const sample = buildSessionItems(
  [
    row('one', { title: 'Keymap', messageCount: 10, pinned: true }),
    row('two', { folderPath: remote, unseen: true, updatedAt: daysAgo(2), messageCount: 40 }),
    row('three', {
      done: true,
      folderPath: '/src/demo',
      updatedAt: daysAgo(20),
      lastMessage: { role: 'user', text: 'Reuse keymap' }
    })
  ],
  [],
  view
)
const ids = (items: SessionItem[]) => items.map(({ sessionId }) => sessionId)

test('each row occupies just one section; selected suppresses unseen, never waiting', () => {
  const item = sample[1]
  assert.deepEqual(sample.map(sectionOf), ['pinned', 'needs', 'done'])
  assert.equal(sectionOf({ ...item, selected: true }), 'chats')
  assert.equal(sectionOf({ ...item, selected: true, tone: 'waiting' }), 'needs')
  assert.equal(sectionOf({ ...item, tone: 'working' }), 'needs')
  assert.equal(sectionOf({ ...item, unseen: false, tone: 'working' }), 'working')
  assert.equal(sectionOf({ ...item, pinned: true, tone: 'waiting' }), 'pinned')
  assert.equal(sectionOf({ ...item, done: true, pinned: true }), 'done')
})

test('same field OR, across fields AND; free text searches Done too', () => {
  const search = (raw: string) => ids(sample.filter((item) => matchesSessionItem(item, parseSessionQuery(raw), now)))
  assert.deepEqual(search('keymap'), ['one', 'three'])
  assert.deepEqual(search('is:done keymap when:month'), ['three'])
  assert.deepEqual(search('is:pinned is:needs when:week'), ['one', 'two'])
  assert.deepEqual(search('host:ThisMachine host:mot path:repo path:demo when:today'), ['one'])
  assert.deepEqual(search('host:MOT path:axome model:claude-sonnet-4-5'), ['two'])
  assert.deepEqual(search('host:remote path:remote'), [])
  assert.deepEqual(search('three anthropic demo machine'), ['three'])
  const working = { ...sample[0], tone: 'working' } as const
  assert.equal(matchesSessionItem(working, parseSessionQuery('is:working')), true)
  assert.deepEqual(parseSessionQuery('kind:chat project:demo is:open').texts, ['kind:chat', 'project:demo', 'is:open'])
})

test('sorts by newest, oldest and most messages', () => {
  assert.deepEqual(ids(sortSessionItems(sample, 'updated:desc')), ['one', 'two', 'three'])
  assert.deepEqual(ids(sortSessionItems(sample, 'updated:asc')), ['three', 'two', 'one'])
  assert.deepEqual(ids(sortSessionItems(sample, 'messages:desc')), ['two', 'one', 'three'])
})

test('highlights merge overlapping case-insensitive matches', () => {
  assert.deepEqual(highlightSegments('Chat Keymap router', ['keymap', 'key']), [
    { text: 'Chat ', match: false },
    { text: 'Keymap', match: true },
    { text: ' router', match: false }
  ])
})
