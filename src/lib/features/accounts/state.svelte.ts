import { backend } from '$lib/api/backend'
import type { AxoAccountUsage, AxoModelPolicyRules, AxoModelsFile, AxoPiStatus, AxoProvider } from '$lib/types/backend'
import { getErrorMessage } from '$lib/utils/client-error'
import { splitRemotePath } from '$lib/utils/paths'
import { denseModelRules } from './policyRules'
import { isSignedInAccount } from './providers'

/**
 * One host's sign-in accounts. `providers` says who is signed in and changes with
 * credentials (`models-changed`); `usage` holds the reports by provider id and changes
 * when a report arrives (`usage-changed`).
 */
export interface HostAccountsState {
  providers: AxoProvider[]
  /** The host's pi bridge, from the same read as `providers`; null before the first. */
  pi: AxoPiStatus | null
  /** The host's models.jsonc, from the same read; null before the first. */
  modelsFile: AxoModelsFile | null
  /** The global and per-provider regex allow/block rules, from the same read. */
  policyRules: AxoModelPolicyRules
  usage: Record<string, AxoAccountUsage>
  loaded: boolean
  /** The latest provider read failed. */
  error: string | null
  refreshing: boolean
  /** The latest usage refresh request failed as a whole. */
  refreshError: string | null
  /** Usage refresh failures by provider id. */
  refreshErrors: Record<string, string>
}

interface Entry {
  host: string | null
  server: string | null
  state: HostAccountsState
  // Latest-wins tickets, one per read, so a slow reply never replaces a newer one. A
  // provider ticket is taken when its reload is scheduled, not when it starts reading.
  providersRead: number
  usageRead: number
  // Ids a usage refresh may ask about, from the latest scheduled provider read once it
  // succeeds; null while that read is pending or after it failed.
  eligible: Set<string> | null
  // Usage refresh queue. `queued` waits for the next batch; `queuedAll` asks for every
  // eligible id once eligibility is known; `active` is the batch in flight.
  // `state.refreshing` alone says whether a drain is running.
  queued: Set<string>
  queuedAll: boolean
  active: ReadonlySet<string>
}

// ponytail: entries for hosts no longer watched still reload on events while any watcher
// exists; the set is bounded by hosts visited.
const entries = new Map<string | null, Entry>()
let watchers = 0
let listening: { ready: Promise<unknown>; stop: () => void } | null = null

function entryFor(host: string | null): Entry {
  let entry = entries.get(host)
  if (!entry) {
    const state = $state<HostAccountsState>({
      providers: [],
      pi: null,
      modelsFile: null,
      policyRules: { allow: [], block: [], providers: {} },
      usage: {},
      loaded: false,
      error: null,
      refreshing: false,
      refreshError: null,
      refreshErrors: {}
    })
    const server = host === null ? null : (splitRemotePath(host)?.server ?? null)
    entry = {
      host,
      server,
      state,
      providersRead: 0,
      usageRead: 0,
      eligible: null,
      queued: new Set(),
      queuedAll: false,
      active: new Set()
    }
    entries.set(host, entry)
  }
  return entry
}

/** Whether a usage refresh may ask about `provider`: a healthy signed-in account that reports usage. */
function refreshable(provider: AxoProvider): boolean {
  return provider.supportsUsage && isSignedInAccount(provider) && provider.problem === null
}

async function loadUsage(entry: Entry): Promise<void> {
  const read = ++entry.usageRead
  try {
    const usage = await backend.axo.usage(entry.host)
    if (read === entry.usageRead) entry.state.usage = usage
  } catch {
    // Keep the last known reports; the next usage-changed event reads again.
  }
}

/** Takes a provider ticket; until its read succeeds no usage refresh is sent. */
function scheduleReload(entry: Entry): number {
  entry.eligible = null
  return ++entry.providersRead
}

/**
 * Reads providers and usage for `ticket` once the event listeners are attached, then
 * asks for usage of the healthy accounts nobody has asked about yet (or of all of them,
 * when a refresh waited for this read). axo throttles repeats per credential.
 */
async function runReload(entry: Entry, ticket: number): Promise<void> {
  await listening?.ready
  if (ticket !== entry.providersRead) return
  const [read] = await Promise.all([
    backend.axo.providers(null, entry.host).catch((cause: unknown) => ({ cause })),
    loadUsage(entry)
  ])
  if (ticket !== entry.providersRead) return
  if ('cause' in read) {
    entry.state.error = getErrorMessage(read.cause)
    return
  }
  const { state } = entry
  state.providers = read.providers
  state.pi = read.pi
  state.modelsFile = read.modelsFile
  state.policyRules = denseModelRules(read.policyRules)
  state.loaded = true
  state.error = null
  entry.eligible = new Set(read.providers.filter(refreshable).map((provider) => provider.id))
  pruneRefreshErrors(entry)
  const all = entry.queuedAll
  entry.queuedAll = false
  queue(
    entry,
    [...entry.eligible].filter((id) => all || state.usage[id]?.fetchedAt == null)
  )
  void drain(entry)
}

/** Reloads `host`'s accounts; see `runReload`. */
export function reloadHostAccounts(host: string | null): Promise<void> {
  const entry = entryFor(host)
  return runReload(entry, scheduleReload(entry))
}

/**
 * Asks the host for fresh reports from every healthy signed-in account that reports usage,
 * once the providers are known. The reports arrive through `usage-changed`; the reply only
 * names the accounts that failed.
 */
export function refreshHostUsage(host: string | null): void {
  const entry = entryFor(host)
  if (entry.eligible === null) {
    entry.queuedAll = true
    return
  }
  queue(entry, [...entry.eligible])
  void drain(entry)
}

/** Queues the ids the batch in flight does not already cover. */
function queue(entry: Entry, ids: Iterable<string>): void {
  for (const id of ids) if (!entry.active.has(id)) entry.queued.add(id)
}

/** Drops refresh errors of accounts a refresh would no longer ask about. */
function pruneRefreshErrors(entry: Entry): void {
  const { eligible, state } = entry
  if (eligible === null) return
  const errors = Object.entries(state.refreshErrors)
  if (errors.every(([id]) => eligible.has(id))) return
  state.refreshErrors = Object.fromEntries(errors.filter(([id]) => eligible.has(id)))
}

/**
 * Sends queued ids one batch at a time. Pauses, keeping the queue, while eligibility is
 * unknown; the next successful provider read resumes it.
 */
async function drain(entry: Entry): Promise<void> {
  const { state } = entry
  if (state.refreshing) return
  state.refreshing = true
  try {
    while (entry.eligible !== null) {
      // Recheck: an account may have signed out or broken while it waited.
      const eligible = entry.eligible
      const ids = [...entry.queued].filter((id) => eligible.has(id))
      entry.queued.clear()
      if (ids.length === 0) break
      entry.active = new Set(ids)
      try {
        const failures = await backend.axo.refreshUsage(ids, entry.host)
        const errors = { ...state.refreshErrors }
        for (const id of ids) {
          if (id in failures) errors[id] = failures[id]
          else delete errors[id]
        }
        state.refreshErrors = errors
        state.refreshError = null
        pruneRefreshErrors(entry)
      } catch (cause) {
        state.refreshError = getErrorMessage(cause)
      } finally {
        entry.active = new Set()
      }
    }
  } finally {
    state.refreshing = false
  }
}

function listen(): { ready: Promise<unknown>; stop: () => void } {
  const onServer =
    (run: (entry: Entry) => void) =>
    ({ server }: { server: string | null }) => {
      for (const entry of entries.values()) if (entry.server === server) run(entry)
    }
  const reload = onServer((entry) => void reloadHostAccounts(entry.host))
  const pending = [
    backend.axo.onModelsChanged(reload),
    backend.axo.onExtensionsChanged(reload),
    backend.axo.onUsageChanged(onServer((entry) => void loadUsage(entry)))
  ]
  return {
    ready: Promise.allSettled(pending),
    stop: () => {
      for (const listener of pending)
        void listener.then(
          (stop) => stop(),
          () => {}
        )
    }
  }
}

export function getHostAccountsState(host: string | null): HostAccountsState {
  return entryFor(host).state
}

/** Loads `host`'s accounts and keeps them current until the returned function runs. */
export function watchHostAccounts(host: string | null): () => void {
  watchers++
  listening ??= listen()
  // Schedule now so a refresh asked for right after waits for this read; it reads once
  // the listeners are attached, so no change slips between the two.
  void reloadHostAccounts(host)
  return () => {
    if (--watchers > 0) return
    listening?.stop()
    listening = null
  }
}
