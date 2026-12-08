import test, { describe } from 'node:test'
import assert from 'node:assert/strict'
import { projectActiveChats } from '$lib/features/active-work/projection'
import { chatHostKey, type OpenChatItem } from '$lib/features/chat/identity'
import { terminalItemKey } from '$lib/features/terminal/identity'
import type { ActiveChatItem, ActiveTerminalItem, ChatLiveSummary, IndexedSession } from '$lib/types/backend'
import { toggleToken } from '$lib/utils/queryTokens'
import {
  buildSessionItems,
  createSessionItemProjection,
  EMPTY_INDEX,
  formatRowTime,
  indexSessionWork,
  isSessionSelected,
  projectLiveCounts,
  projectSessionBands,
  statusOrIdle,
  type SessionItem
} from './items'
import type { OpenItem } from './openItem'
import {
  DEFAULT_SESSION_SORT,
  highlightSegments,
  isFlatSessionView,
  matchesSessionItem,
  parseSessionQuery,
  sessionHistoryAvailability,
  sessionHistoryFolders,
  sortSessionItems,
  type SessionSort
} from './query'

const FOLDER = '/repo/axome'
// 2026-11-27 18:00:00 local time
const NOW = new Date(2026, 10, 27, 18, 0, 0).getTime()

function isoAt(dayOffset: number, hour: number, minute = 0): string {
  return new Date(2026, 10, 27 + dayOffset, hour, minute, 0).toISOString()
}

function makeIndexed(overrides: Partial<IndexedSession> & Pick<IndexedSession, 'sessionId'>): IndexedSession {
  return {
    title: 'Session',
    icon: null,
    lastMessage: null,
    messageCount: 10,
    updatedAt: isoAt(0, 14, 0),
    archived: false,
    model: 'anthropic/claude-opus-5-5',
    ...overrides
  }
}

function makeActiveChat(
  overrides: Partial<Omit<ActiveChatItem, 'summary'>> & Pick<ActiveChatItem, 'sessionId'>,
  summary: Partial<ChatLiveSummary> = {}
): ActiveChatItem {
  return {
    folderPath: FOLDER,
    title: 'New Chat',
    icon: null,
    updatedAt: NOW,
    summary: {
      running: false,
      pendingQuestions: 0,
      pendingReviews: 0,
      activeCommands: 0,
      activeChildren: 0,
      ...summary
    },
    ...overrides
  }
}

function makeActiveTerminal(overrides: Partial<ActiveTerminalItem> = {}): ActiveTerminalItem {
  return {
    runId: 'run-shell',
    folderPath: FOLDER,
    kind: { type: 'shell', preset: 'zsh' },
    startedAt: NOW,
    ...overrides
  }
}

function build(
  activeChats: ReadonlyArray<ActiveChatItem>,
  activeTerminals: ReadonlyArray<ActiveTerminalItem>,
  indexed: ReadonlyArray<IndexedSession>,
  openItems: ReadonlyArray<OpenItem> = []
): SessionItem[] {
  const work = indexSessionWork({
    activeChats: [...projectActiveChats(activeChats).values()],
    activeTerminals,
    openItems
  })
  return buildSessionItems({ folderPath: FOLDER, ...work.forFolder(FOLDER), indexed })
}

const sessionIdOf = ({ target }: SessionItem) => (target.kind === 'chat' ? target.sessionId : null)

describe('buildSessionItems', () => {
  test('deduplicates open chats with indexed sessions and retains their live statuses', () => {
    const items = build(
      [
        makeActiveChat({ sessionId: 's-work', title: 'Chat keymap' }, { running: true, activeCommands: 1 }),
        makeActiveChat({ sessionId: 's-wait', title: 'Pause menu crash' }, { pendingQuestions: 1, activeChildren: 1 }),
        makeActiveChat({ sessionId: 's-idle', title: 'Persona work' })
      ],
      [],
      [
        makeIndexed({ sessionId: 's-work', title: 'Chat keymap' }),
        makeIndexed({ sessionId: 's-wait', title: 'Pause menu crash' }),
        makeIndexed({ sessionId: 's-idle', title: 'Persona work' }),
        makeIndexed({ sessionId: 's-indexed', title: 'Port settings dialog' })
      ]
    )

    assert.deepEqual(items.find((item) => sessionIdOf(item) === 's-work')?.activeStatus, {
      tone: 'working',
      label: 'Working',
      detail: '1 background job'
    })
    assert.deepEqual(items.find((item) => sessionIdOf(item) === 's-wait')?.activeStatus, {
      tone: 'waiting',
      label: 'Needs you',
      detail: 'a question is waiting'
    })

    assert.equal(items.find((item) => sessionIdOf(item) === 's-wait')?.activeChat?.summary.activeChildren, 1)

    const open = parseSessionQuery('is:open')
    assert.deepEqual(items.filter((item) => matchesSessionItem(item, open, NOW)).map(sessionIdOf), [
      's-work',
      's-wait',
      's-idle'
    ])
    assert.equal(items.length, 4)
  })

  test('scopes chat rows with equal host session IDs by folder', () => {
    const remoteFolder = 'axome://remote/repo/axome'
    const otherRemote = 'axome://other/repo/axome'
    const sessionId = 'same'
    const local: OpenChatItem = { kind: 'chat', key: 'chat:local', folderPath: FOLDER, sessionId, title: 'New Chat' }
    const remote: OpenChatItem = { ...local, key: 'chat:remote', folderPath: remoteFolder }
    const localIndex = makeIndexed({ sessionId, title: 'Local chat' })
    const remoteIndex = makeIndexed({ sessionId, title: 'Remote chat' })
    const activeChats = [
      makeActiveChat({ sessionId }, { pendingQuestions: 1 }),
      makeActiveChat({ sessionId, folderPath: `${remoteFolder}/` }, { running: true }),
      makeActiveChat({ sessionId, folderPath: otherRemote }, { pendingReviews: 1 })
    ]

    const [history] = build(activeChats, [], [localIndex], [local, remote])
    assert.equal(history.key, local.key)
    assert.equal(history.target, local)
    assert.equal(isSessionSelected(history, remote), false)
    assert.equal(history.tone, 'waiting')

    const [unretained] = build(activeChats, [], [localIndex])
    assert.equal(isSessionSelected(unretained, local), true)
    assert.equal(isSessionSelected(unretained, remote), false)

    const chatsByHostKey = projectActiveChats(activeChats)
    assert.equal(chatsByHostKey.get(chatHostKey(otherRemote, sessionId))?.summary.waitingDetail, 'a review is waiting')
    const work = indexSessionWork({
      activeChats: [...chatsByHostKey.values()],
      activeTerminals: [],
      openItems: [local, remote]
    })
    const rows = (
      [
        [FOLDER, localIndex],
        [remoteFolder, remoteIndex]
      ] as const
    ).flatMap(([folderPath, index]) =>
      buildSessionItems({ folderPath, ...work.forFolder(folderPath), indexed: [index] })
    )
    assert.deepEqual(
      rows.map((row) => [row.key, row.title, row.tone, isSessionSelected(row, remote)]),
      [
        [local.key, localIndex.title, 'waiting', false],
        [remote.key, remoteIndex.title, 'working', true]
      ]
    )
  })

  test('distinguishes review vs question waiting summaries', () => {
    const [reviewItem] = build(
      [makeActiveChat({ sessionId: 's-rev' }, { pendingReviews: 1 })],
      [],
      [makeIndexed({ sessionId: 's-rev', title: 'Plan review' })]
    )
    assert.equal(reviewItem.isActive, true)
    assert.deepEqual(reviewItem.activeStatus, {
      tone: 'waiting',
      label: 'Needs you',
      detail: 'a review is waiting'
    })
  })

  test('labels live shell and task rows from their terminal kind', () => {
    const items = build(
      [],
      [
        makeActiveTerminal({ runId: 'shell-default', kind: { type: 'shell', preset: null } }),
        makeActiveTerminal({ runId: 'shell-empty', kind: { type: 'shell', preset: '' } }),
        makeActiveTerminal(),
        makeActiveTerminal({ runId: 'task', kind: { type: 'task', taskId: 'build' } })
      ],
      []
    )
    assert.deepEqual(
      items.map(({ title, target }) => [title, target.kind === 'terminal' && target.terminalKind]),
      [
        ['Terminal', 'shell'],
        ['Terminal', 'shell'],
        ['Terminal · zsh', 'shell'],
        ['build', 'task']
      ]
    )
  })

  test('retained drafts keep their exact open targets without extending search', () => {
    const draft: OpenChatItem = {
      kind: 'chat',
      key: 'chat:draft',
      folderPath: FOLDER,
      sessionId: null,
      title: 'New Chat'
    }
    const [draftRow] = projectSessionBands([], [], [draft]).live
    assert.equal(draftRow.target, draft)
    assert.equal(isSessionSelected(draftRow, draft), true)
    assert.equal(statusOrIdle(draftRow, NOW).label, 'New chat')
    assert.deepEqual(build([], [], [], [draft]), [])
  })

  test('project bands list open chats and drafts as live, leave pinned out, and count what they list', () => {
    const shelved: OpenChatItem = {
      kind: 'chat',
      key: 'chat:shelved',
      folderPath: FOLDER,
      sessionId: 'shelved',
      title: 'Archived but open'
    }
    const retained: OpenChatItem = {
      kind: 'chat',
      key: 'chat:retained',
      folderPath: FOLDER,
      sessionId: 'retained',
      title: 'Open chat'
    }
    const pinnedOpen: OpenChatItem = {
      kind: 'chat',
      key: 'chat:pinned',
      folderPath: FOLDER,
      sessionId: 'pinned',
      title: 'Pinned chat'
    }
    const draft: OpenChatItem = {
      kind: 'chat',
      key: 'chat:draft',
      folderPath: FOLDER,
      sessionId: null,
      title: 'New Chat'
    }
    const work = indexSessionWork({
      activeChats: [
        ...projectActiveChats([
          makeActiveChat({ sessionId: 'retained' }, { running: true }),
          makeActiveChat({ sessionId: 'pinned' }, { pendingQuestions: 1 }),
          makeActiveChat({ sessionId: 'other' })
        ]).values()
      ],
      activeTerminals: [
        makeActiveTerminal(),
        makeActiveTerminal({ runId: 'task', kind: { type: 'task', taskId: 'b' } })
      ],
      openItems: [retained, pinnedOpen, draft, shelved]
    }).forFolder(FOLDER)
    const indexed = [
      makeIndexed({ sessionId: 'retained' }),
      makeIndexed({ sessionId: 'pinned', pinned: true }),
      makeIndexed({ sessionId: 'other' }),
      makeIndexed({ sessionId: 'history' }),
      makeIndexed({ sessionId: 'shelved', archived: true }),
      makeIndexed({ sessionId: 'gone', archived: true })
    ]
    const items = buildSessionItems({ folderPath: FOLDER, ...work, indexed })
    const { live, past } = projectSessionBands(items, [], work.openItems)

    // Working chat first, then draft, then idle open chats, then running terminals. Pinned is in neither band;
    // an archived chat is listed only while open.
    assert.deepEqual(
      live.map(({ key }) => key),
      [
        'chat:retained',
        'chat:draft',
        chatHostKey(FOLDER, 'other'),
        'chat:shelved',
        terminalItemKey(FOLDER, 'run-shell'),
        terminalItemKey(FOLDER, 'task')
      ]
    )
    assert.deepEqual(past.map(sessionIdOf), ['history'])
    assert.deepEqual(projectLiveCounts(live, true), {
      chats: 4,
      terminals: 2,
      tone: 'working'
    })
    assert.equal(
      matchesSessionItem(
        items.find((item) => sessionIdOf(item) === 'pinned')!,
        parseSessionQuery('is:pinned'),
        NOW
      ),
      true
    )
    assert.equal(
      matchesSessionItem(
        items.find((item) => sessionIdOf(item) === 'history')!,
        parseSessionQuery('is:pinned'),
        NOW
      ),
      false
    )
    // An unreachable host's last list is not live.
    assert.deepEqual(projectLiveCounts(live, false), { chats: 0, terminals: 0, tone: 'idle' })
  })

  test('idle labels reflect the presentation clock without rebuilding history', () => {
    const sessionId = 'idle'
    const item: OpenChatItem = { kind: 'chat', key: 'chat:idle', folderPath: FOLDER, sessionId, title: 'Idle chat' }
    const indexed = makeIndexed({ sessionId })
    const [history] = build([], [], [indexed], [item])
    assert.equal(statusOrIdle(history, NOW).label, formatRowTime(indexed.updatedAt, NOW))
    assert.equal(statusOrIdle(history, Date.parse(isoAt(1, 9))).label, 'Yesterday')
    assert.equal(history.activeStatus, null)
    assert.equal(matchesSessionItem(history, parseSessionQuery('is:open'), NOW), true)
  })
})

describe('navigator history', () => {
  test('query and alternate sort observe collapsed projects; clearing returns to the tree population', () => {
    const collapsed = 'axome://peer/repo/other-project'
    const retainedOnly = '/repo/not-saved'
    const liveOnly = 'axome://peer/repo/live-only'
    const projection = createSessionItemProjection()
    const work = indexSessionWork({
      activeChats: [],
      activeTerminals: [makeActiveTerminal({ folderPath: `${liveOnly}/` })],
      openItems: [
        { kind: 'chat', key: 'chat:only-draft', folderPath: retainedOnly, sessionId: null, title: 'Retained draft' }
      ]
    })
    const indexes = new Map([
      [FOLDER, [makeIndexed({ sessionId: 'newer' })]],
      [
        collapsed,
        [
          makeIndexed({ sessionId: 'known', title: 'Exact known title', updatedAt: isoAt(-2, 9) }),
          makeIndexed({ sessionId: 'archived', title: 'Exact known title', archived: true })
        ]
      ]
    ])
    const navigate = (query: string, sort: SessionSort = DEFAULT_SESSION_SORT) => {
      const flat = isFlatSessionView(query, sort)
      const { observed, searchable } = sessionHistoryFolders({
        projects: [FOLDER, collapsed, `${collapsed}/`],
        liveFolders: work.liveFolders,
        openFolders: work.openFolders,
        expanded: (folder) => folder === FOLDER,
        flat
      })
      const parsed = parseSessionQuery(query)
      const rows = flat
        ? [...searchable].flatMap((folder) =>
            projection.get(
              folder,
              work.forFolder(folder),
              observed.has(folder) ? (indexes.get(folder) ?? EMPTY_INDEX) : EMPTY_INDEX
            )
          )
        : []
      return {
        observed: [...observed],
        results: sortSessionItems(
          rows.filter((item) => matchesSessionItem(item, parsed, NOW)),
          sort
        )
      }
    }

    assert.deepEqual(navigate('').observed, [retainedOnly, FOLDER])
    const known = navigate('Exact known title project:other-proj')
    assert.deepEqual(known.observed, [retainedOnly, FOLDER, collapsed, liveOnly])
    assert.deepEqual(known.results.map(sessionIdOf), ['known'])
    assert.deepEqual(navigate('is:archived Exact known title').results.map(sessionIdOf), ['archived'])
    assert.deepEqual(navigate('', 'updated:asc').results.map(sessionIdOf), ['known', 'newer', null])
    assert.deepEqual(navigate('   ').observed, [retainedOnly, FOLDER])
  })

  test('one changed folder index rebuilds exactly one history projection', () => {
    const paths = [FOLDER, 'axome://peer/repo/axome', 'axome://other/repo/axome']
    const work = indexSessionWork({ activeChats: [], activeTerminals: [], openItems: [] })
    const projection = createSessionItemProjection()
    const indexes = paths.map(() => [makeIndexed({ sessionId: 'same' })])
    const rows = () => paths.map((folder, i) => projection.get(folder, work.forFolder(folder), indexes[i]))
    const before = rows()
    indexes[1] = [makeIndexed({ sessionId: 'same', title: 'New title' })]
    const after = rows()
    assert.equal(after.filter((history, i) => history !== before[i]).length, 1)
    assert.equal(after[1][0].title, 'New title')
  })

  test('uncached, refreshing, failed, or offline history is not an empty result', () => {
    const empty = { sessions: [], refreshing: false, lastRefreshedAt: null, error: null, warning: null }
    const loaded = { snapshot: { ...empty, lastRefreshedAt: isoAt(0, 9) }, loading: false, error: null }
    assert.equal(sessionHistoryAvailability({ ...loaded, snapshot: null, loading: true }), 'pending')
    assert.equal(sessionHistoryAvailability({ ...loaded, snapshot: { ...empty, refreshing: true } }), 'pending')
    assert.equal(sessionHistoryAvailability({ ...loaded, snapshot: empty }), 'unavailable')
    assert.equal(sessionHistoryAvailability({ ...loaded, error: 'RPC failed' }), 'unavailable')
    assert.equal(
      sessionHistoryAvailability({ ...loaded, snapshot: { ...loaded.snapshot, warning: 'Some entries skipped' } }),
      'unavailable'
    )
    assert.equal(sessionHistoryAvailability(loaded, false), 'unavailable')
    assert.equal(sessionHistoryAvailability(loaded), 'ready')
  })
})

describe('query DSL, filtering, sorting, and highlights', () => {
  const sample = build(
    [
      makeActiveChat({ sessionId: 'a1', title: 'Chat keymap' }, { running: true }),
      makeActiveChat({ sessionId: 'a2', title: 'Release notes' }, { pendingQuestions: 1 })
    ],
    [],
    [
      makeIndexed({
        sessionId: 'a1',
        title: 'Chat keymap',
        lastMessage: { role: 'agent', text: 'One router for every chat keymap entry' },
        messageCount: 15,
        model: 'anthropic/claude-opus-5-5',
        updatedAt: isoAt(0, 17, 0)
      }),
      makeIndexed({
        sessionId: 'a2',
        title: 'Release notes',
        messageCount: 40,
        model: 'anthropic/claude-sonnet-4-5',
        updatedAt: isoAt(-2, 12, 0)
      }),
      makeIndexed({
        sessionId: 'c1',
        title: 'Vim bindings',
        lastMessage: { role: 'user', text: 'reuse the keymap spec' },
        messageCount: 6,
        model: 'anthropic/claude-sonnet-4-5',
        updatedAt: isoAt(-20, 9, 0)
      })
    ]
  )

  test('same-kind tokens OR together and cross-kind tokens AND together', () => {
    const q1 = parseSessionQuery('keymap kind:chat')
    assert.deepEqual(sample.filter((i) => matchesSessionItem(i, q1, NOW)).map(sessionIdOf), ['a1', 'c1'])

    const q2 = parseSessionQuery('is:active when:week')
    assert.deepEqual(sample.filter((i) => matchesSessionItem(i, q2, NOW)).map(sessionIdOf), ['a1', 'a2'])

    const q3 = parseSessionQuery('when:today')
    assert.deepEqual(sample.filter((i) => matchesSessionItem(i, q3, NOW)).map(sessionIdOf), ['a1'])

    const q4 = parseSessionQuery('model:claude-sonnet-4-5 keymap when:month')
    assert.deepEqual(sample.filter((i) => matchesSessionItem(i, q4, NOW)).map(sessionIdOf), ['c1'])
  })

  test('toggleToken replaces sibling prefix tokens when exclusivePrefix is set', () => {
    assert.equal(toggleToken('kind:chat when:today', 'when:week', 'when:'), 'kind:chat when:week')
    assert.equal(toggleToken('kind:chat when:week', 'when:week', 'when:'), 'kind:chat')
    assert.equal(toggleToken('keymap', 'when:month', 'when:'), 'keymap when:month')
  })

  test('sortSessionItems supports updated:desc, updated:asc, and messages:desc', () => {
    assert.deepEqual(sortSessionItems(sample, 'updated:desc').map(sessionIdOf), ['a1', 'a2', 'c1'])
    assert.deepEqual(sortSessionItems(sample, 'updated:asc').map(sessionIdOf), ['c1', 'a2', 'a1'])
    assert.deepEqual(sortSessionItems(sample, 'messages:desc').map(sessionIdOf), ['a2', 'a1', 'c1'])

    // Unindexed live terminals stay pinned ahead of dated indexed sessions in updated:desc.
    const withLiveShell = build(
      [],
      [makeActiveTerminal({ runId: 't-live-shell' })],
      [makeIndexed({ sessionId: 'a1', title: 'Chat keymap', updatedAt: isoAt(0, 17, 0) })]
    )
    assert.deepEqual(
      sortSessionItems(withLiveShell, 'updated:desc').map((i) => i.title),
      ['Terminal · zsh', 'Chat keymap']
    )
  })

  test('highlightSegments splits case-insensitively and merges overlapping ranges', () => {
    assert.deepEqual(highlightSegments('Chat Keymap router', ['keymap', 'key']), [
      { text: 'Chat ', match: false },
      { text: 'Keymap', match: true },
      { text: ' router', match: false }
    ])
  })

  test('archived sessions stay hidden by default and appear when is:archived is set', () => {
    const items = build(
      [],
      [],
      [
        makeIndexed({ sessionId: 'live-1', title: 'Visible keymap', archived: false }),
        makeIndexed({ sessionId: 'arch-1', title: 'Archived keymap', archived: true })
      ]
    )
    // Default search excludes archived items.
    const plain = parseSessionQuery('keymap')
    assert.deepEqual(items.filter((i) => matchesSessionItem(i, plain, NOW)).map(sessionIdOf), ['live-1'])

    // Explicit `is:archived` searches archived items.
    const archivedOnly = parseSessionQuery('is:archived keymap')
    assert.deepEqual(items.filter((i) => matchesSessionItem(i, archivedOnly, NOW)).map(sessionIdOf), ['arch-1'])
  })

  test('supports kind:chat, kind:terminal, and project:<name> operators', () => {
    const items = build(
      [makeActiveChat({ sessionId: 'c-live', title: 'Live chat' }, { running: true })],
      [makeActiveTerminal({ runId: 't-live' })],
      [makeIndexed({ sessionId: 'c-live', title: 'Live chat' })]
    )

    const chatOnly = parseSessionQuery('kind:chat')
    assert.deepEqual(
      items.filter((i) => matchesSessionItem(i, chatOnly, NOW)).map((i) => i.target.kind),
      ['chat']
    )

    const termOnly = parseSessionQuery('kind:terminal')
    assert.deepEqual(
      items.filter((i) => matchesSessionItem(i, termOnly, NOW)).map((i) => i.target.kind),
      ['terminal']
    )

    const byProject = parseSessionQuery('project:axome')
    assert.equal(matchesSessionItem(items[0], byProject, NOW), true)
    assert.equal(matchesSessionItem(items[0], parseSessionQuery('project:other'), NOW), false)
  })

  test('kind filters use the target while plain text still matches source labels and shell', () => {
    const folderPath = '/repo/demo'
    const items = buildSessionItems({
      folderPath,
      activeChats: [],
      activeTerminals: [
        makeActiveTerminal({ folderPath, runId: 'run-1' }),
        makeActiveTerminal({ folderPath, runId: 'run-2', kind: { type: 'task', taskId: 'build' } })
      ],
      openItems: [],
      indexed: [makeIndexed({ sessionId: 'c1' })]
    })
    const sourcesFor = (query: string) =>
      items.filter((item) => matchesSessionItem(item, parseSessionQuery(query), NOW)).map((item) => item.sourceLabel)

    assert.deepEqual(sourcesFor('kind:chat kind:terminal'), ['axo', 'Terminal', 'Task'])
    assert.deepEqual(sourcesFor('kind:terminal shell'), ['Terminal', 'Task'])
    assert.deepEqual(sourcesFor('axo'), ['axo'])
    assert.deepEqual(sourcesFor('shell'), ['Terminal', 'Task'])
    assert.deepEqual(sourcesFor('kind:chat shell'), [])
    assert.deepEqual(parseSessionQuery('agent:axo').texts, ['agent:axo'])
  })
})
