import test from 'node:test'
import assert from 'node:assert/strict'
import { IDLE_CHAT_SUMMARY, projectActiveChats } from '$lib/features/active-work/projection'
import { chatHostKey } from '$lib/features/chat/identity'
import type { ActiveChatItem, ChatRow } from '$lib/types/backend'
import { buildInboxItems, chatActions, groupInbox, sectionOf, sortInboxItems, type InboxItem } from './items'
import { describeRow, rowVariant, statusText } from './presentation'
import { highlightSegments, matchesInboxItem, parseInboxQuery } from './query'
import examples from '../../../../src-crates/axome-cli/src/session_query.examples.json'

const folderPath = '/repo/axome'
const remote = `axome://remote${folderPath}`
const now = new Date(2026, 10, 27, 18).getTime()
const daysAgo = (days: number) => new Date(2026, 10, 27 - days, 12).toISOString()
const view = {
  machineName: (host: string | null) => host ?? 'This Machine',
  folderLabel: (path: string) => path,
  isMachineConnected: (host: string | null) => host !== 'other',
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
    unseenRunId: null,
    lastRun: null,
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
      pendingQuestions: index === 0 ? 0 : null,
      waitingAgentText: null,
      pendingReviews: 0,
      activeChildren: 0,
      activeCommands: 0
    }
  }))
  const items = buildInboxItems(rows, [...projectActiveChats(active).values()], view)
  assert.equal(describeRow(items[0]).label, 'Input needed')
  assert.deepEqual(
    items.map(({ key, summary, selected, offline }) => [key, summary.tone, selected, offline]),
    [
      [chatHostKey(folderPath, 'same'), 'waiting', false, false],
      [chatHostKey(remote, 'same'), 'working', true, false],
      [chatHostKey(other, 'same'), 'idle', false, true]
    ]
  )
})

const sample = buildInboxItems(
  [
    row('one', { title: 'Keymap', messageCount: 10, pinned: true }),
    row('two', { folderPath: remote, unseenRunId: 'run', updatedAt: daysAgo(2), messageCount: 40 }),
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
const ids = (items: InboxItem[]) => items.map(({ sessionId }) => sessionId)
type Tone = InboxItem['summary']['tone']
const toned = (item: InboxItem, tone: Tone): InboxItem => ({ ...item, summary: { ...item.summary, tone } })

test('each row occupies just one section; selected suppresses unseen, never waiting', () => {
  const item = sample[1]
  assert.deepEqual(sample.map(sectionOf), ['pinned', 'needs', 'done'])
  assert.equal(sectionOf({ ...item, selected: true }), 'chats')
  assert.equal(sectionOf(toned({ ...item, selected: true }, 'waiting')), 'needs')
  assert.equal(sectionOf(toned(item, 'working')), 'needs')
  assert.equal(sectionOf(toned({ ...item, unseenRunId: null }, 'working')), 'working')
  assert.equal(sectionOf(toned({ ...item, pinned: true }, 'waiting')), 'pinned')
  assert.equal(sectionOf({ ...item, done: true, pinned: true }), 'done')
})

test('pinning changes the section, not the live reason or density', () => {
  const summary = {
    ...IDLE_CHAT_SUMMARY,
    running: true,
    activeCommands: 1,
    activeChildren: 2,
    tone: 'working'
  } as const
  const idle = sample[0]
  const working = { ...idle, summary }
  const waiting = {
    ...idle,
    selected: true,
    summary: { ...summary, tone: 'waiting', pendingQuestions: 2, pendingReviews: 1, waitingAgentText: 'Choose a file' }
  } as const
  const failed = { ...idle, lastRun: { runId: 'a', outcome: 'failed', detail: 'No response' } } as const
  const unread = { ...failed, unseenRunId: 'a' }
  const states = [idle, waiting, working, unread, failed, { ...working, lastRun: failed.lastRun }]
  assert.deepEqual(
    states.map(sectionOf),
    states.map(() => 'pinned')
  )
  const unpinned = states.map((item) => ({ ...item, pinned: false }))
  assert.deepEqual(unpinned.map(sectionOf), ['chats', 'needs', 'working', 'needs', 'chats', 'working'])
  for (const rows of [states, unpinned]) {
    assert.deepEqual(
      rows.map((row) => rowVariant(row, false)),
      ['regular', 'attention', 'regular', 'attention', 'regular', 'regular']
    )
    assert.deepEqual(
      rows.map((row) => describeRow(row).kind),
      ['idle', 'question', 'agents', 'failed', 'failed', 'agents']
    )
  }
  assert.deepEqual(describeRow(waiting), { kind: 'question', label: '2 questions', detail: 'Choose a file' })
  assert.equal(statusText(waiting, describeRow(waiting)), 'Pinned · 2 questions · Review · 2 subagents · 1 command')
  assert.deepEqual(describeRow({ ...waiting, offline: true }), { kind: 'offline', label: 'Offline', detail: null })
  assert.equal(rowVariant(unread, true), 'search')
})

test('only the observed completion can supply a new reply or a failure detail', () => {
  const lastRun = { runId: 'one', outcome: 'done', detail: 'Agent response' } as const
  const item = { ...sample[1], unseenRunId: 'one', lastRun }
  assert.deepEqual(describeRow(item), { kind: 'reply', label: 'New reply', detail: lastRun.detail })
  const updated = { kind: 'updated', label: 'Updated', detail: null }
  assert.deepEqual(describeRow({ ...item, unseenRunId: 'two' }), updated)
  assert.equal(describeRow({ ...item, unseenRunId: null }).kind, 'idle')
  assert.deepEqual(describeRow({ ...item, lastRun: { ...lastRun, detail: null } }), updated)
  const interrupted = { ...item, lastRun: { ...lastRun, outcome: 'interrupted', detail: null } } as const
  assert.equal(describeRow({ ...interrupted, unseenRunId: null }).kind, 'interrupted')
  assert.equal(describeRow({ ...interrupted, selected: true, unseenRunId: 'two' }).kind, 'idle')
  assert.equal(describeRow(toned(interrupted, 'working')).kind, 'interrupted')
  assert.equal(chatActions({ ...interrupted, tone: 'working' }).canStop, true)
})

test('same field OR, across fields AND; free text searches Done too', () => {
  const search = (raw: string) => ids(sample.filter((item) => matchesInboxItem(item, parseInboxQuery(raw), now)))
  assert.deepEqual(search('keymap'), ['one', 'three'])
  assert.deepEqual(search('is:done keymap when:month'), ['three'])
  assert.deepEqual(search('is:pinned is:needs when:week'), ['one', 'two'])
  assert.deepEqual(search('host:ThisMachine host:mot path:repo path:demo when:today'), ['one'])
  assert.deepEqual(search('host:MOT path:axome model:claude-sonnet-4-5'), ['two'])
  assert.deepEqual(search('host:remote path:remote'), [])
  assert.deepEqual(search('three anthropic demo machine'), ['three'])
  const working = toned(sample[0], 'working')
  assert.equal(matchesInboxItem(working, parseInboxQuery('is:working')), true)
  assert.deepEqual(parseInboxQuery('kind:chat project:demo is:open').texts, ['kind:chat', 'project:demo', 'is:open'])
  // Sections are exclusive, facets are not: a pinned waiting chat is in Pinned and matches is:needs.
  const pinnedWaiting = toned(sample[0], 'waiting')
  assert.equal(sectionOf(pinnedWaiting), 'pinned')
  assert.equal(matchesInboxItem(pinnedWaiting, parseInboxQuery('is:needs')), true)
  assert.deepEqual(parseInboxQuery('is:chats'), { ...parseInboxQuery(''), texts: ['is:chats'] })
})

test('groups sections in order; questions and reviews lead Needs You, then the chosen sort', () => {
  const needs = (sessionId: string, updatedAt: string, tone: Tone) =>
    toned({ ...sample[1], sessionId, updatedAt, updatedMs: Date.parse(updatedAt) }, tone)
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
  const items = buildInboxItems(rows, [], view)
  for (const { query, ids: expected } of examples.queries) {
    const parsed = parseInboxQuery(query)
    assert.deepEqual(ids(items.filter((item) => matchesInboxItem(item, parsed, now))), expected, query)
  }
})

test('sorts by newest, oldest and most messages', () => {
  assert.deepEqual(ids(sortInboxItems(sample, 'updated:desc')), ['one', 'two', 'three'])
  assert.deepEqual(ids(sortInboxItems(sample, 'updated:asc')), ['three', 'two', 'one'])
  assert.deepEqual(ids(sortInboxItems(sample, 'messages:desc')), ['two', 'one', 'three'])
})

test('highlights merge overlapping case-insensitive matches', () => {
  assert.deepEqual(highlightSegments('Chat Keymap router', ['keymap', 'key']), [
    { text: 'Chat ', match: false },
    { text: 'Keymap', match: true },
    { text: ' router', match: false }
  ])
})

test('a chat can be stopped while busy, finished only when idle, moved either way, and nothing offline', () => {
  const can = (done: boolean, tone: Tone, offline = false) =>
    Object.entries(chatActions({ done, tone, offline }))
      .filter(([, allowed]) => allowed)
      .map(([name]) => name)
  assert.deepEqual(can(false, 'idle'), ['canFinish', 'canMove'])
  assert.deepEqual(can(false, 'waiting'), ['canStop', 'canMove'])
  assert.deepEqual(can(true, 'idle'), ['canMove', 'canReopen'])
  assert.deepEqual(can(false, 'idle', true), [])
})
