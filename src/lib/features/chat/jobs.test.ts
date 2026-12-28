import test from 'node:test'
import assert from 'node:assert/strict'
import type { ChatDeliverable } from '$lib/types/backend'
import { resolveJob, transcriptJobs, turnAgentCompletions } from './jobs'
import type { Step, ToolStep, Turn } from './turns'

const at = '2026-01-01T00:00:00Z'
function tool(
  id: string,
  name: string,
  args: unknown,
  details: unknown,
  deliverables: ChatDeliverable[] = []
): ToolStep {
  return {
    id,
    entryId: id,
    timestamp: at,
    endedAt: at,
    kind: 'tool',
    callId: id,
    name,
    arguments: args,
    status: 'done',
    output: [],
    details,
    result: {
      kind: 'toolResult',
      callId: id,
      toolName: name,
      content: [],
      details,
      isError: false,
      deliverables,
      durationMs: 1
    }
  }
}
function turn(steps: Step[], id = 'turn:0'): Turn {
  return {
    id,
    user: null,
    steps,
    assistants: [],
    personas: [],
    modes: [],
    tier: 'standard',
    end: null,
    running: false,
    startedAt: at,
    endedAt: at
  }
}
const result = (jobId: string): Extract<ChatDeliverable, { kind: 'child' }> => ({
  kind: 'child',
  jobId,
  agent: null,
  team: null,
  note: false,
  partial: false,
  isError: false,
  text: 'Done',
  value: null
})

test('transcriptJobs derives each job outcome from the transcript alone', () => {
  const jobs = transcriptJobs([
    turn([
      tool('spawn', 'spawn', { task: 'Audit the parser\nThoroughly', agent: 'scout' }, { job: 'agent_7' }),
      tool('wait', 'wait', {}, { reason: 'results', jobs: ['agent_7/1'] }, [result('agent_7')]),
      tool('bash', 'bash', { command: 'make test' }, { job: 'bg_31' }),
      {
        id: 'wake',
        entryId: 'wake',
        timestamp: at,
        kind: 'notice',
        notice: {
          kind: 'jobWake',
          jobs: ['bg_31'],
          deliverables: [
            { kind: 'command', jobId: 'bg_31', command: 'make test', exit: { type: 'exited', code: 1 }, isError: true }
          ]
        }
      },
      tool('kill', 'kill', { id: 'bg_30' }, { id: 'bg_30', stopping: true })
    ])
  ])
  assert.deepEqual(
    [...jobs.values()].map((job) => [job.id, job.kind, job.title, job.outcome]),
    [
      ['agent_7', 'child', 'Audit the parser', 'done'],
      ['bg_31', 'command', 'make test', 'failed'],
      ['bg_30', 'command', '', 'stopped']
    ]
  )
  assert.equal(jobs.get('agent_7')?.agent, 'scout')
  assert.deepEqual(jobs.get('bg_31')?.exit, { type: 'exited', code: 1 })
})

test('a team spawn indexes the team and its members, and teammate names resolve to the team', () => {
  const jobs = transcriptJobs([
    turn([
      tool(
        'spawn',
        'spawn',
        {
          tasks: { worker: 'Build it\nCarefully', critic: 'Review it' },
          members: [{ name: 'worker', agent: 'coder' }]
        },
        { team: 'team_1', jobs: { worker: 'agent_8', critic: 'agent_9' } }
      )
    ])
  ])
  const team = jobs.get('team_1')
  assert.equal(team?.kind, 'team')
  assert.deepEqual(team?.members, [
    ['worker', 'agent_8'],
    ['critic', 'agent_9']
  ])
  const worker = jobs.get('agent_8')
  assert.deepEqual(
    [worker?.title, worker?.agent, worker?.team],
    ['Build it', 'coder', { id: 'team_1', member: 'worker' }]
  )
  assert.equal(jobs.get('agent_9')?.title, 'Review it')
  assert.deepEqual(resolveJob('worker', jobs), { job: 'team_1', member: 'worker' })
  assert.deepEqual(resolveJob('agent_9/2', jobs), { job: 'team_1', member: 'critic' })
  assert.deepEqual(resolveJob('agent_42', jobs), { job: 'agent_42', member: null })
  assert.equal(resolveJob('parent', jobs), null)
})

test('turnAgentCompletions anchors each subagent completion to its wake or wait turn', () => {
  const t1 = turn(
    [
      tool('s1', 'spawn', { name: 'parser', task: 'Check parser', agent: 'scout' }, { job: 'agent_1' }),
      tool('s2', 'spawn', { name: 'async-job', task: 'Audit auth', agent: 'scout' }, { job: 'agent_2' }),
      tool('w1', 'wait', {}, { reason: 'results', jobs: ['agent_1/1'] }, [
        { ...result('agent_1'), agent: 'scout', text: '## Summary\nParser looks clean' }
      ])
    ],
    'turn:1'
  )
  const t2 = turn(
    [
      {
        id: 'wake-2',
        entryId: 'wake-2',
        timestamp: '2026-01-01T00:01:00Z',
        kind: 'notice',
        notice: {
          kind: 'jobWake',
          jobs: ['agent_2/1'],
          deliverables: [
            { ...result('agent_2'), note: true, text: 'interim progress' },
            { ...result('agent_2'), isError: true, text: 'Auth check failed' }
          ]
        }
      }
    ],
    'turn:2'
  )
  const t3 = turn(
    [
      tool('k1', 'kill', { id: 'agent_3' }, { id: 'agent_3', stopping: true }),
      tool('w3', 'wait', {}, { reason: 'results', jobs: ['agent_1/2'] }, [
        { ...result('agent_1'), text: 'Follow-up complete' }
      ])
    ],
    'turn:3'
  )

  const turns = [t1, t2, t3]
  const jobs = transcriptJobs(turns)
  const completions = turnAgentCompletions(turns, jobs)

  assert.deepEqual(
    completions.get('turn:1')?.map((c) => [c.jobId, c.name, c.outcome, c.summary]),
    [['agent_1', 'parser', 'done', 'Summary']]
  )
  assert.deepEqual(
    completions.get('turn:2')?.map((c) => [c.jobId, c.name, c.outcome, c.summary]),
    [['agent_2', 'async-job', 'failed', 'Auth check failed']]
  )
  assert.deepEqual(
    completions.get('turn:3')?.map((c) => [c.jobId, c.outcome, c.summary]),
    [
      ['agent_3', 'stopped', null],
      ['agent_1', 'done', 'Follow-up complete']
    ]
  )
})
