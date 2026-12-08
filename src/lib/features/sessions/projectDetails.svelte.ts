import { SvelteMap } from 'svelte/reactivity'
import { backend } from '$lib/api/backend'
import type { CompletedTerminalItem, GitBrief } from '$lib/types/backend'

interface ProjectDetails {
  completed: readonly CompletedTerminalItem[]
  git: GitBrief | null
}

const EMPTY: ProjectDetails = { completed: [], git: null }

/** Last successful reads for expanded projects, kept so an offline project still shows them. */
const details = new SvelteMap<string, ProjectDetails>()

export function getProjectDetails(folder: string): ProjectDetails {
  return details.get(folder) ?? EMPTY
}

function remember(folder: string, patch: Partial<ProjectDetails>): void {
  details.set(folder, { ...getProjectDetails(folder), ...patch })
}

// ponytail: overlapping reads land in completion order; add a per-folder sequence if a stale list ever sticks.
export async function refreshCompletedRuns(folder: string): Promise<void> {
  try {
    remember(folder, { completed: await backend.pty.listCompleted(folder) })
  } catch {
    // Keep the last list; the next active-work change retries.
  }
}

export async function refreshProjectGit(folder: string): Promise<void> {
  try {
    remember(folder, { git: await backend.git.getBrief(folder) })
  } catch {
    // Keep the last brief.
  }
}
