import test from 'node:test'
import assert from 'node:assert/strict'
import { IDLE_CHAT_SUMMARY, projectActiveChats } from '$lib/features/active-work/projection'
import { chatHostKey } from '$lib/features/chat/identity'
import type { ActiveChatItem, ChatRow } from '$lib/types/backend'
import { buildInboxItems, chatActions, sortInboxItems, type InboxItem } from './items'
import { describeRow, rowNeedsSecondLine, statusText } from './presentation'
import { buildProjectGroups, sortProjectChats } from './projectGroups'
import { formatProjectDoneQuery, highlightSegments, matchesInboxItem, parseInboxQuery } from './query'
import examples from '../../../../src-crates/axome-cli/src/session_query.examples.json'

const folderPath = '/repo/axome'
const remote = `axome://remote${folderPath}`
const spaceLocal = '/home/toph/Axome'
const spaceRemote = 'axome://remote/home/dev/Axome'
const now = new Date(2026, 10, 27, 18).getTime()
const daysAgo = (days: number) => new Date(2026, 10, 27 - days, 12).toISOString()
const view = {
  machineName: (host: string | null) => host ?? 'This Machine',
  folderLabel: (path: string) => (path === spaceLocal || path === spaceRemote ? 'Space' : path),
  isSpace: (path: string) => path === spaceLocal || path === spaceRemote,
  isMachineConnected: (host: string | null) => host !== 'other',
  isChatSelected: (path: string, id: string) => path === remote && id === 'same'
}

function row(sessionId: string, changes: Partial<ChatRow> = {}): ChatRow {
  return {
    folderPath,
    folderExists: true,
    sessionId,
    title: 'Chat',
    icon: null,
    updatedAt: daysAgo(0),
    lastMessage: null,
    messageCount: 5,
    model: 'anthropic/claude-sonnet-4-5',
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
      pendingArtifactApprovals: 0,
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
    row('one', { title: 'Keymap', messageCount: 10 }),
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

test('chat rows stay one line when local, default branch, and idle; expand for remote, branch, or state', () => {
  const idle = sample[0]
  assert.equal(rowNeedsSecondLine(idle, describeRow(idle), 'main'), false)
  assert.equal(rowNeedsSecondLine(idle, describeRow(idle), 'master'), false)
  assert.equal(rowNeedsSecondLine(idle, describeRow(idle), null), false)
  assert.equal(rowNeedsSecondLine(idle, describeRow(idle), 'relay-fix'), true)
  assert.equal(rowNeedsSecondLine(sample[1], describeRow(sample[1]), 'main'), true)

  const summary = {
    ...IDLE_CHAT_SUMMARY,
    running: true,
    activeCommands: 1,
    activeChildren: 2,
    tone: 'working'
  } as const
  const working = { ...idle, summary }
  const waiting = {
    ...idle,
    selected: true,
    summary: { ...summary, tone: 'waiting', pendingQuestions: 2, pendingReviews: 1, waitingAgentText: 'Choose a file' }
  } as const
  const failed = { ...idle, lastRun: { runId: 'a', outcome: 'failed', detail: 'No response' } } as const

  assert.equal(describeRow(working).detail, null)
  assert.equal(describeRow(waiting).detail, 'Choose a file')
  assert.equal(describeRow(failed).detail, 'No response')
  assert.deepEqual(describeRow(waiting), { kind: 'question', label: '2 questions', detail: 'Choose a file' })
  assert.equal(statusText(waiting, describeRow(waiting)), '2 questions · Review · 2 subagents · 1 command')
  assert.deepEqual(describeRow({ ...waiting, offline: true }), { kind: 'offline', label: 'Offline', detail: null })
})

test('only the observed completion can supply a new reply or a failure detail', () => {
  const lastRun = { runId: 'one', outcome: 'done', detail: 'Agent response' } as const
  const reply = { ...sample[0], unseenRunId: 'one', lastRun }
  assert.deepEqual(describeRow(reply), { kind: 'reply', label: 'New reply', detail: 'Agent response' })
  assert.deepEqual(describeRow({ ...reply, selected: true }), { kind: 'idle', label: 'Idle', detail: null })
  assert.deepEqual(describeRow({ ...reply, unseenRunId: 'two' }), { kind: 'updated', label: 'Updated', detail: null })
})

test('project groups merge by literal path across machines, merge Space, and split Pinned / Active / Recent', () => {
  const kind = { type: 'shell' as const, preset: null }
  const chats = buildInboxItems(
    [
      row('s1', { folderPath: spaceLocal, updatedAt: daysAgo(1) }),
      row('s2', { folderPath: spaceRemote, updatedAt: daysAgo(0) }),
      row('a1', { folderPath, updatedAt: daysAgo(2) }),
      row('a2', { folderPath: remote, updatedAt: daysAgo(0) }),
      row('done-only', { folderPath: '/repo/dormant', done: true, updatedAt: daysAgo(1) }),
      row('active-chat', { folderPath: '/repo/live', updatedAt: daysAgo(3) })
    ],
    [],
    view
  )
  const tree = buildProjectGroups({
    chats,
    projectRows: [
      { folderPath, pinned: true, openedAt: daysAgo(0), dismissedAt: null, exists: true },
      { folderPath: '/repo/empty', pinned: false, openedAt: daysAgo(0), dismissedAt: null, exists: true }
    ],
    terminals: [
      { runId: 'r-local', kind, folderPath, startedAt: 0 },
      { runId: 'r-remote', kind, folderPath: remote, startedAt: 0 },
      { runId: 'r-term-only', kind, folderPath: '/repo/term-only', startedAt: 0 }
    ],
    finishedTerminals: [
      { runId: 'r-remote-failed', kind, folderPath: remote, finishedAt: 0, exitCode: 1, outputAvailable: true }
    ],
    openTabFolders: ['/repo/tab-only'],
    localSpacePath: spaceLocal,
    focusedFolderPath: '/repo/empty',
    sort: 'updated:desc',
    view: { isSpace: view.isSpace, isMachineConnected: view.isMachineConnected }
  })

  assert.equal(tree.space?.name, 'Space')
  assert.equal(tree.space?.chats.length, 2)
  assert.deepEqual(
    tree.sections.map(({ section, projects }) => [section, projects.map((p) => p.name)]),
    [
      ['pinned', ['axome']],
      ['active', ['live', 'tab-only', 'term-only']],
      ['recent', ['empty', 'dormant']]
    ]
  )
  const axome = tree.sections[0].projects[0]
  assert.deepEqual(axome.folderPaths, [folderPath, remote])
  assert.equal(axome.terminalCount, 3)
  assert.equal(axome.terminalState, 'failed')
  assert.equal(axome.focused, false)
  assert.equal(tree.sections[2].projects[0].focused, true)
  assert.equal(tree.sections[2].projects[1].doneCount, 1)
})

test('dismissed and missing folders are omitted from Recent, while active and pinned missing folders stay', () => {
  const chats = buildInboxItems(
    [
      row('gone-done', { folderPath: '/repo/gone-done', folderExists: false, done: true, updatedAt: daysAgo(1) }),
      row('gone-open', { folderPath: '/repo/gone-open', folderExists: false, done: false, updatedAt: daysAgo(1) }),
      row('dismissed-done', { folderPath: '/repo/dismissed', done: true, updatedAt: daysAgo(2) }),
      row('revived-done', { folderPath: '/repo/revived', done: true, updatedAt: daysAgo(0) })
    ],
    [],
    view
  )
  const tree = buildProjectGroups({
    chats,
    projectRows: [
      { folderPath: '/repo/gone-row', pinned: false, openedAt: daysAgo(0), dismissedAt: null, exists: false },
      { folderPath: '/repo/gone-pinned', pinned: true, openedAt: daysAgo(0), dismissedAt: null, exists: false },
      { folderPath: '/repo/dismissed', pinned: false, openedAt: daysAgo(3), dismissedAt: daysAgo(1), exists: true },
      { folderPath: '/repo/revived', pinned: false, openedAt: daysAgo(3), dismissedAt: daysAgo(1), exists: true },
      { folderPath: '/repo/kept', pinned: false, openedAt: daysAgo(0), dismissedAt: null, exists: true }
    ],
    terminals: [],
    finishedTerminals: [],
    openTabFolders: [],
    localSpacePath: null,
    focusedFolderPath: null,
    sort: 'updated:desc',
    view: { isSpace: view.isSpace, isMachineConnected: view.isMachineConnected }
  })

  assert.deepEqual(
    tree.sections.map(({ section, projects }) => [section, projects.map((p) => p.name)]),
    [
      ['pinned', ['gone-pinned']],
      ['active', ['gone-open']],
      ['recent', ['kept', 'revived']]
    ]
  )
})

test('dismissing one peer in a multi-machine Recent group does not bump the surviving offline peer', () => {
  const offlinePeer = `axome://other${folderPath}`
  const chats = buildInboxItems(
    [
      row('local-done', { folderPath, done: true, updatedAt: daysAgo(1) }),
      row('offline-done', { folderPath: offlinePeer, done: true, updatedAt: daysAgo(5) }),
      row('newer-recent', { folderPath: '/repo/newer', done: true, updatedAt: daysAgo(2) })
    ],
    [],
    view
  )
  const tree = buildProjectGroups({
    chats,
    projectRows: [
      { folderPath, pinned: false, openedAt: '', dismissedAt: daysAgo(0), exists: true },
      { folderPath: offlinePeer, pinned: false, openedAt: daysAgo(5), dismissedAt: null, exists: true },
      { folderPath: '/repo/newer', pinned: false, openedAt: daysAgo(2), dismissedAt: null, exists: true }
    ],
    terminals: [],
    finishedTerminals: [],
    openTabFolders: [],
    localSpacePath: null,
    focusedFolderPath: null,
    sort: 'updated:desc',
    view: { isSpace: view.isSpace, isMachineConnected: view.isMachineConnected }
  })

  const recent = tree.sections.find((s) => s.section === 'recent')?.projects ?? []
  assert.deepEqual(
    recent.map((p) => [p.name, p.folderPaths]),
    [
      ['newer', ['/repo/newer']],
      ['axome', [offlinePeer]]
    ]
  )
  assert.equal(recent[1].lastActivityMs, new Date(daysAgo(5)).getTime())
})

test('preferChatExists lets a fresher chat snapshot override stale projectRows.exists in both directions', () => {
  const chats = buildInboxItems(
    [
      row('deleted-on-disk', { folderPath: '/repo/deleted', folderExists: false, done: true, updatedAt: daysAgo(1) }),
      row('recreated-on-disk', { folderPath: '/repo/recreated', folderExists: true, done: true, updatedAt: daysAgo(1) })
    ],
    [],
    view
  )
  const projectRows = [
    { folderPath: '/repo/deleted', pinned: false, openedAt: daysAgo(2), dismissedAt: null, exists: true },
    { folderPath: '/repo/recreated', pinned: false, openedAt: daysAgo(2), dismissedAt: null, exists: false }
  ]
  const run = (preferChatExists: boolean) =>
    buildProjectGroups({
      chats,
      projectRows,
      terminals: [],
      finishedTerminals: [],
      openTabFolders: [],
      localSpacePath: null,
      focusedFolderPath: null,
      sort: 'updated:desc',
      view: {
        isSpace: view.isSpace,
        isMachineConnected: view.isMachineConnected,
        preferChatExists: () => preferChatExists
      }
    })
      .sections.find((s) => s.section === 'recent')
      ?.projects.map((p) => p.name) ?? []

  assert.deepEqual(run(false), ['deleted'])
  assert.deepEqual(run(true), ['recreated'])
})

test('urgent chats float to top inside a project under default sort', () => {
  const chats = buildInboxItems(
    [
      row('newest-idle', { updatedAt: daysAgo(0) }),
      row('older-waiting', { updatedAt: daysAgo(2) }),
      row('mid-unread', { updatedAt: daysAgo(1), unseenRunId: 'u' })
    ],
    [],
    view
  )
  chats[1] = { ...chats[1], summary: { ...IDLE_CHAT_SUMMARY, tone: 'waiting', pendingQuestions: 1 } }
  assert.deepEqual(ids(sortProjectChats(chats, 'updated:desc')), ['older-waiting', 'mid-unread', 'newest-idle'])
})

test('pendingArtifactApprovals drives row state, statusText, urgency, and project attention', () => {
  const idle = sample[0]
  const artifact = {
    ...idle,
    summary: {
      ...IDLE_CHAT_SUMMARY,
      tone: 'waiting' as const,
      pendingArtifactApprovals: 1,
      waitingAgentText: 'Publish report'
    }
  }
  const desc = describeRow(artifact)
  assert.deepEqual(desc, { kind: 'artifact', label: 'Approve publish', detail: 'Publish report' })
  assert.equal(rowNeedsSecondLine(artifact, desc, 'main'), true)
  assert.equal(statusText(artifact, desc), 'Approve publish')

  const questionAndArtifact = {
    ...artifact,
    summary: { ...artifact.summary, pendingQuestions: 1, pendingReviews: 1 }
  }
  assert.equal(statusText(questionAndArtifact, describeRow(questionAndArtifact)), 'Question · Review · Approve publish')

  const reviewAndArtifact = {
    ...artifact,
    summary: { ...artifact.summary, pendingReviews: 1 }
  }
  assert.equal(statusText(reviewAndArtifact, describeRow(reviewAndArtifact)), 'Review · Approve publish')

  const newerIdle = buildInboxItems([row('newer-idle', { updatedAt: daysAgo(0) })], [], view)[0]
  const midUnread = buildInboxItems([row('mid-unread', { updatedAt: daysAgo(1), unseenRunId: 'u' })], [], view)[0]
  const olderArtifact = {
    ...buildInboxItems([row('older-artifact', { updatedAt: daysAgo(2) })], [], view)[0],
    summary: artifact.summary
  }
  assert.deepEqual(ids(sortProjectChats([newerIdle, olderArtifact, midUnread], 'updated:desc')), [
    'older-artifact',
    'mid-unread',
    'newer-idle'
  ])

  const tree = buildProjectGroups({
    chats: [olderArtifact],
    projectRows: [],
    terminals: [],
    finishedTerminals: [],
    openTabFolders: [],
    localSpacePath: null,
    focusedFolderPath: null,
    sort: 'updated:desc',
    view: { isSpace: view.isSpace, isMachineConnected: view.isMachineConnected }
  })
  assert.equal(tree.all[0].attentionTone, 'waiting')
})

test('working-after-failure urgency is 0 and sorts below unread and failed chats', () => {
  const chats = buildInboxItems(
    [
      row('newest-working', {
        updatedAt: daysAgo(0),
        lastRun: { runId: 'f1', outcome: 'failed', detail: 'Timed out' }
      }),
      row('mid-failed', {
        updatedAt: daysAgo(1),
        lastRun: { runId: 'f2', outcome: 'failed', detail: 'No response' }
      }),
      row('oldest-unread', { updatedAt: daysAgo(2), unseenRunId: 'u' })
    ],
    [],
    view
  )
  chats[0] = { ...chats[0], summary: { ...IDLE_CHAT_SUMMARY, running: true, tone: 'working' } }
  assert.deepEqual(ids(sortProjectChats(chats, 'updated:desc')), ['oldest-unread', 'mid-failed', 'newest-working'])
})

test('offline unread chats do not brighten project attention', () => {
  const offlineFolder = `axome://other${folderPath}`
  const chats = buildInboxItems([row('offline-unread', { folderPath: offlineFolder, unseenRunId: 'u' })], [], view)
  const tree = buildProjectGroups({
    chats,
    projectRows: [],
    terminals: [],
    finishedTerminals: [],
    openTabFolders: [],
    localSpacePath: null,
    focusedFolderPath: null,
    sort: 'updated:desc',
    view: { isSpace: view.isSpace, isMachineConnected: view.isMachineConnected }
  })
  assert.equal(tree.all[0].attentionTone, null)
})

test('query operators OR within a field, AND across fields, and format done filters cleanly', () => {
  const search = (q: string) => ids(sample.filter((item) => matchesInboxItem(item, parseInboxQuery(q), now)))
  assert.deepEqual(search('keymap'), ['one', 'three'])
  assert.deepEqual(search('is:needs when:week'), ['two'])
  assert.deepEqual(search('host:remote'), ['two'])
  assert.deepEqual(search('is:done path:demo'), ['three'])
  assert.equal(formatProjectDoneQuery({ isSpace: true, path: spaceLocal }), 'is:done path:Space')
  assert.equal(formatProjectDoneQuery({ isSpace: false, path: '/my repo/app' }), 'is:done path:"/my repo/app"')
})

test('sorts by recency, oldest first, or message count with unknown counts last', () => {
  const none = { ...sample[0], sessionId: 'none', updatedAt: null, updatedMs: 0, messageCount: null }
  assert.deepEqual(ids(sortInboxItems([sample[2], sample[0], sample[1]], 'updated:desc')), ['one', 'two', 'three'])
  assert.deepEqual(ids(sortInboxItems([none, sample[0], sample[2]], 'updated:asc')), ['three', 'one', 'none'])
  assert.deepEqual(ids(sortInboxItems([none, sample[0], sample[1]], 'messages:desc')), ['two', 'one', 'none'])
})

test('matches the query examples shared with the CLI', () => {
  const at = (days: number) => new Date(2026, 10, 27 - days, 12).toISOString()
  const rows = examples.rows.map((ex) =>
    row(ex.id, {
      title: ex.title,
      lastMessage: ex.lastMessage ? { role: 'user', text: ex.lastMessage } : null,
      model: ex.model,
      folderPath: ex.folder,
      updatedAt: at(ex.daysAgo),
      done: ex.done
    })
  )
  const items = buildInboxItems(rows, [], view)
  for (const { query, ids: expected } of examples.queries) {
    const actual = ids(items.filter((item) => matchesInboxItem(item, parseInboxQuery(query), now)))
    assert.deepEqual(actual, expected, `query ${JSON.stringify(query)}`)
  }
})

test('available chat actions follow live tone, Done and connection state', () => {
  assert.deepEqual(chatActions({ done: false, tone: 'idle', offline: false }), {
    canFinish: true,
    canStop: false,
    canMove: true,
    canReopen: false
  })
  assert.deepEqual(chatActions({ done: false, tone: 'working', offline: false }), {
    canFinish: false,
    canStop: true,
    canMove: true,
    canReopen: false
  })
  assert.deepEqual(chatActions({ done: true, tone: 'idle', offline: false }), {
    canFinish: false,
    canStop: false,
    canMove: true,
    canReopen: true
  })
  assert.deepEqual(chatActions({ done: false, tone: 'idle', offline: true }), {
    canFinish: false,
    canStop: false,
    canMove: false,
    canReopen: false
  })
})

test('highlight merges overlapping matches without dropping text', () => {
  assert.deepEqual(highlightSegments('Keymap keys', ['key', 'keymap']), [
    { text: 'Keymap', match: true },
    { text: ' ', match: false },
    { text: 'key', match: true },
    { text: 's', match: false }
  ])
})
