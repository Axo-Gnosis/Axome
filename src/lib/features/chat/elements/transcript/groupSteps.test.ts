import test from 'node:test'
import assert from 'node:assert/strict'
import type { ChatDeliverable, ChatNotice, ChatStepItem, ChatStepStatus } from '$lib/types/backend'
import { transcriptJobs } from '../../jobs'
import type { Step, ToolStep, Turn } from '../../turns'
import {
  bandHasEntry,
  groupSteps,
  REDACTED_THINKING,
  segmentSteps,
  turnSections,
  turnStepsSummary,
  workSectionFoldId,
  type BandStep,
  type TextStep,
  type ThoughtStep,
  type TranscriptSegment,
  type TranscriptStep,
  type WorkSegment
} from './groupSteps'
import { groupVerb, toolHeader } from '../tool/toolHeader'

const none = () => new Map()

function tool(id: string, name = 'read', entryId: string | null = id, details: unknown = null): ToolStep {
  return {
    id,
    entryId,
    timestamp: null,
    endedAt: null,
    kind: 'tool',
    callId: id,
    name,
    arguments: {},
    status: 'running',
    result: null,
    output: [],
    details
  }
}
function thinking(id: string, text: string, redacted = false, entryId: string | null = id): Step {
  return { id, entryId, timestamp: null, kind: 'thinking', text, redacted }
}
function thought(id: string, text: string, streaming = false, entryId: string | null = id): ThoughtStep {
  return { kind: 'thinking', id, entryId, text, streaming }
}
function work(
  id: string,
  steps: TranscriptStep[],
  title: string | null = null,
  stepStatus: ChatStepStatus | null = null,
  parallel = false,
  stepTitles?: string[],
  phaseKey?: string | null
): WorkSegment {
  const resolvedTitles =
    stepTitles ??
    (title === null || (title === 'Exploring' && stepStatus === null) ? [] : parallel ? title.split(' + ') : [title])
  const resolvedKey =
    phaseKey !== undefined
      ? phaseKey
      : resolvedTitles.length === 0
        ? null
        : id.startsWith('step:unstarted:')
          ? `unstarted:${resolvedTitles[0]}`
          : id.startsWith('step:')
            ? `settled:${resolvedTitles[0]}`
            : parallel
              ? `parallel:${resolvedTitles.join(' + ')}`
              : `step:${resolvedTitles[0]}`
  return {
    kind: 'work',
    id,
    title,
    stepTitles: resolvedTitles,
    phaseKey: resolvedKey,
    parallel,
    stepStatus,
    steps
  }
}
function plan(id: string, steps: ChatStepItem[], callId: string | null = null): Step {
  return { id, entryId: id, timestamp: null, kind: 'steps', callId, steps }
}
const times = { timestamp: null }
const boundaries: Step[] = [
  { id: 'text', entryId: 'text', ...times, kind: 'text', text: 'Between calls' },
  { id: 'notice', entryId: 'notice', ...times, kind: 'notice', notice: { kind: 'host', text: 'Notice' } }
]

test('only adjacent same-name tools and adjacent thinking merge, preserving boundaries and order', () => {
  assert.deepEqual(groupSteps([]), [])
  for (const boundary of [...boundaries, thinking('thought', 'Separate'), tool('write', 'write')]) {
    const calls = [tool('a'), tool('b'), tool('c'), tool('d')]
    const expected = boundary.kind === 'thinking' ? thought(boundary.id, boundary.text) : boundary
    assert.deepEqual(groupSteps([calls[0], calls[1], boundary, calls[2], calls[3]]), [
      { kind: 'toolGroup', id: 'a', calls: calls.slice(0, 2) },
      expected,
      { kind: 'toolGroup', id: 'c', calls: calls.slice(2) }
    ])
    const singleton = groupSteps([boundary])
    if (boundary.kind === 'thinking') assert.deepEqual(singleton, [expected])
    else assert.equal(singleton[0], boundary)
  }
  for (const boundary of [...boundaries, tool('read')]) {
    assert.deepEqual(
      groupSteps([
        thinking('a', 'First'),
        thinking('b', 'Second'),
        boundary,
        thinking('c', 'Third'),
        thinking('d', 'Fourth')
      ]),
      [thought('a', 'First\n\nSecond', false, 'b'), boundary, thought('c', 'Third\n\nFourth', false, 'd')]
    )
  }
  const read = tool('read')
  const write = tool('write', 'write')
  assert.deepEqual(groupSteps([read, write, read]), [read, write, read])
})

test('a record-bearing send remains a normal tool step instead of a receipt or job', () => {
  const details = {
    to: 'child',
    kind: 'steer',
    sessionId: 'child',
    files: [{ ledger: { path: '/repo/entry.md', sha256: 'hash', access: 'read' } }]
  }
  const send = tool('send', 'send', 'send', details)
  send.status = 'error'
  send.result = {
    kind: 'toolResult',
    toolName: 'send',
    callId: send.callId,
    isError: true,
    content: [],
    details,
    deliverables: [],
    durationMs: null
  }
  const grouped = groupSteps([send])
  assert.deepEqual(grouped, [send])
  assert.deepEqual(segmentSteps(grouped, none), [work('work:send', [send])])
})

test('all assistant text stays visible in chronological order and is never folded into work', () => {
  const intro: Step = {
    id: 'intro',
    entryId: 'intro',
    ...times,
    kind: 'text',
    text: 'Looking into it'
  }
  const mid: Step = {
    id: 'mid',
    entryId: 'mid',
    ...times,
    kind: 'text',
    text: 'Checking the next file'
  }
  const answer: Step = { id: 'answer', entryId: null, ...times, kind: 'text', text: 'Done' }
  const steps = groupSteps([
    intro,
    plan('p1', [{ title: 'Patch bridge', status: 'inProgress' }]),
    thinking('thought', 'Thinking'),
    tool('a'),
    mid,
    tool('b'),
    answer
  ])
  assert.deepEqual(segmentSteps(steps, none), [
    intro,
    work('work:thought', [thought('thought', 'Thinking'), tool('a')], 'Patch bridge', 'inProgress'),
    mid,
    work('work:b', [tool('b')], 'Patch bridge', 'inProgress'),
    answer
  ])
  assert.deepEqual(segmentSteps([], none), [])
  assert.deepEqual(segmentSteps([intro, answer], none), [intro, answer])
})

test('adjacent maintenance becomes one band between the work blocks around it', () => {
  const first = tool('a')
  const last = tool('b')
  const compaction: Step = {
    id: 'compaction',
    entryId: 'compaction',
    ...times,
    kind: 'compaction',
    summary: 'Summary',
    tokensBefore: 10,
    reason: 'threshold'
  }
  const moved: Step = { id: 'moved', entryId: 'moved', ...times, kind: 'contextMoved', blocks: 2 }
  assert.deepEqual(segmentSteps(groupSteps([first, compaction, moved, last]), none), [
    work('work:a', [first]),
    { kind: 'band', id: 'band:compaction', items: [compaction, moved] },
    work('work:b', [last])
  ])
})

test('canonical backend switch pairing avoids compaction theft and preserves timestamps and entry matching', () => {
  const first = tool('a')
  const last = tool('b')
  const seed: Step = {
    id: 'seed',
    entryId: 'seed',
    timestamp: '2026-12-24T00:00:01Z',
    kind: 'compaction',
    summary: 'Seeded context',
    tokensBefore: 0,
    reason: 'backendSwitch'
  }
  const change: Step = {
    id: 'switch',
    entryId: 'switch',
    timestamp: '2026-12-24T00:00:02Z',
    kind: 'backendChange',
    from: { kind: 'native' },
    to: { kind: 'driver', driver: 'claude' },
    seeded: true
  }
  const unseeded: Step = {
    id: 'switch-unseeded',
    entryId: 'switch-unseeded',
    timestamp: '2026-12-24T00:00:00Z',
    kind: 'backendChange',
    from: { kind: 'driver', driver: 'codex' },
    to: { kind: 'native' },
    seeded: false
  }
  const seedNoTime: Step = { ...seed, id: 'seed-notime', entryId: 'seed-notime', timestamp: null }

  const canonical = segmentSteps(groupSteps([first, seed, change, last]), none)
  const canonicalBand: BandStep = {
    kind: 'band',
    id: 'band:seed',
    items: [{ kind: 'backendSwitch', id: 'switch', timestamp: '2026-12-24T00:00:01Z', change, compaction: seed }]
  }
  assert.deepEqual(canonical, [work('work:a', [first]), canonicalBand, work('work:b', [last])])
  assert.equal(bandHasEntry(canonicalBand, 'switch'), true)
  assert.equal(bandHasEntry(canonicalBand, 'seed'), true)
  assert.equal(bandHasEntry(canonicalBand, 'other'), false)

  const fallbackTime = groupSteps([seedNoTime, change])
  assert.deepEqual(fallbackTime, [
    {
      kind: 'band',
      id: 'band:seed-notime',
      items: [
        { kind: 'backendSwitch', id: 'switch', timestamp: '2026-12-24T00:00:02Z', change, compaction: seedNoTime }
      ]
    }
  ])

  const backToBack = groupSteps([unseeded, seed, change])
  assert.deepEqual(backToBack, [
    {
      kind: 'band',
      id: 'band:switch-unseeded',
      items: [
        {
          kind: 'backendSwitch',
          id: 'switch-unseeded',
          timestamp: '2026-12-24T00:00:00Z',
          change: unseeded,
          compaction: null
        },
        { kind: 'backendSwitch', id: 'switch', timestamp: '2026-12-24T00:00:01Z', change, compaction: seed }
      ]
    }
  ])
  const backToBackBand = backToBack[0] as BandStep
  assert.equal(bandHasEntry(backToBackBand, 'switch-unseeded'), true)
  assert.equal(bandHasEntry(backToBackBand, 'switch'), true)
  assert.equal(bandHasEntry(backToBackBand, 'seed'), true)

  const standaloneCompaction = groupSteps([seed])
  assert.deepEqual(standaloneCompaction, [{ kind: 'band', id: 'band:seed', items: [seed] }])
  assert.equal(bandHasEntry(standaloneCompaction[0] as BandStep, 'seed'), true)
  assert.equal(bandHasEntry(standaloneCompaction[0] as BandStep, 'switch'), false)
})

test('text and notices stay visible at their original positions', () => {
  for (const boundary of boundaries) {
    const first = tool('a')
    const last = tool('b')
    assert.deepEqual(segmentSteps(groupSteps([first, boundary, last]), none), [
      work('work:a', [first]),
      boundary,
      work('work:b', [last])
    ])
  }
})

test('streaming growth keeps the first call group id and child identities', () => {
  const first = tool('saved:0')
  const second = tool('streaming:0', 'read', null)
  const third = tool('streaming:1', 'read', null)
  assert.equal(groupSteps([first])[0], first)
  for (const calls of [
    [first, second],
    [first, second, third]
  ]) {
    const [group] = groupSteps(calls)
    assert.equal(group.kind, 'toolGroup')
    if (group.kind !== 'toolGroup') throw new Error('Expected tool group')
    assert.equal(group.id, first.id)
    assert.deepEqual(group.calls, calls)
    assert.equal(group.calls[0], first)
    assert.equal(group.calls[1], second)
  }
})

test('merged thinking preserves visible text in order without exposing redacted text', () => {
  const steps = [
    thinking('first', 'Visible before'),
    thinking('hidden', 'SECRET', true, null),
    thinking('last', 'Visible after')
  ]
  const [merged] = groupSteps(steps)
  assert.deepEqual(merged, {
    kind: 'thinking',
    id: 'first',
    entryId: 'last',
    text: `Visible before\n\n${REDACTED_THINKING}\n\nVisible after`,
    streaming: true
  })
  assert.equal(JSON.stringify(merged).includes('SECRET'), false)
  assert.deepEqual(groupSteps([thinking('x', 'SECRET', true)]), [thought('x', REDACTED_THINKING)])
  assert.deepEqual(groupSteps([thinking('hidden', 'SECRET', true), thinking('visible', 'Visible')]), [
    thought('hidden', `${REDACTED_THINKING}\n\nVisible`, false, 'visible')
  ])
  assert.deepEqual(groupSteps([thinking('a', 'SECRET', true), thinking('b', 'SECRET', true)]), [
    thought('a', `${REDACTED_THINKING}\n\n${REDACTED_THINKING}`, false, 'b')
  ])
  assert.deepEqual(groupSteps([thinking('a', 'Growing', false, null), thinking('b', 'Saved')]), [
    thought('a', 'Growing\n\nSaved', true, 'b')
  ])
})

test('receipt tools never merge into toolGroup', () => {
  const spawnA = tool('s1', 'spawn')
  const spawnB = tool('s2', 'spawn')
  const waitCall = tool('w1', 'wait')
  const bgBash = tool('b1', 'bash', 'b1', { job: 'bg_1' })
  const fgBash = tool('b2', 'bash')

  const receipt = (call: ToolStep) => ({ kind: 'receipt', id: call.id, call })
  assert.deepEqual(groupSteps([spawnA, spawnB, waitCall, bgBash, fgBash]), [
    receipt(spawnA),
    receipt(spawnB),
    receipt(waitCall),
    receipt(bgBash),
    fgBash
  ])
  assert.deepEqual(groupSteps([fgBash, bgBash]), [fgBash, receipt(bgBash)])
})

function done(id: string, name: string, args: unknown, details: unknown, deliverables: ChatDeliverable[] = []) {
  const call = tool(id, name, id, details)
  call.arguments = args
  call.status = 'done'
  call.result = {
    kind: 'toolResult',
    callId: id,
    toolName: name,
    content: [],
    details,
    isError: false,
    deliverables,
    durationMs: 1
  }
  return call
}

test('only marked failed calls break groups and folds, including coordination receipts', () => {
  const details = { blocked: { origin: 'extension gate (scope abc123)' } }
  const reason = { type: 'text' as const, text: 'Tool execution was blocked' }
  const fail = (call: ToolStep) => {
    call.status = 'error'
    call.result!.isError = true
    call.result!.content = call.output = [reason]
    return call
  }
  const first = tool('first', 'bash')
  const stopped = fail(done('blocked-bash', 'bash', { command: 'printf hello' }, details))
  const ordinary = fail(done('ordinary', 'bash', {}, null))
  const successful = done('successful', 'bash', {}, details)
  const send = fail(done('blocked-send', 'send', { to: 'child' }, details))
  const grouped = groupSteps([first, stopped, ordinary, successful, send])
  const after = { kind: 'toolGroup' as const, id: ordinary.id, calls: [ordinary, successful] }
  assert.deepEqual(grouped, [first, stopped, after, send])
  assert.deepEqual(segmentSteps(grouped, none), [
    work('work:first', [first]),
    stopped,
    work('work:ordinary', [after]),
    send
  ])

  const header = toolHeader(stopped, '/repo')
  assert.equal(header.verb, 'Blocked')
  assert.equal(header.command, 'printf hello')
  assert.equal(header.status, null)
  assert.deepEqual(header.blocked, { extension: { id: 'gate', scoped: true }, reason: reason.text })
  assert.equal(toolHeader(ordinary, '/repo').blocked, null)
  assert.equal(toolHeader(successful, '/repo').blocked, null)
})

const text = (id: string): Step => ({ id, entryId: id, ...times, kind: 'text', text: id })
const notice = (id: string, value: ChatNotice): Step => ({ id, entryId: id, ...times, kind: 'notice', notice: value })
const child = (jobId: string, note: boolean): ChatDeliverable => ({
  kind: 'child',
  jobId,
  agent: null,
  team: null,
  note,
  partial: false,
  isError: false,
  text: note ? 'Note' : 'Result',
  value: null
})
function turnOf(steps: Step[]): Turn {
  return {
    id: 'turn:0',
    user: null,
    steps,
    assistants: [],
    end: null,
    running: false,
    startedAt: null,
    endedAt: null,
    personas: [],
    modes: [],
    tier: 'standard'
  }
}

test('bg_N jobs fold into command JobStep rows while agent receipts stay inside work segments', () => {
  const turn = turnOf([
    tool('read'),
    done('spawn', 'spawn', { task: 'Audit', agent: 'scout' }, { job: 'agent_7' }),
    text('intro'),
    done('send', 'send', { to: 'agent_7', message: 'Also' }, { to: 'agent_7', kind: 'followUp', sessionId: 's' }),
    done('wait', 'wait', {}, { reason: 'results', jobs: ['agent_7/1'] }, [child('agent_7', true)]),
    notice('wake2', { kind: 'jobWake', jobs: ['agent_7/2'], deliverables: [child('agent_7', true)] }),
    done('bash', 'bash', { command: 'make test' }, { job: 'bg_31' }),
    notice('wake4', {
      kind: 'jobWake',
      jobs: ['bg_31'],
      deliverables: [
        { kind: 'command', jobId: 'bg_31', command: 'make test', exit: { type: 'exited', code: 1 }, isError: true }
      ]
    }),
    done('kill', 'kill', { id: 'bg_30' }, { id: 'bg_30', stopping: true }),
    text('answer')
  ])
  const segments = segmentSteps(groupSteps(turn.steps), () => transcriptJobs([turn]))
  assert.deepEqual(
    segments.map((segment) => segment.kind),
    ['work', 'text', 'work', 'text']
  )
  const work0 = segments[0] as WorkSegment
  assert.deepEqual(
    work0.steps.map((step) => [step.id, step.kind]),
    [
      ['read', 'tool'],
      ['spawn', 'receipt']
    ]
  )

  assert.equal((segments[1] as TextStep).text, 'intro')
  const work1 = segments[2] as WorkSegment
  assert.deepEqual(
    work1.steps.map((step) =>
      step.kind === 'job' ? [step.id, step.events.map((event) => event.kind)] : [step.id, step.kind]
    ),
    [
      ['send', 'receipt'],
      ['wait', 'receipt'],
      ['job:work:send:bg_31', ['spawn', 'deliverable']],
      ['job:work:send:bg_30', ['kill']]
    ]
  )
})

test('mixed wait keeps receipt and attaches bg_1 deliverable inside work', () => {
  const cmdDeliverable: ChatDeliverable = {
    kind: 'command',
    jobId: 'bg_1',
    command: 'cargo check',
    exit: { type: 'exited', code: 0 },
    isError: false
  }
  const turn = turnOf([
    done('wait-mixed', 'wait', {}, { reason: 'results', jobs: ['agent_1/1', 'bg_1'] }, [
      child('agent_1', false),
      cmdDeliverable
    ])
  ])
  const segments = segmentSteps(groupSteps(turn.steps), () => transcriptJobs([turn]))
  assert.deepEqual(
    segments.map((segment) => segment.kind),
    ['work']
  )
  const workSeg = segments[0] as WorkSegment
  assert.deepEqual(
    workSeg.steps.map((step) => step.kind),
    ['receipt', 'job']
  )
  assert.equal(workSeg.steps[1].kind === 'job' ? workSeg.steps[1].job : null, 'bg_1')
  assert.deepEqual(workSeg.steps[1].kind === 'job' ? workSeg.steps[1].events : [], [
    { kind: 'deliverable', item: cmdDeliverable }
  ])
})

test('a yield receipt ends work, and a note to the parent stays a receipt row inside it', () => {
  const yieldCall = done('yield', 'yield', {}, null)
  const steps = groupSteps([tool('a'), yieldCall, tool('b', 'grep')])
  assert.deepEqual(
    segmentSteps(steps, none).map((segment) => segment.kind),
    ['work', 'receipt', 'work']
  )
  const note = done('note', 'send', { to: 'parent', message: 'Hi' }, { to: 'parent', kind: 'note', sessionId: 's' })
  const [segment] = segmentSteps(groupSteps([tool('c'), note]), none)
  assert.equal(segment.kind, 'work')
  if (segment.kind !== 'work') throw new Error('Expected work segment')
  assert.deepEqual(segment.steps[1], { kind: 'receipt', id: 'note', call: note })
})

test('structured Entry::Steps partitions work into titled phases, supports parallel phases, and resolves statuses from the final snapshot', () => {
  const pre = tool('pre', 'read')
  const c1 = tool('c1', 'read')
  const c2 = tool('c2', 'edit')
  const c3 = tool('c3', 'bash')
  const steps = groupSteps([
    pre,
    plan('p1', [
      { title: 'Inspect theme', status: 'inProgress' },
      { title: 'Edit files', status: 'pending' },
      { title: 'Run checks', status: 'pending' }
    ]),
    c1,
    plan('p2', [
      { title: 'Inspect theme', status: 'done' },
      { title: 'Edit files', status: 'inProgress' },
      { title: 'Run checks', status: 'inProgress' }
    ]),
    c2,
    plan('p3', [
      { title: 'Inspect theme', status: 'done' },
      { title: 'Edit files', status: 'done' },
      { title: 'Run checks', status: 'failed' }
    ]),
    c3
  ])
  const segments = segmentSteps(steps, none)
  assert.deepEqual(segments, [
    work('work:pre', [pre], 'Exploring', null, false),
    work('work:c1', [c1], 'Inspect theme', 'done', false),
    work('work:c2', [c2], 'Edit files + Run checks', 'failed', true),
    work('work:c3', [c3], null, null, false)
  ])

  // Latest checklist summary tracks counts and upcoming pending items.
  const summary = turnStepsSummary([
    plan('p1', [
      { title: 'A', status: 'inProgress' },
      { title: 'B', status: 'pending' }
    ]),
    plan('p2', [
      { title: 'A', status: 'done' },
      { title: 'B', status: 'skipped' },
      { title: 'C', status: 'inProgress' },
      { title: 'D', status: 'pending' }
    ])
  ])
  assert.deepEqual(summary, {
    latest: [
      { title: 'A', status: 'done' },
      { title: 'B', status: 'skipped' },
      { title: 'C', status: 'inProgress' },
      { title: 'D', status: 'pending' }
    ],
    done: 1,
    total: 4,
    active: [{ title: 'C', status: 'inProgress' }],
    activePhaseKey: 'step:C',
    pending: [{ title: 'D', status: 'pending' }],
    unfinished: 2
  })
  assert.equal(turnStepsSummary([pre]), null)
})

test('re-planning keeps past phase work chronological and marks removed past phases done', () => {
  const c1 = tool('c1', 'read')
  const c2 = tool('c2', 'edit')
  const segments = segmentSteps(
    groupSteps([
      plan('p1', [{ title: 'Old step', status: 'inProgress' }]),
      c1,
      plan('p2', [
        { title: 'Replaced step', status: 'inProgress' },
        { title: 'Follow up', status: 'pending' }
      ]),
      c2
    ]),
    none
  )
  assert.deepEqual(segments, [
    work('work:c1', [c1], 'Old step', 'done', false),
    work('work:c2', [c2], 'Replaced step', 'inProgress', false)
  ])
})

test('batch-completed and skipped steps with zero tool calls emit compact checklist rows in order', () => {
  const c1 = tool('c1', 'edit')
  const c2 = tool('c2', 'bash')
  const segments = segmentSteps(
    groupSteps([
      plan('p1', [
        { title: 'Step 1', status: 'inProgress' },
        { title: 'Step 2', status: 'pending' },
        { title: 'Step 3', status: 'pending' },
        { title: 'Step 4', status: 'pending' }
      ]),
      c1,
      plan('p2', [
        { title: 'Step 1', status: 'done' },
        { title: 'Step 2', status: 'done' },
        { title: 'Step 3', status: 'skipped' },
        { title: 'Step 4', status: 'inProgress' }
      ]),
      c2,
      plan('p3', [
        { title: 'Step 1', status: 'done' },
        { title: 'Step 2', status: 'done' },
        { title: 'Step 3', status: 'skipped' },
        { title: 'Step 4', status: 'done' }
      ])
    ]),
    none
  )
  assert.deepEqual(segments, [
    work('work:c1', [c1], 'Step 1', 'done', false),
    work('step:p2:1', [], 'Step 2', 'done', false),
    work('step:p2:2', [], 'Step 3', 'skipped', false),
    work('work:c2', [c2], 'Step 4', 'done', false)
  ])
})

test('speculative-only wiping protects executed/settled statuses on re-plan or empty snapshot and renders unstarted rows when finished', () => {
  const c1 = tool('c1', 'read')
  const rawSteps = [
    plan('p1', [
      { title: 'Fix CSS + HTML', status: 'inProgress' },
      { title: 'Optional check', status: 'pending' },
      { title: 'Speculative step', status: 'pending' }
    ]),
    c1,
    plan('p2', [
      { title: 'Fix CSS + HTML', status: 'failed' },
      { title: 'Optional check', status: 'skipped' },
      { title: 'Speculative step', status: 'pending' }
    ]),
    plan('p3', [])
  ]
  const grouped = groupSteps(rawSteps)
  const segments = segmentSteps(grouped, none, { includeUnstarted: true })
  assert.deepEqual(segments, [
    work('work:c1', [c1], 'Fix CSS + HTML', 'failed', false, ['Fix CSS + HTML'], 'step:Fix CSS + HTML'),
    work('step:p2:1', [], 'Optional check', 'skipped', false, ['Optional check'], 'settled:Optional check')
  ])
  const summary = turnStepsSummary(rawSteps)
  assert.deepEqual(summary, {
    latest: [
      { title: 'Fix CSS + HTML', status: 'failed' },
      { title: 'Optional check', status: 'skipped' }
    ],
    done: 0,
    total: 2,
    active: [],
    activePhaseKey: null,
    pending: [],
    unfinished: 1
  })

  // Finished turn with remaining pending / zero-call inProgress steps emits unstarted rows matching summary.
  const abortedSteps = [
    plan('a1', [
      { title: 'Step A', status: 'done' },
      { title: 'Step B', status: 'inProgress' },
      { title: 'Step C', status: 'pending' }
    ])
  ]
  const finishedSegments = segmentSteps(groupSteps(abortedSteps), none, { includeUnstarted: true })
  assert.deepEqual(finishedSegments, [
    work('step:a1:0', [], 'Step A', 'done', false),
    work('step:unstarted:1:Step B', [], 'Step B', 'inProgress', false),
    work('step:unstarted:2:Step C', [], 'Step C', 'pending', false)
  ])
})

test('zero-call settled steps fold under a work section before a reply and workSectionFoldId keys section 1+', () => {
  const settled = work('step:p1:0', [], 'Check status', 'done', false)
  const [reply] = groupSteps([text('All clear.')]) as TextStep[]
  const sections = turnSections([settled, reply], false)
  assert.deepEqual(sections, [
    { kind: 'work', index: 0, segments: [settled] },
    { kind: 'segment', segment: reply }
  ])
  const secondWork = { kind: 'work' as const, index: 1, segments: [work('work:b', [tool('b')])] }
  assert.equal(workSectionFoldId('t1', { kind: 'work', index: 0, segments: [settled] }, true), 'turn-work:t1')
  assert.equal(workSectionFoldId('t1', secondWork, true), 'turn-work:t1:1')
})

test('turnSections folds work stretches independently around standalone replies and keeps trailing work visible when finished', () => {
  const calls = work('work:x', [tool('x')])
  const calls2 = work('work:z', [tool('z')])
  const musing = work('work:t', [thought('t', 'Hmm')])
  const [a, b] = groupSteps([text('a'), text('b')]) as TextStep[]

  assert.deepEqual(turnSections([calls, a], false), [
    { kind: 'work', index: 0, segments: [calls] },
    { kind: 'segment', segment: a }
  ])
  assert.deepEqual(turnSections([calls], false), [{ kind: 'segment', segment: calls }])
  assert.deepEqual(turnSections([calls], true), [{ kind: 'work', index: 0, segments: [calls] }])
  assert.deepEqual(turnSections([a], false), [{ kind: 'segment', segment: a }])
  assert.deepEqual(turnSections([calls, a, musing, b], false), [
    { kind: 'work', index: 0, segments: [calls] },
    { kind: 'segment', segment: a },
    { kind: 'segment', segment: musing },
    { kind: 'segment', segment: b }
  ])
  // A standalone reply followed by a late async jobWake work stretch never gets swallowed.
  assert.deepEqual(turnSections([calls, a, calls2, b], false), [
    { kind: 'work', index: 0, segments: [calls] },
    { kind: 'segment', segment: a },
    { kind: 'work', index: 1, segments: [calls2] },
    { kind: 'segment', segment: b }
  ])
  // A trailing thought-only block right before a reply (e.g. after all steps are marked done)
  // folds into the preceding work stretch instead of popping out above the answer.
  assert.deepEqual(turnSections([calls, musing, a], false), [
    { kind: 'work', index: 0, segments: [calls, musing] },
    { kind: 'segment', segment: a }
  ])
  const titled = work('work:y', [tool('y')], 'Update code', 'done')
  assert.deepEqual(turnSections([calls, titled], false), [
    { kind: 'work', index: 0, segments: [calls] },
    { kind: 'segment', segment: titled }
  ])
  assert.deepEqual(turnSections([calls, titled], true), [{ kind: 'work', index: 0, segments: [calls, titled] }])
})

test('turnSections breaks around standalone ask and yield without swallowing preceding prose or prompts', () => {
  const askCall = done('ask', 'ask', { prompt: 'Choose one' }, null)
  const yieldCall = done('yield', 'yield', {}, null)
  const promptText = text('prompt')
  const handoffText = text('handoff')

  const askSegments = segmentSteps(groupSteps([thinking('t', 'Weighing options'), promptText, askCall]), none)
  assert.deepEqual(
    askSegments.map((segment) => segment.kind),
    ['work', 'text', 'tool']
  )
  assert.deepEqual(turnSections(askSegments, false), [
    { kind: 'segment', segment: askSegments[0] },
    { kind: 'segment', segment: askSegments[1] },
    { kind: 'segment', segment: askSegments[2] }
  ])

  const yieldSegments = segmentSteps(groupSteps([handoffText, yieldCall]), none)
  assert.deepEqual(
    yieldSegments.map((segment) => segment.kind),
    ['text', 'receipt']
  )
  assert.deepEqual(turnSections(yieldSegments, false), [
    { kind: 'segment', segment: yieldSegments[0] },
    { kind: 'segment', segment: yieldSegments[1] }
  ])

  const callsBefore = work('work:before', [tool('before')])
  const callsAfter = work('work:after', [tool('after')])
  const askSeg = segmentSteps(groupSteps([askCall]), none)[0]
  const yieldSeg = segmentSteps(groupSteps([yieldCall]), none)[0]

  assert.deepEqual(turnSections([callsBefore, askSeg, callsAfter], false), [
    { kind: 'work', index: 0, segments: [callsBefore] },
    { kind: 'segment', segment: askSeg },
    { kind: 'segment', segment: callsAfter }
  ])
  assert.deepEqual(turnSections([callsBefore, askSeg, callsAfter], true), [
    { kind: 'work', index: 0, segments: [callsBefore] },
    { kind: 'segment', segment: askSeg },
    { kind: 'work', index: 1, segments: [callsAfter] }
  ])
  assert.deepEqual(turnSections([callsBefore, yieldSeg, callsAfter], false), [
    { kind: 'work', index: 0, segments: [callsBefore] },
    { kind: 'segment', segment: yieldSeg },
    { kind: 'segment', segment: callsAfter }
  ])
  assert.deepEqual(turnSections([callsBefore, yieldSeg, callsAfter], true), [
    { kind: 'work', index: 0, segments: [callsBefore] },
    { kind: 'segment', segment: yieldSeg },
    { kind: 'work', index: 1, segments: [callsAfter] }
  ])
})

test('promoted codemode script folds into a command JobStep even with pre-promotion files', () => {
  const promoted = done(
    'cm1',
    'codemode',
    { code: 'const x = 1;\nawait tools.edit({});' },
    {
      job: 'bg_1',
      fullOutput: 'out://1',
      files: [
        {
          ledger: { path: '/repo/a.ts', sha256: 'abc', access: 'modify' },
          change: null
        }
      ]
    }
  )
  const wake: Step = {
    id: 'w1',
    entryId: 'w1',
    ...times,
    kind: 'notice',
    notice: {
      kind: 'jobWake',
      jobs: ['bg_1'],
      deliverables: [
        {
          kind: 'script',
          jobId: 'bg_1',
          label: 'const x = 1;',
          callId: 'cm1',
          calls: 2,
          failedCalls: 0,
          toolCounts: [['edit', 2]],
          exit: null,
          isError: false
        }
      ]
    }
  }
  const [segment] = segmentSteps(groupSteps([promoted, wake]), none)
  assert.equal(segment.kind, 'work')
  if (segment.kind !== 'work') throw new Error('Expected work segment')
  assert.equal(segment.steps.length, 1)
  const jobStep = segment.steps[0]
  assert.equal(jobStep.kind, 'job')
  if (jobStep.kind === 'job') {
    assert.equal(jobStep.job, 'bg_1')
    assert.deepEqual(
      jobStep.events.map((e) => e.kind),
      ['spawn', 'deliverable']
    )
  }
})

test('transcriptJobs corrects kind to script after earlier kill mention and records script summary', () => {
  const killStep = done('k1', 'kill', { id: 'bg_1' }, { id: 'bg_1', stopped: true })
  const spawnStep = done('cm1', 'codemode', { code: 'await tools.read({path:"a"});' }, { job: 'bg_1' })
  const wake: Step = {
    id: 'w1',
    entryId: 'w1',
    ...times,
    kind: 'notice',
    notice: {
      kind: 'jobWake',
      jobs: ['bg_1'],
      deliverables: [
        {
          kind: 'script',
          jobId: 'bg_1',
          label: 'codemode',
          callId: 'cm1',
          calls: 3,
          failedCalls: 1,
          toolCounts: [['read', 3]],
          exit: null,
          isError: false
        }
      ]
    }
  }
  const turn: Turn = {
    id: 't1',
    user: null,
    steps: [killStep, spawnStep, wake],
    assistants: [],
    end: null,
    running: false,
    startedAt: times.timestamp,
    endedAt: null,
    personas: [],
    modes: [],
    tier: 'standard'
  }
  const jobs = transcriptJobs([turn])
  const bg = jobs.get('bg_1')
  assert.ok(bg)
  assert.equal(bg.kind, 'script')
  assert.deepEqual(bg.script, {
    callId: 'cm1',
    calls: 3,
    failedCalls: 1,
    toolCounts: [['read', 3]]
  })
})

test('artifact publish stays standalone while pull groups normally', () => {
  const pull1 = done('p1', 'artifact', { action: 'pull', id: 'a1' }, null)
  const pull2 = done('p2', 'artifact', { action: 'pull', id: 'a2' }, null)
  const publish = done('pub', 'artifact', { action: 'publish', source: 'dist', title: 'Report' }, null)
  const grouped = groupSteps([pull1, pull2, publish])
  assert.equal(grouped.length, 2)
  assert.equal(grouped[0].kind, 'toolGroup')
  assert.equal(grouped[1].kind, 'tool')
  assert.equal(grouped[1].id, 'pub')
})

test('groupVerb and toolHeader format artifact pull, publish, declined, and streaming-without-action calls', () => {
  assert.equal(groupVerb('artifact', 2), 'Pulled 2 artifacts')
  assert.equal(groupVerb('artifact', 1), 'Pulled 1 artifact')

  const pullHeader = toolHeader(
    done('pull1', 'artifact', { action: 'pull', id: 'my-report', host: 'share.example' }, null),
    '/repo'
  )
  assert.equal(pullHeader.verb, 'Pulled')
  assert.equal(pullHeader.summary, 'my-report')
  assert.equal(pullHeader.meta, 'share.example · 1ms')

  const publishDone = toolHeader(
    done(
      'pub1',
      'artifact',
      { action: 'publish', source: 'dist', title: 'Arg Title' },
      { status: 'published', hostId: 'h1', title: 'Published Title', version: 3 }
    ),
    '/repo'
  )
  assert.equal(publishDone.verb, 'Published')
  assert.equal(publishDone.summary, 'Published Title')
  assert.equal(publishDone.meta, 'v3 · 1ms')

  const publishDeclined = toolHeader(
    done(
      'pub2',
      'artifact',
      { action: 'publish', source: 'dist', title: 'Arg Title' },
      { status: 'declined', hostId: 'h1', title: 'Declined Title' }
    ),
    '/repo'
  )
  assert.equal(publishDeclined.verb, 'Declined')
  assert.equal(publishDeclined.summary, 'Declined Title')

  const publishBlocked = toolHeader(
    done('pub3', 'artifact', { action: 'publish', source: 'dist', title: 'Fallback Title' }, null),
    '/repo'
  )
  assert.equal(publishBlocked.verb, 'Published')
  assert.equal(publishBlocked.summary, 'Fallback Title')

  const streamingNoAction = toolHeader(tool('stream1', 'artifact'), '/repo')
  assert.equal(streamingNoAction.verb, 'Calling')
  assert.equal(streamingNoAction.summary, 'artifact')
})
