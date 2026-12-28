import type { ChatController } from '$lib/features/chat/controller.svelte'
import { isActiveJob, type TranscriptJob } from '$lib/features/chat/jobs'
import { notify } from '$lib/features/notifications/state.svelte'
import type { ChatBoardMessage, ChatBoardParticipant, ChatBoardTeamSummary, ChatJob } from '$lib/types/backend'
import { getErrorMessage } from '$lib/utils/client-error'

export type AgentStatus = 'active' | 'done' | 'failed' | 'stopped'

export interface AgentRosterItem {
  sessionId: string
  jobId: string | null
  label: string
  team: ChatBoardTeamSummary | null
  status: AgentStatus
  activity: string
  /** Epoch ms when the active run started; null when not active. Kept raw so clocks update only at leaf renders. */
  startedAt: number | null
  /** Static completed duration in ms, used for finished timeline rows without live ticks. */
  durationMs?: number | null
}

export interface TeamRosterGroup {
  key: string
  name: string
  members: AgentRosterItem[]
  activeCount: number
  msgCount: number
  latestMessage: ChatBoardMessage | null
}

export function teamKey(team: { ownerSessionId: string; teamId: string }): string {
  return `team:${team.ownerSessionId}:${team.teamId}`
}

export function teamDisplayName(team: { name?: string | null; teamId: string }): string {
  return team.name?.trim() || team.teamId
}

export function liveActivity(
  job: ChatJob | undefined,
  status: AgentStatus,
  options?: { fallbackResult?: string; idleLabel?: string }
): string {
  if (job && job.kind.kind === 'child' && status === 'active') {
    const progress = job.kind.progress
    const tool = progress?.tools.at(-1)
    if (tool) return tool.target ? `${tool.name} ${tool.target}` : tool.name
    if (progress?.waiting) return 'waiting…'
    if (progress && progress.turns > 0) return `turn ${progress.turns}`
    return 'starting…'
  }
  if (options?.fallbackResult) return options.fallbackResult
  if (status === 'failed') return 'failed'
  if (status === 'stopped') return 'stopped'
  return options?.idleLabel ?? 'done'
}

export function buildAgentRoster(params: {
  rootSessionId: string | null
  participants: ReadonlyMap<string, ChatBoardParticipant> | undefined
  liveJobs: readonly ChatJob[]
  transcriptJobs?: ReadonlyMap<string, TranscriptJob>
  latestResults?: ReadonlyMap<string, string>
  idleLabel?: string
}): AgentRosterItem[] {
  const { rootSessionId, participants, liveJobs, transcriptJobs, latestResults, idleLabel } = params
  const liveBySession = new Map<string, ChatJob>()
  for (const job of liveJobs) {
    if (job.kind.kind === 'child') liveBySession.set(job.kind.sessionId, job)
  }

  const seen = new Set<string>()
  const rows: AgentRosterItem[] = []

  const pushRow = (sessionId: string, participant: ChatBoardParticipant | undefined, live: ChatJob | undefined) => {
    if (sessionId === rootSessionId || seen.has(sessionId)) return
    // Root sessions are registered as participants with parentSessionId === null (axo session/start.rs).
    if (participant && participant.parentSessionId === null && !live) return
    seen.add(sessionId)
    const liveChild = live?.kind.kind === 'child' ? live.kind : null
    const team: ChatBoardTeamSummary | null =
      participant?.team ??
      (liveChild?.team && rootSessionId
        ? {
            ownerSessionId: rootSessionId,
            teamId: liveChild.team.id,
            name: liveChild.team.name,
            member: liveChild.team.member
          }
        : null)
    const label = participant?.label ?? team?.member ?? live?.id ?? sessionId
    const jobId = live?.id ?? participant?.jobId ?? null
    const transcriptOutcome = jobId ? (transcriptJobs?.get(jobId)?.outcome ?? null) : null
    const status: AgentStatus = live
      ? isActiveJob(live.status)
        ? 'active'
        : live.status === 'failed'
          ? 'failed'
          : live.status === 'interrupted'
            ? 'stopped'
            : 'done'
      : (transcriptOutcome ?? 'done')
    rows.push({
      sessionId,
      jobId,
      label,
      team,
      status,
      activity: liveActivity(live, status, {
        fallbackResult: latestResults?.get(sessionId),
        idleLabel
      }),
      startedAt: live && status === 'active' ? live.startedAt : null
    })
  }

  if (participants) {
    for (const participant of participants.values()) {
      pushRow(participant.sessionId, participant, liveBySession.get(participant.sessionId))
    }
  }
  for (const [sessionId, live] of liveBySession) {
    pushRow(sessionId, participants?.get(sessionId), live)
  }

  return rows
}

export function groupAgentTeams(
  agents: readonly AgentRosterItem[],
  messages?: readonly ChatBoardMessage[],
  options?: { includeMessageOnlyTeams?: boolean; hiddenTeamKeys?: ReadonlySet<string> }
): TeamRosterGroup[] {
  const groups = new Map<string, TeamRosterGroup>()
  for (const agent of agents) {
    if (!agent.team) continue
    const key = teamKey(agent.team)
    let group = groups.get(key)
    if (!group) {
      group = {
        key,
        name: teamDisplayName(agent.team),
        members: [],
        activeCount: 0,
        msgCount: 0,
        latestMessage: null
      }
      groups.set(key, group)
    }
    group.members.push(agent)
    if (agent.status === 'active') group.activeCount++
  }

  if (messages && (groups.size > 0 || options?.includeMessageOnlyTeams)) {
    for (const msg of messages) {
      if (msg.scope.kind !== 'team') continue
      const key = teamKey(msg.scope)
      let group = groups.get(key)
      if (!group && options?.includeMessageOnlyTeams && !options.hiddenTeamKeys?.has(key)) {
        group = {
          key,
          name: teamDisplayName(msg.scope),
          members: [],
          activeCount: 0,
          msgCount: 0,
          latestMessage: null
        }
        groups.set(key, group)
      }
      if (group) {
        group.msgCount++
        group.latestMessage = msg
      }
    }
  }

  return [...groups.values()]
}

export async function stopAgentJob(controller: ChatController, jobId: string | null): Promise<void> {
  if (!jobId || controller.connection !== 'live' || controller.readOnly) return
  try {
    await controller.killJob(jobId)
  } catch (error) {
    notify.error('Could not stop agent', getErrorMessage(error))
  }
}
