import test from 'node:test'
import assert from 'node:assert/strict'
import type { ChatEntry, ChatEntryBody, ChatLive, ChatSetup } from '$lib/types/backend'
import {
  compactionTokensAfter,
  pendingSetup,
  transcriptTurns,
  turnDurationMs,
  turnEndNotice,
  turnSetup,
  type FinishedTurns
} from './turns'

const setup: ChatSetup = {
  agent: null,
  mode: null,
  model: null,
  thinking: 'off',
  serviceTier: 'standard',
  appliedServiceTier: 'standard'
}
const live: ChatLive = {
  title: null,
  icon: null,
  running: false,
  maintenance: null,
  selected: setup,
  effective: setup,
  tools: [],
  nestedCalls: [],
  queue: [],
  questions: [],
  artifactApprovals: [],
  retry: null,
  autoPaused: false,
  filesRevision: 0,
  jobs: [],
  stats: {
    contextTokens: 0,
    contextWindow: 0,
    contextTrigger: null,
    contextReserve: null,
    usage: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, totalTokens: 0, cost: 0, costBilled: false },
    tree: null
  },
  reviews: [],
  availableModels: [],
  availableThinking: []
}
function entry(id: string, body: ChatEntryBody): ChatEntry {
  return { id, timestamp: '2026-01-01T00:00:00Z', body }
}
const user = entry('user:1', {
  kind: 'user',
  parts: [{ type: 'text', text: 'Do the work' }],
  anchor: null,
  siblings: ['user:1'],
  from: null,
  keywords: []
})
const thought = { type: 'thinking', text: 'Thinking', redacted: false } as const
const message = entry('answer', {
  kind: 'assistant',
  failure: null,
  blocks: [{ type: 'text', text: 'Done' }],
  model: 'test/model',
  serviceTier: 'standard',
  thinking: null,
  usage: { input: 1, output: 2, cacheRead: 0, cacheWrite: 0, totalTokens: 3, cost: 0.01, costBilled: false },
  stopReason: 'stop',
  error: null,
  durationMs: 10,
  setup: null
})
const work = entry('work', {
  kind: 'assistant',
  failure: null,
  blocks: [
    thought,
    { type: 'text', text: 'Working' },
    { type: 'toolCall', id: 'call', name: 'read', arguments: { path: 'file' }, partial: false }
  ],
  model: 'test/model',
  serviceTier: 'fast',
  thinking: 'high',
  usage: { input: 1, output: 2, cacheRead: 0, cacheWrite: 0, totalTokens: 3, cost: 0.01, costBilled: false },
  stopReason: 'toolUse',
  error: null,
  durationMs: 10,
  setup: null
})
const result = entry('result', {
  kind: 'toolResult',
  callId: 'call',
  toolName: 'read',
  content: [{ type: 'text', text: 'File content' }],
  details: null,
  isError: false,
  deliverables: [],
  durationMs: 1
})
const end = entry('end', { kind: 'runEnd', outcome: 'done', reason: null })

test('finished turns stay stable across deltas but follow late results and post-run maintenance', () => {
  const finished: FinishedTurns = new WeakMap()
  const entries = [user, work, end]
  const project = () => transcriptTurns(entries, null, live, finished)[0]
  const pending = project()
  entries.push(result)
  const settled = project()
  assert.notEqual(settled, pending)
  assert.equal(project(), settled)
  const [prior] = transcriptTurns(entries, [{ type: 'text', text: 'next' }], { ...live, running: true }, finished)
  assert.equal(prior, settled)
  entries.push(entry('move', { kind: 'contextMoved', blocks: 2 }))
  const extended = project()
  assert.notEqual(extended, settled)
  assert.deepEqual(extended, transcriptTurns(entries, null, live)[0])
  assert.equal(project(), extended)
})

test('steps retain final text in order and pair tool results', () => {
  const [turn] = transcriptTurns(
    [
      user,
      work,
      result,
      message,
      entry('compact', { kind: 'compaction', summary: 'Summary', tokensBefore: 10, reason: 'backendSwitch' }),
      entry('switch', {
        kind: 'backendChange',
        from: { kind: 'native' },
        to: { kind: 'driver', driver: 'claude' },
        seeded: true
      }),
      end
    ],
    null,
    live
  )
  assert.equal(turn.user, user)
  assert.deepEqual(
    turn.steps.map((step) => step.kind),
    ['thinking', 'text', 'tool', 'text', 'compaction', 'backendChange']
  )
  const call = turn.steps[2]
  assert.equal(call.kind === 'tool' && call.result, result.body)
  assert.equal(turn.end, end.body)
})

test('only the last turn runs and streaming and live output belong to it', () => {
  const turns = transcriptTurns(
    [user, message, end, entry('user:2', user.body), work],
    [{ type: 'text', text: 'Continuing' }],
    {
      ...live,
      running: true,
      tools: [
        { callId: 'call', name: 'read', arguments: {}, output: [{ type: 'text', text: 'Partial' }], details: null }
      ]
    }
  )
  assert.equal(turns[0].running, false)
  assert.equal(turns[1].running, true)
  assert.deepEqual(turns[1].steps.at(-1), {
    id: 'user:2:1:0',
    kind: 'text',
    text: 'Continuing',
    entryId: null,
    timestamp: null
  })
  const call = turns[1].steps[2]
  assert.equal(call.kind, 'tool')
  if (call.kind !== 'tool') throw new Error('Expected tool step')
  assert.equal(call.status, 'running')
  assert.deepEqual(call.output, [{ type: 'text', text: 'Partial' }])
})

test('failed tool results stay paired with their calls', () => {
  const [turn] = transcriptTurns(
    [
      user,
      work,
      entry('error', { ...(result.body as Extract<ChatEntryBody, { kind: 'toolResult' }>), isError: true }),
      end
    ],
    null,
    live
  )
  assert.deepEqual(
    turn.steps.map((step) => step.kind),
    ['thinking', 'text', 'tool']
  )
  const call = turn.steps[2]
  assert.equal(call.kind === 'tool' && call.status, 'error')
})

test('leading content has no fabricated user and leading selections are dropped', () => {
  const turns = transcriptTurns(
    [
      entry('model', { kind: 'modelChange', model: 'test/model' }),
      entry('thinking', { kind: 'thinkingChange', thinking: 'high', serviceTier: null }),
      entry('tier', { kind: 'serviceTierChange', serviceTier: 'fast' }),
      entry('agent', { kind: 'agentChange', agent: 'reviewer' }),
      entry('mode', { kind: 'modeChange', mode: 'plan', accepted: null }),
      message,
      user,
      work
    ],
    null,
    live
  )
  assert.equal(turns.length, 2)
  assert.equal(turns[0].user, null)
  assert.equal(turns[0].id, 'turn:0')
  assert.deepEqual(
    turns[0].steps.map((step) => step.kind),
    ['text']
  )
  assert.equal(turns[0].startedAt, message.timestamp)
  assert.equal(turns[1].id, user.id)
  const setupOnly = [
    entry('agent', { kind: 'agentChange', agent: 'reviewer' }),
    entry('mode', { kind: 'modeChange', mode: 'plan', accepted: null })
  ]
  assert.deepEqual(transcriptTurns(setupOnly, null, live), [])
})

test('setup changes are not transcript steps', () => {
  const thinking = (id: string, level: 'low' | 'medium' | 'high') =>
    entry(id, { kind: 'thinkingChange', thinking: level, serviceTier: null })
  const turns = transcriptTurns(
    [
      thinking('t0', 'low'),
      user,
      message,
      thinking('t1', 'medium'),
      entry('a1', { kind: 'agentChange', agent: 'reviewer' }),
      { ...user, id: 'u2' },
      entry('m1', { kind: 'modeChange', mode: 'plan', accepted: null }),
      thinking('t4', 'high'),
      { ...user, id: 'u3' }
    ],
    null,
    live
  )
  assert.deepEqual(
    turns.map((turn) => turn.steps.map((step) => step.kind)),
    [['text'], [], []]
  )
})

test('assistant effort and tier stay as recorded, independent of mid-turn or live selections', () => {
  const [turn] = transcriptTurns(
    [
      user,
      entry('off', { kind: 'thinkingChange', thinking: 'off', serviceTier: null }),
      work,
      entry('high', { kind: 'thinkingChange', thinking: 'high', serviceTier: 'flex' }),
      message,
      entry('next', { kind: 'serviceTierChange', serviceTier: 'ultrafast' })
    ],
    null,
    { ...live, selected: { ...setup, thinking: 'medium', serviceTier: 'ultrafast' } }
  )
  assert.deepEqual(
    turn.assistants.map(({ body }) => [body.thinking, body.serviceTier]),
    [
      ['high', 'fast'],
      [null, 'standard']
    ]
  )
})

test('each turn records the personas its requests ran under and the footer marks changes', () => {
  const turns = transcriptTurns(
    [
      entry('a1', { kind: 'agentChange', agent: 'reviewer' }),
      user,
      message,
      end,
      entry('a2', { kind: 'agentChange', agent: null }),
      { ...user, id: 'u2' },
      message
    ],
    null,
    live
  )
  assert.deepEqual(turns[0].personas, ['reviewer'])
  assert.deepEqual(turns[1].personas, [null])
  assert.deepEqual(turnSetup(turns, 0).persona, { text: 'reviewer', changed: false })
  assert.deepEqual(turnSetup(turns, 1).persona, { text: 'Default', changed: true })
  assert.equal(turnSetup(turns, 1).mode, null)
  assert.equal(turnSetup(turns, 1).modelChanged, false)
})

test('a persona switch partway through a turn shows both in the footer', () => {
  const turns = transcriptTurns(
    [
      entry('a1', { kind: 'agentChange', agent: 'reviewer' }),
      user,
      work,
      result,
      entry('a2', { kind: 'agentChange', agent: null }),
      message
    ],
    null,
    live
  )
  assert.equal(turns[0].personas.length, 2)
  assert.equal(turnSetup(turns, 0).persona?.text, 'reviewer → Default')
})

test('assistant replies stamped with their setup override the journaled changes before them', () => {
  const stamped = entry('answer', { ...message.body, setup: { agent: 'x', mode: 'plan' } } as ChatEntryBody)
  const [turn] = transcriptTurns([entry('a1', { kind: 'agentChange', agent: 'reviewer' }), user, stamped], null, live)
  assert.deepEqual(turn.personas, ['x'])
  assert.deepEqual(turn.modes, ['plan'])
})

test('pendingSetup compares picks with the last reply when idle and with the running request mid-turn', () => {
  assert.deepEqual(pendingSetup(transcriptTurns([user], null, live), live), [])
  const recorded = entry('answer', {
    ...message.body,
    thinking: 'off',
    setup: { agent: 'reviewer', mode: null }
  } as ChatEntryBody)
  const turns = transcriptTurns([user, recorded], null, live)
  const used: ChatSetup = { ...setup, agent: 'reviewer', model: 'test/model' }
  const picked = (selected: Partial<ChatSetup>, effective: Partial<ChatSetup> = {}): ChatLive => ({
    ...live,
    selected: { ...used, ...selected },
    effective: { ...used, ...effective }
  })
  assert.deepEqual(pendingSetup(turns, picked({})), [])
  assert.deepEqual(pendingSetup(turns, picked({ agent: null })), [{ key: 'persona', from: 'reviewer', to: null }])
  assert.deepEqual(
    pendingSetup(
      turns,
      picked({ mode: 'plan', model: 'test/other', thinking: 'high', serviceTier: 'fast', appliedServiceTier: 'fast' })
    ),
    [
      { key: 'mode', from: null, to: 'plan' },
      { key: 'model', from: 'test/model', to: 'test/other' },
      { key: 'thinking', from: 'off', to: 'high' },
      { key: 'tier', from: 'standard', to: 'fast' }
    ]
  )
  // A tier the model cannot apply changes nothing a request would see.
  assert.deepEqual(pendingSetup(turns, picked({ serviceTier: 'fast' })), [])
  // Idle ignores `effective`: only the last reply counts.
  assert.deepEqual(pendingSetup(turns, picked({}, { mode: 'plan' })), [])

  // Mid-turn, the running request is the baseline and the last reply is ignored.
  const running = (state: ChatLive) => pendingSetup(transcriptTurns([user, recorded], null, state), state)
  assert.deepEqual(running({ ...picked({ agent: null }, { agent: null }), running: true }), [])
  assert.deepEqual(running({ ...picked({ mode: 'plan', thinking: 'high' }), running: true }), [
    { key: 'mode', from: null, to: 'plan' },
    { key: 'thinking', from: 'off', to: 'high' }
  ])

  const unrecorded = transcriptTurns([user, message], null, live)
  assert.deepEqual(pendingSetup(unrecorded, picked({ agent: null, thinking: 'high' }, {})), [])

  // Fast was chosen before the reply; the provider serving standard is not a pending change.
  const fast = entry('fast', { kind: 'serviceTierChange', serviceTier: 'fast' })
  const served = (serviceTier: 'standard' | 'fast') =>
    transcriptTurns([fast, user, entry('answer', { ...recorded.body, serviceTier } as ChatEntryBody)], null, live)
  const fastPick = { serviceTier: 'fast', appliedServiceTier: 'fast' } as const
  const standardPick = { serviceTier: 'standard', appliedServiceTier: 'standard' } as const
  assert.deepEqual(pendingSetup(served('standard'), picked(fastPick)), [])
  // Back to standard after a downgraded reply: the request would get what the reply got.
  assert.deepEqual(pendingSetup(served('standard'), picked(standardPick)), [])
  // Back to standard after a reply served fast: pending, and Cancel restores the Fast choice.
  assert.deepEqual(pendingSetup(served('fast'), picked(standardPick)), [{ key: 'tier', from: 'fast', to: 'standard' }])
})

test('replayed turns retain text without an invented run end', () => {
  const [turn] = transcriptTurns([user, message], null, live)
  assert.equal(turn.end, null)
  assert.deepEqual(
    turn.steps.map((step) => step.kind),
    ['text']
  )
  assert.deepEqual(transcriptTurns([], null, live), [])
})

test('duration uses entry timestamps when finished and the clock while running', () => {
  const startedAt = '2026-01-01T00:00:00Z'
  const endedAt = '2026-01-01T00:00:12Z'
  const [turn] = transcriptTurns(
    [
      { ...user, timestamp: startedAt },
      { ...message, timestamp: endedAt }
    ],
    null,
    live
  )
  assert.equal(turn.startedAt, startedAt)
  assert.equal(turn.endedAt, endedAt)
  assert.equal(turnDurationMs(turn, Date.parse(endedAt) + 5000), 12_000)
  assert.equal(turnDurationMs({ ...turn, running: true }, Date.parse(endedAt) + 5000), 17_000)
  assert.equal(turnDurationMs({ ...turn, startedAt: null }, Date.now()), null)
  assert.equal(turnDurationMs({ ...turn, endedAt: null }, Date.now()), null)
  const [userOnly] = transcriptTurns([user], null, live)
  assert.equal(userOnly.endedAt, null)
})

test('later config entries add no steps and maintenance joins the turn without extending its duration', () => {
  const endedAt = '2026-01-01T00:00:12Z'
  const [turn] = transcriptTurns(
    [
      user,
      { ...message, timestamp: endedAt },
      { ...end, timestamp: endedAt },
      { id: 'model', timestamp: '2026-01-01T01:00:00Z', body: { kind: 'modelChange', model: 'x/y' } },
      { id: 'tier', timestamp: '2026-01-01T01:00:01Z', body: { kind: 'serviceTierChange', serviceTier: 'fast' } },
      { id: 'agent', timestamp: '2026-01-01T01:00:02Z', body: { kind: 'agentChange', agent: 'reviewer' } },
      { id: 'mode', timestamp: '2026-01-01T01:00:03Z', body: { kind: 'modeChange', mode: 'plan', accepted: null } },
      {
        id: 'compact',
        timestamp: '2026-01-01T01:00:05Z',
        body: { kind: 'compaction', summary: 's', tokensBefore: 1, reason: 'threshold' }
      }
    ],
    null,
    live
  )
  assert.equal(turn.endedAt, endedAt)
  assert.equal(turnDurationMs(turn, Date.parse(endedAt) + 5000), 12_000)
  assert.deepEqual(
    turn.steps.map((step) => step.kind),
    ['text', 'compaction']
  )
})

test('compactionTokensAfter reads post-compaction assistant input tokens or falls back to live context for the latest checkpoint', () => {
  const afterMsg = entry('a-after', {
    kind: 'assistant',
    failure: null,
    blocks: [{ type: 'text', text: 'Continued' }],
    model: 'test/m',
    serviceTier: 'standard',
    thinking: null,
    usage: {
      input: 1200,
      output: 100,
      cacheRead: 38_800,
      cacheWrite: 0,
      totalTokens: 40_100,
      cost: 0,
      costBilled: false
    },
    stopReason: 'stop',
    error: null,
    durationMs: 10,
    setup: null
  })
  const compact1 = entry('c1', { kind: 'compaction', summary: 'First', tokensBefore: 196_000, reason: 'threshold' })
  const compact2 = entry('c2', { kind: 'compaction', summary: 'Second', tokensBefore: 180_000, reason: 'threshold' })
  const turns = transcriptTurns(
    [user, message, end, compact1, entry('u2', user.body), afterMsg, end, compact2],
    null,
    live
  )
  assert.equal(compactionTokensAfter(turns, 0, 'c1', 25_000), 40_000)
  assert.equal(compactionTokensAfter(turns, 1, 'c2', 25_000), 25_000)
  assert.equal(compactionTokensAfter(turns, 1, 'c2', 0), null)
})

test('call tool calls unwrap with explicit, running, then result name and args precedence', () => {
  const callEntry = entry('call-msg', {
    kind: 'assistant',
    failure: null,
    blocks: [
      { type: 'toolCall', id: 'c1', name: 'call', arguments: { tool: 'read', args: { path: 'a.ts' } }, partial: false },
      { type: 'toolCall', id: 'c2', name: 'call', arguments: {}, partial: false },
      { type: 'toolCall', id: 'c3', name: 'call', arguments: {}, partial: false },
      { type: 'toolCall', id: 'c4', name: 'read', arguments: { path: 'b.ts' }, partial: false }
    ],
    model: 'test/model',
    serviceTier: 'standard',
    thinking: null,
    usage: { input: 1, output: 1, cacheRead: 0, cacheWrite: 0, totalTokens: 2, cost: 0, costBilled: false },
    stopReason: 'toolUse',
    error: null,
    durationMs: 5,
    setup: null
  })
  const c3Result = entry('r3', {
    kind: 'toolResult',
    callId: 'c3',
    toolName: 'grep',
    content: [{ type: 'text', text: 'match' }],
    details: null,
    isError: false,
    deliverables: [],
    durationMs: 1
  })
  const [turn] = transcriptTurns([user, callEntry, c3Result], null, {
    ...live,
    running: true,
    tools: [{ callId: 'c2', name: 'bash', arguments: { command: 'ls' }, output: [], details: null }]
  })
  const steps = turn.steps.filter((s) => s.kind === 'tool')
  assert.equal(steps.length, 4)
  assert.equal(steps[0].name, 'read')
  assert.deepEqual(steps[0].arguments, { path: 'a.ts' })

  assert.equal(steps[1].name, 'bash')
  assert.deepEqual(steps[1].arguments, { command: 'ls' })

  assert.equal(steps[2].name, 'grep')
  assert.deepEqual(steps[2].arguments, {})

  assert.equal(steps[3].name, 'read')
  assert.deepEqual(steps[3].arguments, { path: 'b.ts' })
})

test('autonomous jobWake after runEnd opens a fresh userless turn with unique id and wake timestamp', () => {
  const wakeTime = '2026-01-01T00:05:00Z'
  const turns = transcriptTurns(
    [
      user,
      message,
      end,
      {
        id: 'wake-1',
        timestamp: wakeTime,
        body: { kind: 'notice', notice: { kind: 'jobWake', jobs: ['j1'], deliverables: [] } }
      },
      { ...message, id: 'wake-answer', timestamp: '2026-01-01T00:05:05Z' }
    ],
    null,
    live
  )
  assert.equal(turns.length, 2)
  assert.equal(turns[0].end, end.body)
  assert.equal(turns[1].user, null)
  assert.equal(turns[1].id, 'turn:1')
  assert.equal(turns[1].startedAt, wakeTime)
  assert.deepEqual(
    turns[1].steps.map((s) => s.kind),
    ['notice', 'text']
  )
})

test('incoming mail notice starts its own userless turn even mid-session with unique ids', () => {
  const mail1Time = '2026-01-01T00:01:00Z'
  const mail2Time = '2026-01-01T00:02:00Z'
  const turns = transcriptTurns(
    [
      user,
      work,
      {
        id: 'mail-1',
        timestamp: mail1Time,
        body: { kind: 'notice', notice: { kind: 'mail', sender: 'scout', text: 'Found it' } }
      },
      message,
      end,
      {
        id: 'mail-2',
        timestamp: mail2Time,
        body: { kind: 'notice', notice: { kind: 'mail', sender: 'reviewer', text: 'LGTM' } }
      }
    ],
    null,
    live
  )
  assert.equal(turns.length, 3)
  assert.equal(turns[0].id, user.id)
  assert.equal(turns[1].user, null)
  assert.equal(turns[1].id, 'turn:1')
  assert.equal(turns[1].startedAt, mail1Time)
  assert.deepEqual(
    turns[1].steps.map((s) => s.kind),
    ['notice', 'text']
  )
  assert.equal(turns[2].user, null)
  assert.equal(turns[2].id, 'turn:2')
  assert.equal(turns[2].startedAt, mail2Time)
  assert.deepEqual(
    turns[2].steps.map((s) => s.kind),
    ['notice']
  )
})

test('a tool call ends when its result entry was written', () => {
  const at = (item: ChatEntry, timestamp: string): ChatEntry => ({ ...item, timestamp })
  const [turn] = transcriptTurns(
    [at(user, '2026-01-01T00:00:00Z'), at(work, '2026-01-01T00:00:04Z'), at(result, '2026-01-01T00:00:06Z')],
    null,
    live
  )
  const call = turn.steps[2]
  assert.equal(call.timestamp, '2026-01-01T00:00:04Z')
  assert.equal(call.kind === 'tool' && call.endedAt, '2026-01-01T00:00:06Z')
})

test('turnEndNotice gives one line per ended turn', () => {
  const aborted = entry('aborted', {
    ...(message.body as Extract<ChatEntryBody, { kind: 'assistant' }>),
    stopReason: 'aborted'
  })
  const [stopped] = transcriptTurns(
    [user, aborted, entry('end', { kind: 'runEnd', outcome: 'aborted', reason: null })],
    null,
    live
  )
  assert.deepEqual(turnEndNotice(stopped), { kind: 'stopped' })
  const [failed] = transcriptTurns(
    [user, message, entry('end', { kind: 'runEnd', outcome: 'failed', reason: 'Provider refused' })],
    null,
    live
  )
  assert.deepEqual(turnEndNotice(failed), { kind: 'failed', text: 'Provider refused' })
  const [done] = transcriptTurns([user, message, end], null, live)
  assert.equal(turnEndNotice(done), null)
})

test('streaming partial tool call projects as writing until complete', () => {
  const [writingTurn] = transcriptTurns(
    [user],
    [{ type: 'toolCall', id: 'c1', name: 'codemode', arguments: { code: 'const a = 1;' }, partial: true }],
    { ...live, running: true }
  )
  const writing = writingTurn.steps[0]
  assert.equal(writing.kind, 'tool')
  if (writing.kind === 'tool') assert.equal(writing.status, 'writing')

  const [runningTurn] = transcriptTurns(
    [user],
    [{ type: 'toolCall', id: 'c1', name: 'codemode', arguments: { code: 'const a = 1;' }, partial: false }],
    { ...live, running: true }
  )
  const running = runningTurn.steps[0]
  assert.equal(running.kind, 'tool')
  if (running.kind === 'tool') assert.equal(running.status, 'running')
})

test('partial deferred call waits for args key before promoting tool name', () => {
  const [partial] = transcriptTurns(
    [user],
    [{ type: 'toolCall', id: 'c1', name: 'call', arguments: { tool: 'web_se' }, partial: true }],
    { ...live, running: true }
  )
  const step1 = partial.steps[0]
  assert.equal(step1.kind, 'tool')
  if (step1.kind === 'tool') assert.equal(step1.name, 'call')

  const [ready] = transcriptTurns(
    [user],
    [{ type: 'toolCall', id: 'c2', name: 'call', arguments: { tool: 'web_search', args: {} }, partial: true }],
    { ...live, running: true }
  )
  const step2 = ready.steps[0]
  assert.equal(step2.kind, 'tool')
  if (step2.kind === 'tool') assert.equal(step2.name, 'web_search')
})

test('a streamed message keeps its step IDs when it is committed', () => {
  const ids = (turns: ReturnType<typeof transcriptTurns>) => turns.at(-1)!.steps.map((step) => step.id)
  const running = { ...live, running: true }
  for (const before of [[user], [user, work], [user, message, end]]) {
    const streamed = transcriptTurns(before, message.body.kind === 'assistant' ? message.body.blocks : [], running)
    const committed = transcriptTurns([...before, message], null, running)
    assert.deepEqual(ids(streamed), ids(committed))
  }
})

test('steps entries align in-place with native parallel tool calls and keep out-of-band ACP plans chronological', () => {
  const parallel = entry('a1', {
    kind: 'assistant',
    failure: null,
    blocks: [
      {
        type: 'toolCall',
        id: 'step-call',
        name: 'steps',
        arguments: { steps: [{ title: 'Read config', status: 'in_progress' }] },
        partial: false
      },
      { type: 'toolCall', id: 'read-call', name: 'read', arguments: { path: 'Cargo.toml' }, partial: false }
    ],
    model: 'test/model',
    serviceTier: 'standard',
    thinking: null,
    usage: { input: 1, output: 1, cacheRead: 0, cacheWrite: 0, totalTokens: 2, cost: 0, costBilled: false },
    stopReason: 'toolUse',
    error: null,
    durationMs: 5,
    setup: null
  })
  const stepEntry = entry('s1', {
    kind: 'steps',
    callId: 'step-call',
    steps: [
      { title: 'Read config', status: 'inProgress' },
      { title: 'Apply patch', status: 'pending' }
    ]
  })
  const stepResult = entry('r-step', {
    kind: 'toolResult',
    callId: 'step-call',
    toolName: 'steps',
    content: [{ type: 'text', text: 'Updated 2 steps.' }],
    details: null,
    isError: false,
    deliverables: [],
    durationMs: 1
  })
  const readResult = entry('r-read', {
    kind: 'toolResult',
    callId: 'read-call',
    toolName: 'read',
    content: [{ type: 'text', text: 'ok' }],
    details: null,
    isError: false,
    deliverables: [],
    durationMs: 2
  })
  const acpPlan = entry('s2', {
    kind: 'steps',
    callId: null,
    steps: [
      { title: 'Read config', status: 'done' },
      { title: 'Apply patch', status: 'inProgress' }
    ]
  })
  const [turn] = transcriptTurns([user, parallel, stepEntry, stepResult, readResult, acpPlan, message, end], null, live)
  assert.deepEqual(
    turn.steps.map((step) => (step.kind === 'tool' ? `tool:${step.name}` : step.kind)),
    ['steps', 'tool:read', 'steps', 'text']
  )
  assert.equal(turn.steps[0].kind === 'steps' && turn.steps[0].callId, 'step-call')
  assert.equal(turn.steps[2].kind === 'steps' && turn.steps[2].callId, null)
  assert.equal(turn.steps[3].kind, 'text')
  assert.equal('inToolUse' in turn.steps[3], false)

  // Text emitted alongside tool calls stays plain text with no `inToolUse` flag.
  const [mixed] = transcriptTurns([user, work, result, message, end], null, live)
  assert.equal(mixed.steps[1].kind, 'text')
  assert.equal('inToolUse' in mixed.steps[1], false)
  assert.equal(mixed.steps[3].kind, 'text')
  assert.equal('inToolUse' in mixed.steps[3], false)

  // Prose emitted before `ask` or `yield` keeps normal text steps with no `inToolUse` demotion.
  const askTurn = entry('ask-msg', {
    kind: 'assistant',
    failure: null,
    blocks: [
      thought,
      { type: 'text', text: 'Which option?' },
      { type: 'toolCall', id: 'ask-call', name: 'ask', arguments: { prompt: 'Pick' }, partial: false }
    ],
    model: 'test/model',
    serviceTier: 'standard',
    thinking: null,
    usage: { input: 1, output: 2, cacheRead: 0, cacheWrite: 0, totalTokens: 3, cost: 0.01, costBilled: false },
    stopReason: 'toolUse',
    error: null,
    durationMs: 10,
    setup: null
  })
  const [asked] = transcriptTurns([user, askTurn, end], null, live)
  assert.deepEqual(
    asked.steps.map((step) => (step.kind === 'tool' ? `tool:${step.name}` : step.kind)),
    ['thinking', 'text', 'tool:ask']
  )
  assert.equal(asked.steps[1].kind === 'text' && asked.steps[1].text, 'Which option?')
  assert.equal('inToolUse' in asked.steps[1], false)

  const yieldTurn = entry('yield-msg', {
    kind: 'assistant',
    failure: null,
    blocks: [
      { type: 'text', text: 'Handing off.' },
      { type: 'toolCall', id: 'yield-call', name: 'yield', arguments: {}, partial: false }
    ],
    model: 'test/model',
    serviceTier: 'standard',
    thinking: null,
    usage: { input: 1, output: 2, cacheRead: 0, cacheWrite: 0, totalTokens: 3, cost: 0.01, costBilled: false },
    stopReason: 'toolUse',
    error: null,
    durationMs: 10,
    setup: null
  })
  const [yielded] = transcriptTurns([user, yieldTurn, end], null, live)
  assert.deepEqual(
    yielded.steps.map((step) => (step.kind === 'tool' ? `tool:${step.name}` : step.kind)),
    ['text', 'tool:yield']
  )
  assert.equal(yielded.steps[0].kind === 'text' && yielded.steps[0].text, 'Handing off.')
  assert.equal('inToolUse' in yielded.steps[0], false)

  // ACP+MCP ordering: Entry::Steps appended BEFORE its owning Assistant entry is aligned once, never duplicated.
  const [acpOrdered] = transcriptTurns([user, stepEntry, parallel, stepResult, readResult, message, end], null, live)
  assert.deepEqual(
    acpOrdered.steps.map((step) => (step.kind === 'tool' ? `tool:${step.name}` : step.kind)),
    ['steps', 'tool:read', 'text']
  )
  assert.equal(acpOrdered.steps[0].kind === 'steps' && acpOrdered.steps[0].callId, 'step-call')

  // Out-of-band Entry::Steps arriving after RunEnd does not spawn a phantom turn.
  const afterEnd = transcriptTurns([user, message, end, acpPlan], null, live)
  assert.equal(afterEnd.length, 1)

  // Streaming a hidden `steps` call alongside reply text emits only the plain text step.
  const [streamingStepsOnly] = transcriptTurns(
    [user],
    [
      { type: 'toolCall', id: 'step-call', name: 'steps', arguments: { steps: [] }, partial: false },
      { type: 'text', text: 'All done.' }
    ],
    live
  )
  assert.deepEqual(
    streamingStepsOnly.steps.map((step) => step.kind),
    ['text']
  )
  assert.equal('inToolUse' in streamingStepsOnly.steps[0], false)
})
