import { SvelteMap } from 'svelte/reactivity'
import { backend } from '$lib/api/backend'
import type { CompletedTerminalItem, GitBrief } from '$lib/types/backend'

export type ProjectGit = Pick<GitBrief, 'is_repo' | 'branch' | 'changed'>

interface ProjectDetails {
  completed: readonly CompletedTerminalItem[]
  git: ProjectGit | null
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
    const { is_repo, branch, changed } = await backend.git.getBrief(folder)
    remember(folder, { git: { is_repo, branch, changed } })
  } catch {
    // Keep the last brief.
  }
}
