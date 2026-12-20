import { backend } from '$lib/api/backend'
import { getHostConnection } from '$lib/api/hostConnection.svelte'
import type { ServerConfigView } from '$lib/types/backend'
import { getErrorMessage } from '$lib/utils/client-error'

/** One settings page shares the network switch with the join confirmation. */
export class LocalService {
  config = $state.raw<ServerConfigView>()
  link = $state('')
  error = $state('')
  busy = $state(false)
  coordinator = $derived(this.config?.coordinator ?? false)
  networkDisabled = $derived(this.busy || !this.config?.writable || this.config.listenOverridden || this.coordinator)
  private revision = 0

  constructor() {
    $effect(() => {
      const listener = backend.serverConfig.onChanged(() => void this.refresh()).catch(() => undefined)
      return () => void listener.then((stop) => stop?.())
    })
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
  /** Resolves true only when the result was applied: not failed and not superseded. */
  async perform<T>(request: Promise<T>, apply?: (result: T) => void): Promise<boolean> {
    const current = ++this.revision
    this.busy = true
    this.error = ''
    try {
      const next = await request
      if (current !== this.revision) return false
      apply?.(next)
      return true
    } catch (cause) {
      if (current === this.revision) this.error = getErrorMessage(cause)
      return false
    } finally {
      if (current === this.revision) this.busy = false
    }
  }

  async refresh() {
    const current = this.revision
    const next = await backend.serverConfig.get().catch(() => undefined)
    if (next && !this.busy && current === this.revision) this.config = next
  }

  update(request: Promise<ServerConfigView>) {
    this.link = ''
    return this.perform(request, (next) => (this.config = next))
  }

  load() {
    return this.update(backend.serverConfig.get())
  }

  /** Resolves true only when the service's own config now reports the requested state. */
  async setNetwork(enabled: boolean): Promise<boolean> {
    const applied = await this.update(backend.serverConfig.setNetwork(enabled))
    return applied && this.config?.network === enabled
  }

  setCoordinator(enabled: boolean) {
    return this.update(backend.serverConfig.setCoordinator(enabled))
  }
}
