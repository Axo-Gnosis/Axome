import type { EffectiveSettingsPayload, MachineStatus } from '$lib/types/backend'
import { hostOf } from '$lib/utils/location'
import type { Carrier, CloseReason, ControlLink } from './carrier'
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
  onReconnected(): void
  /** Events may have been lost: re-read everything mirrored. Machine statuses follow on their own. */
  onResync(): void
  onLspDisconnected(folderPath: string): void
}

export interface HostClient extends HostStreams {
  readonly ready: Promise<void>
  statuses(): Record<string, MachineStatus>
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

  async function reconcile(
    path: string,
    intent: FolderIntent,
    targetGeneration: number,
    directWatch = false,
    claimOnly = false
  ): Promise<void> {
    while (active?.generation === targetGeneration && !disposed) {
      const revision = intent.revision
      if (!intent.claimed) {
        if (
          directWatch &&
          intent.dirs &&
          (intent.registeredGeneration !== targetGeneration || intent.watchedRevision !== revision)
        ) {
          const dirs = intent.dirs
          await rawRpc('files_watch_dirs', { folderPath: path, dirs }, targetGeneration)
          intent.registeredGeneration = targetGeneration
          if (!intent.claimed && intent.revision === revision && active?.generation === targetGeneration) {
            intent.watchedRevision = revision
            emitLocal('files-changed', { folder_path: path, dirs })
            return
          }
          continue
        }
        if (intent.registeredGeneration === targetGeneration) {
          await rawRpc('folder_release', { folderPath: path }, targetGeneration)
          intent.registeredGeneration = 0
          intent.watchedRevision = -1
          continue
        }
        return
      }
      if (intent.registeredGeneration !== targetGeneration) {
        await rawRpc('folder_claim', { folderPath: path }, targetGeneration)
        intent.registeredGeneration = targetGeneration
        intent.watchedRevision = -1
        if (!intent.claimed) continue // A release raced the admitted claim; undo it on this socket.
      }
      if (claimOnly) return
      if (intent.dirs && intent.watchedRevision !== intent.revision) {
        const dirs = intent.dirs
        await rawRpc('files_watch_dirs', { folderPath: path, dirs }, targetGeneration)
        if (intent.claimed && intent.revision === revision && active?.generation === targetGeneration) {
          intent.watchedRevision = revision
          emitLocal('files-changed', { folder_path: path, dirs })
        }
        continue
      }
      if (revision === intent.revision) return
    }
    throw new Error(DISCONNECTED)
  }

  function enqueue(
    path: string,
    intent: FolderIntent,
    targetGeneration: number,
    directWatch = false,
    claimOnly = false,
    release = false
  ): Promise<void> {
    const operation = intent.queue
      .catch(() => {})
      .then(async () => {
        if (release) {
          // Path RPCs can acquire host ownership without declaring a watch/claim here.
          // An explicit release must always await the host, including repeats and failed-release retries.
          await rawRpc('folder_release', { folderPath: path }, targetGeneration)
          intent.registeredGeneration = 0
          intent.watchedRevision = -1
        }
        await reconcile(path, intent, targetGeneration, directWatch, claimOnly)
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
  function restoreDeclarations(host: string | null, token: number, reconnected = false): void {
    clearTimeout(restores.get(host)?.timer)
    const restore: { timer?: ReturnType<typeof setTimeout> } = {}
    restores.set(host, restore)
    const current = () => active?.generation === token && restores.get(host) === restore
    const entries = () => [...folders].filter(([path]) => hostOf(path) === host)
    async function attempt(index: number) {
      if (!current()) return
      const claims = await Promise.allSettled(
        entries()
          .filter(([, intent]) => intent.claimed)
          .map(([path, intent]) => enqueue(path, intent, token, false, true))
      )
      if (!current()) return
      const watches = await Promise.allSettled(
        entries()
          .filter(([, intent]) => intent.dirs && (!intent.claimed || intent.registeredGeneration === token))
          .map(([path, intent]) => enqueue(path, intent, token, true))
      )
      if (!current()) return
      const failure = [...claims, ...watches].find((result) => result.status === 'rejected')
      if (failure) {
        console.error('Failed to restore folder declarations', host, failure.reason)
        restore.timer = setTimeout(
          () => void attempt(index + 1),
          reconnectDelays[Math.min(index, reconnectDelays.length - 1)]
        )
        return
      }
      restores.delete(host)
      if (reconnected) options.onReconnected()
    }
    void attempt(0)
  }

  function resetHosts() {
    for (const restore of restores.values()) clearTimeout(restore.timer)
    restores.clear()
    unreachable.clear()
    const hosts = [...statuses.keys()]
    statuses.clear()
    for (const host of hosts)
      emitLocal('machine-status', { host, status: { state: 'idle', lastError: null, route: null } })
  }

  function event(frame: EventFrame, token: number) {
    if (frame.type === 'resync') return options.onResync()
    if (frame.type === 'host') {
      dispatchHostEvent(frame.host ?? null, frame.event, emitLocal)
      return
    }
    const { host, status } = frame
    statuses.set(host, status)
    if (status.state === 'unreachable' && !unreachable.has(host)) {
      unreachable.add(host)
      streams.controlLost(token, host)
    } else if (status.state === 'connected' && unreachable.delete(host)) {
      for (const [path, intent] of folders) {
        if (hostOf(path) !== host) continue
        // Invalidate after any already-admitted work, before the next reconcile.
        intent.queue = intent.queue.then(() => {
          intent.registeredGeneration = 0
          intent.watchedRevision = -1
        })
      }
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
      void connect(false)
    }, delay)
  }

  /** `start` lets the desktop start a stopped local service: only when the user asked. */
  async function connect(start: boolean): Promise<void> {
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
        start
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
    options.onConnectionState('connected')
    if (disposed) return
    restoreDeclarations(null, token, everReady)
    for (const host of new Set([...folders.keys()].map(hostOf))) {
      if (host !== null) restoreDeclarations(host, token)
    }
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
    await enqueue(path, intent, token, change === 'watch', false, change === 'release')
  }

  options.onConnectionState('connecting')
  void connect(true)
  return {
    ready,
    statuses: () => Object.fromEntries(statuses),
    reconnect(start) {
      clearTimeout(timer)
      timer = undefined
      void connect(start)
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
    watchFile: streams.watchFile,
    startLsp: streams.startLsp,
    sendLsp: streams.sendLsp,
    stopLsp: streams.stopLsp,
    dispose
  }
}
