import test, { describe } from 'node:test'
import assert from 'node:assert/strict'
import type { ChatTab, SessionTab, ShellTab } from '$lib/features/workbench/model'
import type { ChatLiveSummary, IndexedSession } from '$lib/types/backend'
import { toggleToken } from '$lib/utils/queryTokens'
import { bucketTimelineItems, buildSessionItems, type SessionItem } from './items'
import { highlightSegments, matchesSessionItem, parseSessionQuery, sortSessionItems } from './query'

const FOLDER = '/repo/axome'
// 2026-11-27 18:00:00 local time
const NOW = new Date(2026, 10, 27, 18, 0, 0).getTime()

function isoAt(dayOffset: number, hour: number, minute = 0): string {
  return new Date(2026, 10, 27 + dayOffset, hour, minute, 0).toISOString()
}

function makeIndexed(overrides: Partial<IndexedSession> & Pick<IndexedSession, 'sessionId'>): IndexedSession {
  return {
    source: { kind: 'axo' },
    title: 'Session',
    lastMessage: null,
    messageCount: 10,
    updatedAt: isoAt(0, 14, 0),
    model: 'anthropic/claude-opus-5-5',
    gitBranch: 'main',
    ...overrides
  }
}

function makeChatTab(overrides: Partial<ChatTab> = {}): ChatTab {
  return {
    kind: 'chat',
    id: 'tab-chat-1',
    folderPath: FOLDER,
    title: 'New Chat',
    sessionId: null,
    status: 'idle',
    unreadAt: null,
    locked: false,
    ...overrides
  }
}

function makeCliTab(overrides: Partial<SessionTab> = {}): SessionTab {
  return {
    kind: 'session',
    id: 'tab-cli-1',
    folderPath: FOLDER,
    title: 'Claude Code',
    harnessId: 'claude_code',
    preset: null,
    runId: 'run-1',
    sessionId: null,
    status: 'running',
    locked: false,
    ...overrides
  }
}

function makeShellTab(overrides: Partial<ShellTab> = {}): ShellTab {
  return {
    kind: 'shell',
    id: 'tab-shell-1',
    folderPath: FOLDER,
    title: 'zsh',
    preset: null,
    runId: 'run-shell',
    status: 'running',
    locked: false,
    ...overrides
  }
}

function build(
  tabs: ReadonlyArray<ChatTab | SessionTab | ShellTab>,
  indexed: ReadonlyArray<IndexedSession>,
  summaries: Record<string, ChatLiveSummary> = {},
  activeTabId: string | null = null
): SessionItem[] {
  return buildSessionItems({
    folderPath: FOLDER,
    tabs,
    activeTabId,
    indexed,
    getLiveSummary: (id) => summaries[id],
    resolveBrand: (id) => ({
      label: id === 'claude_code' ? 'Claude Code' : id === 'codex' ? 'Codex' : id,
      icon: null
    }),
    nowMs: NOW
  })
}

describe('buildSessionItems & bucketTimelineItems', () => {
  test('deduplicates open tabs with indexed sessions and separates Active from chronological buckets', () => {
    const items = build(
      [
        makeChatTab({ id: 't-work', sessionId: 's-work', title: 'Chat keymap', status: 'running' }),
        makeChatTab({ id: 't-wait', sessionId: 's-wait', title: 'Pause menu crash', status: 'waiting' }),
        makeChatTab({
          id: 't-unread',
          sessionId: 's-unread',
          title: 'Release notes',
          status: 'idle',
          unreadAt: NOW - 4 * 60_000
        }),
        makeChatTab({ id: 't-open-idle', sessionId: 's-today', title: 'Persona work', status: 'idle' }),
        makeChatTab({ id: 't-blank', sessionId: null, title: 'New Chat', status: 'dormant' }),
        makeChatTab({
          id: 't-attached-new',
          sessionId: 's-new-unindexed',
          title: 'New Chat (attached)',
          status: 'idle'
        }),
        makeCliTab({ id: 't-cli-live', sessionId: 'c-live', title: 'Flaky e2e', status: 'running' }),
        makeShellTab({ id: 't-shell-live', title: 'zsh', status: 'running' }),
        makeShellTab({ id: 't-shell-exited', title: 'fish', status: 'exited' })
      ],
      [
        makeIndexed({ sessionId: 's-work', title: 'Chat keymap', updatedAt: isoAt(0, 17, 30) }),
        makeIndexed({ sessionId: 's-wait', title: 'Pause menu crash', updatedAt: isoAt(0, 17, 0) }),
        makeIndexed({ sessionId: 's-unread', title: 'Release notes', updatedAt: isoAt(0, 17, 50) }),
        makeIndexed({ sessionId: 's-today', title: 'Persona work', updatedAt: isoAt(0, 14, 20) }),
        makeIndexed({
          sessionId: 'c-today',
          source: { kind: 'harness', harnessId: 'claude_code', presets: [null, 'yolo'] },
          title: 'Port settings dialog',
          updatedAt: isoAt(0, 12, 40)
        }),
        makeIndexed({ sessionId: 's-yest', title: 'Session index refresh', updatedAt: isoAt(-1, 18, 30) }),
        makeIndexed({
          sessionId: 'c-week',
          source: { kind: 'harness', harnessId: 'codex', presets: [null] },
          title: 'Refactor index',
          updatedAt: isoAt(-3, 10, 0)
        }),
        makeIndexed({ sessionId: 's-old', title: 'Ancient work', updatedAt: isoAt(-12, 9, 0) })
      ],
      {
        's-work': {
          sessionId: 's-work',
          running: true,
          pendingQuestions: 0,
          pendingReviews: 0,
          activeCommands: 1,
          activeChildren: 0
        },
        's-wait': {
          sessionId: 's-wait',
          running: false,
          pendingQuestions: 1,
          pendingReviews: 0,
          activeCommands: 0,
          activeChildren: 0
        }
      },
      't-work'
    )

    // Exited shell is dropped; open indexed sessions are not duplicated.
    assert.equal(
      items.find((i) => i.title === 'fish'),
      undefined
    )
    assert.equal(items.filter((i) => i.sessionId === 's-today').length, 1)

    const buckets = bucketTimelineItems(items, NOW)

    // Active holds live work before unread.
    assert.deepEqual(
      buckets.active.map((i) => i.title),
      ['Chat keymap', 'Pause menu crash', 'Flaky e2e', 'zsh', 'Release notes']
    )
    assert.deepEqual(buckets.active[0].activeStatus, {
      tone: 'working',
      label: 'Working',
      detail: '1 background job'
    })
    assert.deepEqual(buckets.active[1].activeStatus, {
      tone: 'waiting',
      label: 'Needs you',
      detail: 'a question is waiting'
    })
    assert.deepEqual(buckets.active[4].activeStatus, {
      tone: 'unread',
      label: 'Done',
      detail: 'unread · 4m ago'
    })

    // Today puts unindexed open chats (blank and attached) first, then interleaves axo + CLI newest-first.
    assert.deepEqual(
      buckets.today.map((i) => i.title),
      ['New Chat', 'New Chat (attached)', 'Persona work', 'Port settings dialog']
    )
    assert.equal(buckets.today[2].isOpen, true)
    assert.deepEqual(
      buckets.yesterday.map((i) => i.title),
      ['Session index refresh']
    )
    assert.deepEqual(
      buckets.thisWeek.map((i) => i.title),
      ['Refactor index']
    )
    assert.deepEqual(
      buckets.older.map((i) => i.title),
      ['Ancient work']
    )
  })

  test('distinguishes review vs question waiting summaries', () => {
    const [reviewItem] = build([], [makeIndexed({ sessionId: 's-rev', title: 'Plan review' })], {
      's-rev': {
        sessionId: 's-rev',
        running: false,
        pendingQuestions: 0,
        pendingReviews: 1,
        activeCommands: 0,
        activeChildren: 0
      }
    })
    assert.equal(reviewItem.isActive, true)
    assert.deepEqual(reviewItem.activeStatus, {
      tone: 'waiting',
      label: 'Needs you',
      detail: 'a review is waiting'
    })
  })
})

describe('query DSL, filtering, sorting, and highlights', () => {
  const sample = build(
    [
      makeChatTab({ id: 't1', sessionId: 'a1', title: 'Chat keymap', status: 'running' }),
      makeChatTab({ id: 't2', sessionId: 'a2', title: 'Release notes', status: 'idle', unreadAt: NOW - 60_000 })
    ],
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
        source: { kind: 'harness', harnessId: 'claude_code', presets: [null] },
        title: 'Vim bindings',
        lastMessage: { role: 'user', text: 'reuse the keymap spec' },
        messageCount: 6,
        model: 'anthropic/claude-sonnet-4-5',
        updatedAt: isoAt(-20, 9, 0)
      })
    ]
  )

  test('same-kind tokens OR together and cross-kind tokens AND together', () => {
    const q1 = parseSessionQuery('keymap agent:axo')
    assert.deepEqual(
      sample.filter((i) => matchesSessionItem(i, q1, NOW)).map((i) => i.sessionId),
      ['a1']
    )

    const q2 = parseSessionQuery('is:active is:unread when:week')
    assert.deepEqual(
      sample.filter((i) => matchesSessionItem(i, q2, NOW)).map((i) => i.sessionId),
      ['a1', 'a2']
    )

    const q3 = parseSessionQuery('when:today')
    assert.deepEqual(
      sample.filter((i) => matchesSessionItem(i, q3, NOW)).map((i) => i.sessionId),
      ['a1']
    )

    const q4 = parseSessionQuery('model:claude-sonnet-4-5 agent:claude_code when:month')
    assert.deepEqual(
      sample.filter((i) => matchesSessionItem(i, q4, NOW)).map((i) => i.sessionId),
      ['c1']
    )
  })

  test('toggleToken replaces sibling prefix tokens when exclusivePrefix is set', () => {
    assert.equal(toggleToken('agent:axo when:today', 'when:week', 'when:'), 'agent:axo when:week')
    assert.equal(toggleToken('agent:axo when:week', 'when:week', 'when:'), 'agent:axo')
    assert.equal(toggleToken('keymap', 'when:month', 'when:'), 'keymap when:month')
  })

  test('sortSessionItems supports updated:desc, updated:asc, and messages:desc', () => {
    assert.deepEqual(
      sortSessionItems(sample, 'updated:desc').map((i) => i.sessionId),
      ['a1', 'a2', 'c1']
    )
    assert.deepEqual(
      sortSessionItems(sample, 'updated:asc').map((i) => i.sessionId),
      ['c1', 'a2', 'a1']
    )
    assert.deepEqual(
      sortSessionItems(sample, 'messages:desc').map((i) => i.sessionId),
      ['a2', 'a1', 'c1']
    )

    // Unindexed live tabs stay pinned ahead of dated indexed sessions in updated:desc.
    const withLiveShell = build(
      [makeShellTab({ id: 't-live-shell', title: 'zsh', status: 'running' })],
      [makeIndexed({ sessionId: 'a1', title: 'Chat keymap', updatedAt: isoAt(0, 17, 0) })]
    )
    assert.deepEqual(
      sortSessionItems(withLiveShell, 'updated:desc').map((i) => i.title),
      ['zsh', 'Chat keymap']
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
      [
        makeIndexed({ sessionId: 'live-1', title: 'Visible keymap', archived: false }),
        makeIndexed({ sessionId: 'arch-1', title: 'Archived keymap', archived: true })
      ]
    )
    const buckets = bucketTimelineItems(items, NOW)
    assert.deepEqual(
      buckets.today.map((i) => i.sessionId),
      ['live-1']
    )

    // Default search excludes archived items.
    const plain = parseSessionQuery('keymap')
    assert.deepEqual(
      items.filter((i) => matchesSessionItem(i, plain, NOW)).map((i) => i.sessionId),
      ['live-1']
    )

    // Explicit `is:archived` searches archived items.
    const archivedOnly = parseSessionQuery('is:archived keymap')
    assert.deepEqual(
      items.filter((i) => matchesSessionItem(i, archivedOnly, NOW)).map((i) => i.sessionId),
      ['arch-1']
    )
  })
})
