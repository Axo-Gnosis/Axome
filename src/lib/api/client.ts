import type { EffectiveSettingsPayload, MachineStatus } from '$lib/types/backend'
import { hostOf } from '$lib/utils/location'
import type { Carrier, CloseReason, ConnectMode, ControlLink } from './carrier'
import { dispatchHostEvent, overlaySettings, qualifyReply, routeRequest } from './client.locations'
import {
  decodeControlMessage,
  DISCONNECTED,
  MAX_FRAME_BYTES,
  normalizeWireError,
  OUTCOME_UNKNOWN,
  SERVICE_QUIT,
  utf8ByteLength,
  type EventFrame
} from './client.protocol'
import { createStreams, type HostStreams } from './client.streams'

export type HostConnectionState = 'connecting' | 'connected' | 'reconnecting'
export type Unsubscribe = () => void

export interface HostClientOptions {
  onConnectionState(state: HostConnectionState): void
  /** Refresh all mirrors except hosts pending their own recovery (null is the local host). */
  onReconnected(pending: ReadonlySet<string | null>): void
  onResync(pending: ReadonlySet<string | null>): void
  onPeerDisconnected(host: string | null): void
  onPeerRecovered(host: string | null): void
  onLspDisconnected(folderPath: string): void
}

export interface HostClient extends HostStreams {
  readonly ready: Promise<void>
  statuses(): Record<string, MachineStatus>
  setInventory(ids: ReadonlySet<string>): void
  /** Retry the existing connection without adding any user actions to replay.
   * `start` (the user asked) lets the desktop start a stopped local service. */
  reconnect(start: boolean): void
  /** Location arguments route by their machine; `host` names the machine of a call with none.
   * A location on another machine than `host` is an error. */
  rpc<T>(method: string, params?: object, host?: string | null): Promise<T>
  subscribe<T>(event: string, handler: (payload: T) => void): Promise<Unsubscribe>
  claimFolder(folderPath: string): Promise<void>
  /** Drop this client's host resources scoped to a folder. */
  releaseFolder(folderPath: string): Promise<void>
  /** Watch exactly these directories of a folder; restored after every reconnect. */
  watchDirs(folderPath: string, dirs: string[]): Promise<void>
  dispose(): void
}

let registered: HostClient | undefined

export function registerHostClient(client: HostClient): void {
  registered = client
}

export function getHostClient(): HostClient {
  if (!registered) throw new Error('Host client is not registered')
  return registered
}

type Pending = {
  method: string
  host: string | null
  resolve(value: unknown): void
  reject(reason: unknown): void
}
type FolderIntent = {
  claimed: boolean
  dirs?: string[]
  revision: number
  watchedRevision: number
  registeredGeneration: number
  queue: Promise<void>
}

const MAX_PENDING = 256
const reconnectDelays = [1000, 2000, 4000, 8000, 16000, 30000]

export function createHostClient(carrier: Carrier, options: HostClientOptions): HostClient {
  const statuses = new Map<string, MachineStatus>()
  const unreachable = new Set<string>()
  let inventory: ReadonlySet<string> | undefined
  let earlyResync = false
  let connected = false
  const restores = new Map<string | null, { timer?: ReturnType<typeof setTimeout> }>()
  const listeners = new Map<string, Set<(payload: unknown) => void>>()
  const folders = new Map<string, FolderIntent>()
  const pending = new Map<number, Pending>()
  let nextId = 1
  let generation = 0
  let connecting = false
  let active: { link: ControlLink; generation: number } | null = null
  let timer: ReturnType<typeof setTimeout> | undefined
  let retries = 0
  let disposed = false
  let everReady = false
  const { promise: ready, resolve: readyResolve, reject: readyReject } = Promise.withResolvers<void>()

  function emitLocal(event: string, payload: unknown): void {
    if (disposed) return
    for (const handler of listeners.get(event) ?? []) {
      try {
        handler(payload)
      } catch (error) {
        console.error(`Host event listener failed: ${event}`, error)
      }
    }
  }

  async function rawRpc<T>(
    method: string,
    values: object,
    expectedGeneration?: number,
    explicitHost?: string | null
  ): Promise<T> {
    const connection = active
    if (!connection || (expectedGeneration !== undefined && connection.generation !== expectedGeneration)) {
      throw new Error(DISCONNECTED)
    }
    if (!Number.isSafeInteger(nextId)) throw new Error('RPC request ID exhausted')
    if (pending.size >= MAX_PENDING) throw new Error('Too many pending host requests')
    const id = nextId++
    const { host, params } = routeRequest(method, values, explicitHost)
    const body = JSON.stringify({ id, host: host ?? undefined, request: { method, params } })
    const byteLength = utf8ByteLength(body)
    if (byteLength > MAX_FRAME_BYTES) throw new Error('RPC request exceeds frame limit')
    if (connection.link.bufferedAmount() + byteLength > MAX_FRAME_BYTES)
      throw new Error('Control send buffer limit exceeded')
    const reply = Promise.withResolvers<unknown>()
    pending.set(id, { method, host, resolve: reply.resolve, reject: reply.reject })
    try {
      connection.link.send(body)
    } catch {
      lose(connection.generation)
    }
    const result = await reply.promise
    if (host === null) return result as T
    const qualified = qualifyReply(method, host, result)
    if (method === 'settings_get_effective') {
      const local = await rawRpc<EffectiveSettingsPayload>(method, { folderPath: null }, connection.generation)
      return overlaySettings(qualified as EffectiveSettingsPayload, local) as T
    }
    return qualified as T
  }

  const streams = createStreams({
    carrier,
    rpc: rawRpc,
    connectionId: (token) => (active?.generation === token ? active.link.connectionId : null),
    onLspDisconnected: options.onLspDisconnected,
    emitLocal
  })

  function folder(path: string): FolderIntent {
    let intent = folders.get(path)
    if (!intent) {
      intent = { claimed: false, revision: 0, watchedRevision: -1, registeredGeneration: 0, queue: Promise.resolve() }
      folders.set(path, intent)
    }
    return intent
  }

  // Each folder has one queue. Claims precede that folder's watch, including on reconnect.
  async function reconcile(path: string, intent: FolderIntent, token: number): Promise<void> {
    const current = () => active?.generation === token && folders.get(path) === intent
    while (current()) {
      const { claimed, dirs, revision } = intent
      const registered = intent.registeredGeneration === token
      if (claimed && !registered) {
        await rawRpc('folder_claim', { folderPath: path }, token)
        intent.registeredGeneration = token
        intent.watchedRevision = -1
      } else if (dirs && (!registered || intent.watchedRevision !== revision)) {
        await rawRpc('files_watch_dirs', { folderPath: path, dirs }, token)
        intent.registeredGeneration = token
        if (current() && intent.revision === revision) {
          intent.watchedRevision = revision
          emitLocal('files-changed', { folder_path: path, dirs })
        }
      } else if (!claimed && !dirs && registered) {
        // A release raced a claim already admitted on this socket.
        await rawRpc('folder_release', { folderPath: path }, token)
        intent.registeredGeneration = 0
        intent.watchedRevision = -1
      } else return
    }
    throw new Error(DISCONNECTED)
  }

  function enqueue(path: string, intent: FolderIntent, targetGeneration: number, release = false): Promise<void> {
    const operation = intent.queue
      .catch(() => {})
      .then(async () => {
        if (folders.get(path) !== intent) throw new Error(DISCONNECTED)
        if (release) {
          // Path RPCs can acquire host ownership without declaring a watch/claim here.
          // An explicit release must always await the host, including repeats and failed-release retries.
          await rawRpc('folder_release', { folderPath: path }, targetGeneration)
          intent.registeredGeneration = 0
          intent.watchedRevision = -1
        }
        await reconcile(path, intent, targetGeneration)
      })
    const settled = operation.catch(() => {})
    intent.queue = settled
    void settled.then(() => {
      // Retain one queue until its last operation settles: a queued release must not overtake a new claim.
      if (
        intent.queue === settled &&
        !intent.claimed &&
        !intent.dirs &&
        intent.registeredGeneration === 0 &&
        folders.get(path) === intent
      )
        folders.delete(path)
    })
    return operation
  }

  // A slow or offline machine must not hold up another host's recovery.
  function restoreDeclarations(host: string | null, token: number): void {
    clearTimeout(restores.get(host)?.timer)
    const restore: { timer?: ReturnType<typeof setTimeout> } = {}
    restores.set(host, restore)
    const current = () => active?.generation === token && restores.get(host) === restore
    const entries = () => [...folders].filter(([path]) => hostOf(path) === host)
    async function attempt(index: number) {
      if (!current()) return
      const results = await Promise.allSettled(entries().map(([path, intent]) => enqueue(path, intent, token)))
      if (!current()) return
      const failure = results.find((result) => result.status === 'rejected')
      // A new folder may have been selected while the previous claims were in flight.
      const incomplete = entries().some(
        ([, intent]) =>
          (intent.claimed && intent.registeredGeneration !== token) ||
          (intent.dirs && intent.watchedRevision !== intent.revision)
      )
      if (incomplete && failure) {
        console.error('Failed to restore folder declarations', host, failure.reason)
        restore.timer = setTimeout(
          () => void attempt(index + 1),
          reconnectDelays[Math.min(index, reconnectDelays.length - 1)]
        )
        return
      }
      if (incomplete) return void attempt(index)
      restores.delete(host)
      options.onPeerRecovered(host)
    }
    void attempt(0)
  }

  function resetHosts() {
    connected = false
    for (const restore of restores.values()) clearTimeout(restore.timer)
    restores.clear()
    unreachable.clear()
    const hosts = [...statuses.keys()]
    statuses.clear()
    for (const host of hosts)
      emitLocal('machine-status', { host, status: { state: 'idle', lastError: null, route: null } })
  }

  function peerLost(host: string, token: number) {
    if (unreachable.has(host)) return
    unreachable.add(host)
    clearTimeout(restores.get(host)?.timer)
    restores.delete(host)
    // Keep IDs reserved until the control reply arrives, but never publish a stale snapshot.
    for (const operation of pending.values()) {
      if (operation.host === host) operation.reject(new Error(OUTCOME_UNKNOWN))
    }
    // An admitted claim or watch may still resolve. Retain intent, not its old queue or registration.
    for (const [path, intent] of folders) {
      if (hostOf(path) !== host) continue
      if (!intent.claimed && !intent.dirs) folders.delete(path)
      else folders.set(path, { ...intent, registeredGeneration: 0, watchedRevision: -1, queue: Promise.resolve() })
    }
    options.onPeerDisconnected(host)
    streams.controlLost(token, host)
  }

  function setInventory(ids: ReadonlySet<string>) {
    const previous = inventory
    inventory = ids
    if (!active) return
    for (const host of new Set([...statuses.keys(), ...restores.keys()])) {
      if (host === null) continue
      if (!ids.has(host)) {
        statuses.delete(host)
        peerLost(host, active.generation)
      } else if (previous && !previous.has(host) && statuses.has(host)) {
        reportStatus(host, statuses.get(host)!, active.generation)
      }
    }
  }

  function pendingHosts() {
    return new Set([...unreachable, ...restores.keys()])
  }

  function event(frame: EventFrame, token: number) {
    if (frame.type === 'resync') {
      if (connected) options.onResync(pendingHosts())
      else earlyResync = true
      return
    }
    if (frame.type === 'host') {
      // Retiring a route cannot recall an already queued notice.
      if (frame.host == null || !inventory || inventory.has(frame.host))
        dispatchHostEvent(frame.host ?? null, frame.event, emitLocal)
      return
    }
    // A retained view may redial before the inventory reply includes the host again.
    const { host, status } = frame
    statuses.set(host, status)
    if (!inventory || inventory.has(host)) reportStatus(host, status, token)
  }

  function reportStatus(host: string, status: MachineStatus, token: number) {
    if (status.state !== 'connected') {
      peerLost(host, token)
      // A retired route won't retry. Confirm the ID is still listed before redialing.
      if (status.state === 'idle') return emitLocal('machines-changed', null)
    } else if (unreachable.delete(host)) {
      restoreDeclarations(host, token)
      streams.controlReady(token, host)
    }
    emitLocal('machine-status', { host, status })
  }

  function receive(text: string, token: number) {
    if (active?.generation !== token) return
    try {
      const frame = decodeControlMessage(text)
      if ('event' in frame) return event(frame.event, token)
      const operation = pending.get(frame.id)
      if (!operation) throw new Error('Unexpected control reply ID')
      if ('Err' in frame.response) {
        operation.reject(normalizeWireError(frame.response.Err, operation.host))
      } else {
        if (frame.response.Ok.method !== operation.method) throw new Error('Control reply method mismatch')
        operation.resolve(frame.response.Ok.params)
      }
      pending.delete(frame.id)
    } catch (error) {
      console.error('Control protocol error', error)
      lose(token)
    }
  }

  function lose(token: number, reason?: CloseReason): void {
    if (disposed || generation !== token || (!connecting && !active)) return
    const previous = active
    active = null
    connecting = false
    if (previous) streams.controlLost(token)
    resetHosts()
    rejectPending(reason)
    previous?.link.close()
    options.onConnectionState('reconnecting')
    if (disposed || connecting) return
    const delay = reconnectDelays[Math.min(retries++, reconnectDelays.length - 1)]
    timer = setTimeout(() => {
      timer = undefined
      void connect('discover')
    }, delay)
  }

  async function connect(mode: ConnectMode): Promise<void> {
    if (disposed || active || connecting) return
    connecting = true
    const token = ++generation
    const early: string[] = []
    let link: ControlLink
    try {
      link = await carrier.openControl(
        {
          text(message) {
            if (generation !== token || disposed) return
            if (connecting) early.push(message)
            else receive(message, token)
          },
          close: (reason) => lose(token, reason)
        },
        mode
      )
    } catch {
      lose(token)
      return
    }
    if (disposed || generation !== token || !connecting) return link.close()
    connecting = false
    active = { link, generation: token }
    retries = 0
    streams.controlReady(token)
    for (const message of early) receive(message, token)
    if (active?.generation !== token) return
    for (const host of new Set([...folders.keys()].map(hostOf))) {
      if (restores.has(host) || (host !== null && unreachable.has(host))) continue
      if (host !== null && inventory && !inventory.has(host)) peerLost(host, token)
      else {
        options.onPeerDisconnected(host)
        restoreDeclarations(host, token)
      }
    }
    connected = true
    options.onConnectionState('connected')
    if (active?.generation !== token) return
    if (everReady) options.onReconnected(pendingHosts())
    else if (earlyResync) options.onResync(pendingHosts())
    earlyResync = false
    everReady = true
    readyResolve()
  }

  function rejectPending(closed?: CloseReason): void {
    const reason = new Error(closed === 'quit' ? SERVICE_QUIT : OUTCOME_UNKNOWN)
    for (const operation of pending.values()) operation.reject(reason)
    pending.clear()
  }

  function dispose(): void {
    if (disposed) return
    disposed = true
    clearTimeout(timer)
    resetHosts()
    const old = active?.link
    active = null
    streams.dispose()
    old?.close()
    rejectPending()
    if (!everReady) readyReject(new Error(DISCONNECTED))
    folders.clear()
    listeners.clear()
  }

  function subscribe<T>(event: string, handler: (payload: T) => void): Promise<() => void> {
    if (disposed) return Promise.reject(new Error(DISCONNECTED))
    let handlers = listeners.get(event)
    if (!handlers) {
      handlers = new Set()
      listeners.set(event, handlers)
    }
    const listener = handler as (payload: unknown) => void
    handlers.add(listener)
    let removed = false
    return Promise.resolve(() => {
      if (removed) return
      removed = true
      handlers.delete(listener)
      if (!handlers.size) listeners.delete(event)
    })
  }

  /** Record the folder intent first: reconnects restore intents, not individual requests. */
  async function declare(path: string, change: 'claim' | 'release' | 'watch', dirs?: string[]): Promise<void> {
    const intent = folder(path)
    intent.revision++
    if (change === 'claim') intent.claimed = true
    if (change === 'release') {
      intent.claimed = false
      intent.dirs = undefined
    }
    if (change === 'watch') intent.dirs = dirs?.slice()
    const token = active?.generation
    if (token === undefined) {
      if (!intent.claimed && !intent.dirs && folders.get(path) === intent) folders.delete(path)
      throw new Error(DISCONNECTED)
    }
    await enqueue(path, intent, token, change === 'release')
  }

  options.onConnectionState('connecting')
  void connect('bootstrap')
  return {
    ready,
    statuses: () => Object.fromEntries([...statuses].filter(([host]) => !inventory || inventory.has(host))),
    setInventory,
    reconnect(start) {
      clearTimeout(timer)
      timer = undefined
      void connect(start ? 'retry' : 'discover')
    },
    rpc: (method, params = {}, host) => rawRpc(method, params, undefined, host),
    subscribe,
    claimFolder: (folderPath) => declare(folderPath, 'claim'),
    releaseFolder: (folderPath) => declare(folderPath, 'release'),
    watchDirs: (folderPath, dirs) => declare(folderPath, 'watch', dirs),
    readFile: streams.readFile,
    readFileBytes: streams.readFileBytes,
    cancelFileRead: streams.cancelFileRead,
    startShell: streams.startShell,
    startTask: streams.startTask,
    attachPty: streams.attachPty,
    attachChat: streams.attachChat,
    attachBoard: streams.attachBoard,
    watchFile: streams.watchFile,
    startLsp: streams.startLsp,
    sendLsp: streams.sendLsp,
    stopLsp: streams.stopLsp,
    dispose
  }
}
