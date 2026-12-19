import { parseMemorySearch } from '../elements/tool/memoryOutput'
import { memoryNoteCall, NOTE_TOOLS } from '../elements/tool/toolHeader'
import type { ToolStep, Turn } from '../turns'

export type MemoryUse =
  | { kind: 'search'; stepId: string; query: string; notes: number | null }
  | { kind: 'note'; stepId: string; url: string; note: string; access: 'read' | 'edited' }

type StepUse =
  | { kind: 'search'; query: string; notes: number | null }
  | { kind: 'note'; url: string; note: string; access: 'read' | 'edited' }
  | null

// Reuse a completed result when the journal grows. A delayed tool name or
// argument update can still change its meaning.
const finished = new WeakMap<object, { name: string; arguments: unknown; use: StepUse }>()

function classify(step: ToolStep): StepUse {
  if (step.name === 'memory_search') {
    const query = (step.arguments as { query?: unknown } | null)?.query
    return {
      kind: 'search',
      query: typeof query === 'string' ? query : '',
      notes: parseMemorySearch(step)?.notes ?? null
    }
  }
  // Only these name a note; skip parsing every other call's file records.
  if (!NOTE_TOOLS.has(step.name)) return null
  const note = memoryNoteCall(step)
  return note && { kind: 'note', url: note.url, note: note.note, access: step.name === 'read' ? 'read' : 'edited' }
}

function stepUse(step: ToolStep): StepUse {
  if (!step.result) return classify(step)
  const known = finished.get(step.result)
  if (known && known.name === step.name && known.arguments === step.arguments) return known.use
  const use = classify(step)
  finished.set(step.result, { name: step.name, arguments: step.arguments, use })
  return use
}

/** The chat's memory searches and note calls in transcript order; one row per note, `edited` once any call changed it. */
export function memoryUses(turns: Turn[]): MemoryUse[] {
  const uses: MemoryUse[] = []
  const notes = new Map<string, Extract<MemoryUse, { kind: 'note' }>>()
  for (const turn of turns) {
    for (const step of turn.steps) {
      if (step.kind !== 'tool') continue
      const use = stepUse(step)
      if (!use) continue
      if (use.kind === 'search') {
        uses.push({ ...use, stepId: step.id })
        continue
      }
      const known = notes.get(use.url)
      if (known) {
        if (use.access === 'edited') known.access = 'edited'
        continue
      }
      const row = { ...use, stepId: step.id }
      notes.set(use.url, row)
      uses.push(row)
    }
  }
  return uses
}
