import type { Turn } from '$lib/features/chat/turns'
import { partsText } from '$lib/features/chat/parts/parts'

/** One mark on the rail: a single turn (`from === to`, a dot) or a folded run of turns (a pill). Both inclusive. */
export interface RailStop {
  from: number
  to: number
}

const RUN = 10
/** Up to here every turn keeps its own dot. */
const MAX_DOTS = 30

/**
 * Turns fold by tens once a chat outgrows one dot each. The ten holding `active` stays open, with
 * whichever neighbouring ten `active` is nearer to, so close turns are always one click away. Tens
 * count from the first turn, so a pill keeps meaning the same turns as the chat grows.
 */
export function railStops(count: number, active: number): RailStop[] {
  const run = Math.floor(active / RUN)
  const neighbour = active % RUN < RUN / 2 ? run - 1 : run + 1
  const stops: RailStop[] = []
  for (let from = 0; from < count; from += RUN) {
    const to = Math.min(from + RUN, count) - 1
    const index = from / RUN
    if (count > MAX_DOTS && index !== run && index !== neighbour) stops.push({ from, to })
    else for (let turn = from; turn <= to; turn++) stops.push({ from: turn, to: turn })
  }
  return stops
}

export interface TurnRailPreview {
  user: string
  agent: string | null
  time: string | null
}

export function userLabel(turn: Turn): string {
  if (turn.user) {
    const prompt = partsText(turn.user.body.parts).replace(/\s+/g, ' ').trim()
    if (prompt) return prompt
  }
  for (const step of turn.steps) {
    if (step.kind === 'notice') {
      if (step.notice.kind === 'mail') return `Message from ${step.notice.sender}`
      if (step.notice.kind === 'jobWake') {
        return step.notice.jobs.length ? `Background work: ${step.notice.jobs.join(', ')}` : 'Background job finished'
      }
      const text = step.notice.text.replace(/\s+/g, ' ').trim()
      if (text) return text
    }
    if (step.kind === 'backendChange') return 'Switched provider'
    if (step.kind === 'compaction') {
      if (step.reason === 'fork') return 'Forked session context'
      if (step.reason === 'backendSwitch') return 'Switched provider context'
      return 'Compaction summary'
    }
    if (step.kind === 'branchSummary') return 'Branch summary'
  }
  return 'Turn'
}

/** Final assistant text for `turn`, or `null` when the agent produced no text output. */
function finalAgentText(turn: Turn): string | null {
  if (turn.running) {
    const liveText = turn.steps
      .filter(
        (step): step is Extract<Turn['steps'][number], { kind: 'text' }> =>
          step.kind === 'text' && step.entryId === null
      )
      .map((step) => step.text)
      .join(' ')
      .replace(/\s+/g, ' ')
      .trim()
    if (liveText) return liveText
  }

  for (let i = turn.assistants.length - 1; i >= 0; i--) {
    const text = turn.assistants[i].body.blocks
      .flatMap((block) => (block.type === 'text' ? [block.text] : []))
      .join(' ')
      .replace(/\s+/g, ' ')
      .trim()
    if (text) return text
  }
  return null
}

const TURN_TIME = new Intl.DateTimeFormat(undefined, { hour: 'numeric', minute: '2-digit' })

function formatTurnTime(iso: string | null): string | null {
  if (!iso) return null
  const date = new Date(iso)
  if (!Number.isFinite(date.getTime())) return null
  return TURN_TIME.format(date)
}

export function turnPreview(turn: Turn): TurnRailPreview {
  return {
    user: userLabel(turn),
    agent: finalAgentText(turn),
    time: formatTurnTime(turn.startedAt)
  }
}
