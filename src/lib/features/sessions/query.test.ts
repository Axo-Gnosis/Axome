import test from 'node:test'
import assert from 'node:assert/strict'
import { projectActiveChats } from '$lib/features/active-work/projection'
import { chatHostKey } from '$lib/features/chat/identity'
import type { ActiveChatItem, ChatRow } from '$lib/types/backend'
import { buildSessionItems, chatActions, groupInbox, sectionOf, sortSessionItems, type SessionItem } from './items'
import { highlightSegments, matchesSessionItem, parseSessionQuery } from './query'
import examples from '../../../../src-crates/axome-cli/src/session_query.examples.json'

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
  // Sections are exclusive, facets are not: a pinned waiting chat is in Pinned and matches is:needs.
  const pinnedWaiting = { ...sample[0], tone: 'waiting' } as const
  assert.equal(sectionOf(pinnedWaiting), 'pinned')
  assert.equal(matchesSessionItem(pinnedWaiting, parseSessionQuery('is:needs')), true)
  assert.deepEqual(parseSessionQuery('is:chats'), { ...parseSessionQuery(''), texts: ['is:chats'] })
})

test('groups sections in order; questions and reviews lead Needs You, then the chosen sort', () => {
  const needs = (sessionId: string, updatedAt: string, tone: SessionItem['tone']) => ({
    ...sample[1],
    sessionId,
    updatedAt,
    updatedMs: Date.parse(updatedAt),
    tone
  })
  const items = [...sample, needs('older', daysAgo(5), 'waiting'), needs('newer', daysAgo(1), 'idle')]
  const groups = groupInbox(items, 'updated:desc')
  assert.deepEqual(
    groups.map(({ section, rows }) => [section, ids(rows)]),
    [
      ['pinned', ['one']],
      ['needs', ['older', 'newer', 'two']],
      ['done', ['three']]
    ]
  )
})

test('offline rows keep their last known section', () => {
  const offline = sample.map((item) => ({ ...item, offline: true }))
  assert.deepEqual(
    groupInbox(offline, 'updated:desc').map(({ section, rows }) => [section, ids(rows)]),
    [
      ['pinned', ['one']],
      ['needs', ['two']],
      ['done', ['three']]
    ]
  )
})

test('matches the examples shared with the CLI', () => {
  const rows = examples.rows.map((ex) =>
    row(ex.id, {
      folderPath: ex.folder,
      title: ex.title,
      lastMessage: ex.lastMessage === null ? null : { role: 'user', text: ex.lastMessage },
      model: ex.model,
      updatedAt: daysAgo(ex.daysAgo),
      pinned: ex.pinned,
      done: ex.done
    })
  )
  const items = buildSessionItems(rows, [], view)
  for (const { query, ids: expected } of examples.queries) {
    const parsed = parseSessionQuery(query)
    assert.deepEqual(ids(items.filter((item) => matchesSessionItem(item, parsed, now))), expected, query)
  }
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

test('a chat can be stopped while busy, finished or copied only when idle, and nothing offline', () => {
  const can = (done: boolean, tone: SessionItem['tone'], offline = false) =>
    Object.entries(chatActions({ done, tone, offline }))
      .filter(([, allowed]) => allowed)
      .map(([name]) => name)
  assert.deepEqual(can(false, 'idle'), ['canFinish', 'canCopy'])
  assert.deepEqual(can(false, 'waiting'), ['canStop'])
  assert.deepEqual(can(true, 'idle'), ['canCopy', 'canReopen'])
  assert.deepEqual(can(false, 'idle', true), [])
})
