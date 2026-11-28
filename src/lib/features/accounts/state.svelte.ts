import { backend } from '$lib/api/backend'
import type { AxoAccountUsage, AxoProvider } from '$lib/types/backend'
import { getErrorMessage } from '$lib/utils/client-error'
import { splitRemotePath } from '$lib/utils/paths'
import { isExpiredAccount, isSignedInAccount } from './format'

/**
 * One host's sign-in accounts. `providers` says who is signed in and changes with
 * credentials (`models-changed`); `usage` holds the reports by provider id and changes
 * with every reply (`usage-changed`).
 */
export interface HostAccountsState {
  providers: AxoProvider[]
  usage: Record<string, AxoAccountUsage>
  loaded: boolean
  error: string | null
  refreshing: boolean
  refreshErrors: Record<string, string>
}

interface Entry {
  host: string | null
  server: string | null
  state: HostAccountsState
  // Latest-wins tickets, one per read, so a slow reply never replaces a newer one.
  providersRead: number
  usageRead: number
  refresh: Promise<void> | null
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
      usage: {},
      loaded: false,
      error: null,
      refreshing: false,
      refreshErrors: {}
    })
    const server = host === null ? null : (splitRemotePath(host)?.server ?? null)
    entry = { host, server, state, providersRead: 0, usageRead: 0, refresh: null }
    entries.set(host, entry)
  }
  return entry
}

async function loadProviders(entry: Entry): Promise<void> {
  const read = ++entry.providersRead
  try {
    const { providers } = await backend.axo.providers(null, entry.host)
    if (read !== entry.providersRead) return
    entry.state.providers = providers
    entry.state.loaded = true
    entry.state.error = null
  } catch (cause) {
    if (read === entry.providersRead) entry.state.error = getErrorMessage(cause)
  }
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

export async function reloadHostAccounts(host: string | null): Promise<void> {
  const entry = entryFor(host)
  await Promise.all([loadProviders(entry), loadUsage(entry)])
  const { providers, usage } = entry.state
  // A signed-in account nobody has asked about yet. axo throttles repeats per credential.
  const unasked = providers.some(
    (provider) =>
      provider.supportsUsage &&
      isSignedInAccount(provider) &&
      !isExpiredAccount(provider) &&
      usage[provider.id]?.fetchedAt == null
  )
  if (unasked) void refreshHostUsage(host)
}

/**
 * Asks the host for fresh reports; concurrent calls share one request. The reports arrive
 * through `usage-changed`; the reply only names the accounts that failed.
 */
export function refreshHostUsage(host: string | null): Promise<void> {
  const entry = entryFor(host)
  entry.refresh ??= (async () => {
    entry.state.refreshing = true
    try {
      entry.state.refreshErrors = await backend.axo.refreshUsage(host)
    } catch (cause) {
      entry.state.error = getErrorMessage(cause)
    } finally {
      entry.state.refreshing = false
      entry.refresh = null
    }
  })()
  return entry.refresh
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
  // Load once the listeners are attached so no change slips between the two.
  void listening.ready.then(() => reloadHostAccounts(host))
  return () => {
    if (--watchers > 0) return
    listening?.stop()
    listening = null
  }
}
