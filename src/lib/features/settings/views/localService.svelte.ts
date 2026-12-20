import { backend } from '$lib/api/backend'
import { getHostConnection } from '$lib/api/hostConnection.svelte'
import type { ServerConfigView } from '$lib/types/backend'
import { getErrorMessage } from '$lib/utils/client-error'

/** One settings page shares the network switch with the join confirmation. */
export class LocalService {
  config = $state.raw<ServerConfigView>()
  link = $state('')
  error = $state('')
  private pending = $state.raw<Promise<unknown>>()
  busy = $derived(!!this.pending)
  coordinator = $derived(this.config?.coordinator ?? false)
  networkDisabled = $derived(this.busy || !this.config?.writable || this.config.listenOverridden || this.coordinator)
  private revision = 0

  constructor() {
    $effect(() => {
      if (getHostConnection() === 'connected') return
      this.revision++
      this.pending = undefined
      this.link = ''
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
    this.pending = request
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
      if (current === this.revision) this.pending = undefined
    }
  }

  /** Use this same snapshot to decide whether the page should list coordinator members. */
  async refresh(): Promise<ServerConfigView | undefined> {
    // An overlapping config notice or Resync must not be dropped behind a local write.
    if (this.pending) await this.pending.catch(() => {})
    if (getHostConnection() !== 'connected') return
    if (!this.config) {
      await this.load()
      return this.config
    }
    const current = this.revision
    const next = await backend.serverConfig.get()
    if (!this.busy && current === this.revision) this.config = next
    return this.config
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
