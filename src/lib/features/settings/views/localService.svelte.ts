import { backend } from '$lib/api/backend'
import { getHostConnection } from '$lib/api/hostConnection.svelte'
import type { ServerConfigView } from '$lib/types/backend'
import { getErrorMessage } from '$lib/utils/client-error'

// The service reports its running role, not the pending edit. Keep it across page visits.
let requestedCoordinator = $state<boolean>()

/** One settings page shares the network switch with the join confirmation. */
export class LocalService {
  config = $state.raw<ServerConfigView>()
  link = $state('')
  error = $state('')
  busy = $state(false)
  coordinator = $derived(requestedCoordinator ?? this.config?.coordinator ?? false)
  networkDisabled = $derived(this.busy || !this.config?.writable || this.config.listenOverridden || this.coordinator)
  private revision = 0

  constructor() {
    $effect(() => {
      if (getHostConnection() === 'connected') void this.load()
    })
    $effect(() => {
      if (!this.link) return
      const timer = setTimeout(() => (this.link = ''), 10 * 60_000)
      return () => clearTimeout(timer)
    })
  }

  // A reconnect replaces the service, invalidating any pending response or link.
  async perform<T>(request: Promise<T>, apply?: (result: T) => void) {
    const current = ++this.revision
    this.busy = true
    this.error = ''
    try {
      const next = await request
      if (current === this.revision) apply?.(next)
    } catch (cause) {
      if (current === this.revision) this.error = getErrorMessage(cause)
    } finally {
      if (current === this.revision) this.busy = false
    }
  }

  load() {
    this.link = ''
    return this.perform(backend.serverConfig.get(), (next) => {
      this.config = next
      if (!next.restartRequired || requestedCoordinator === next.coordinator) requestedCoordinator = undefined
    })
  }

  setNetwork(enabled: boolean) {
    this.link = ''
    return this.perform(backend.serverConfig.setNetwork(enabled), (next) => (this.config = next))
  }

  setCoordinator(enabled: boolean) {
    this.link = ''
    return this.perform(backend.serverConfig.setCoordinator(enabled), (next) => {
      this.config = next
      requestedCoordinator = enabled === next.coordinator ? undefined : enabled
    })
  }
}
