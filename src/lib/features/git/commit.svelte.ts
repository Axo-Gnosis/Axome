import type { PostCommit } from '$lib/features/git/commitButton'
import { createGitPrefs } from '$lib/features/git/prefs'
import type { GitSummary } from '$lib/types/backend'
import { record } from '$lib/utils/record'
import { SvelteMap } from 'svelte/reactivity'

interface CommitPrefs {
  postCommit: PostCommit
  signOff: boolean
}

export interface CommitState extends CommitPrefs {
  draft: string
  skipHooks: boolean
}

const DEFAULT_PREFS: CommitPrefs = { postCommit: 'none', signOff: false }
/** Never mutated; writers go through stateFor. */
const DEFAULT_STATE: CommitState = { ...DEFAULT_PREFS, draft: '', skipHooks: false }
const states = new SvelteMap<string, CommitState>()
const appliedTemplates = new Map<string, string>()
const preferences = createGitPrefs(
  (folderPath) => `gitCommit:${folderPath}`,
  (value): CommitPrefs => {
    const { postCommit, signOff } = record(value)
    return {
      postCommit: postCommit === 'push' || postCommit === 'sync' ? postCommit : 'none',
      signOff: signOff === true
    }
  },
  (folderPath, prefs) => Object.assign(stateFor(folderPath), prefs)
)

/** Folder teardown; post-commit and sign-off preferences reload from app state. */
export function releaseCommitFolder(folderPath: string): void {
  states.delete(folderPath)
  preferences.release(folderPath)
  appliedTemplates.delete(folderPath)
}

function stateFor(folderPath: string): CommitState {
  const existing = states.get(folderPath)
  if (existing) return existing
  const state: CommitState = $state({ ...DEFAULT_STATE })
  states.set(folderPath, state)
  return state
}

/** Safe during derivation: reading an unseen folder never creates state. */
export function getCommitState(folderPath: string): CommitState {
  return states.get(folderPath) ?? DEFAULT_STATE
}

export function setCommitDraft(folderPath: string, draft: string): void {
  stateFor(folderPath).draft = draft
}

/** Replace only an untouched template; drafts edited by the user remain theirs. */
export function syncCommitTemplate(folderPath: string, summary: GitSummary): void {
  const active = summary.message_template ?? summary.operation?.commit?.subject ?? null
  const state = getCommitState(folderPath)
  const previous = appliedTemplates.get(folderPath) ?? null
  if (active !== null) {
    if (state.draft === '' || state.draft === previous) {
      setCommitDraft(folderPath, active)
      appliedTemplates.set(folderPath, active)
    }
  } else {
    if (previous !== null && state.draft === previous) setCommitDraft(folderPath, '')
    appliedTemplates.delete(folderPath)
  }
}

/** Let Git retain its prepared message unless the user supplied a different one. */
export function getEditedCommitMessage(folderPath: string): string | null {
  const draft = getCommitState(folderPath).draft.trim()
  return draft && draft !== appliedTemplates.get(folderPath)?.trim() ? draft : null
}

export function setSkipHooks(folderPath: string, value: boolean): void {
  stateFor(folderPath).skipHooks = value
}

export function setPostCommit(folderPath: string, value: PostCommit): void {
  patchPrefs(folderPath, { postCommit: value })
}

export function setSignOff(folderPath: string, value: boolean): void {
  patchPrefs(folderPath, { signOff: value })
}

function patchPrefs(folderPath: string, patch: Partial<CommitPrefs>): void {
  const { postCommit, signOff } = Object.assign(stateFor(folderPath), patch)
  preferences.edit(folderPath, patch, { postCommit, signOff })
}

export async function loadCommitPrefs(folderPath: string): Promise<CommitState | null> {
  const state = stateFor(folderPath)
  const loaded = await preferences.load(folderPath)
  return loaded && states.get(folderPath) === state ? state : null
}

export const retryCommitPrefs = preferences.retry
