import { hostOf } from '$lib/utils/location'
import type { Carrier, StreamLink } from './carrier'
import { routeOpen, type Owners } from './client.locations'
import type { ChatEvent, FileContent, LspEvent, PtyEvent, TerminalIdentity } from '$lib/types/backend'
import type {
  ChatSinks,
  ChatStreamRequest,
  FileWatchRequest,
  FileWatchSinks,
  HostTransport,
  LspStreamRequest,
  PtyAttachRequest,
  PtyCursor,
  PtySinks,
  PtyStreamHandle,
  PtyStreamRequest,
  ShellStreamRequest,
  StreamHandle,
  TaskStreamRequest
} from './transport'
import { EMPTY_PTY_CURSOR } from './transport'
import { FileAssembly, MAX_FILE_BYTES, type FileBytes, type FileReadRequest } from './client.files'
import { utf8ByteLength, DISCONNECTED, MAX_FRAME_BYTES, normalizeWireError, OUTCOME_UNKNOWN } from './client.protocol'

const MAX_OPEN_BYTES = 64 * 1024
const disconnected = () => new Error(OUTCOME_UNKNOWN)
const cancelled = () => new Error('Invalid argument: File read cancelled')
const ptyDetached = () => new DOMException('Terminal view detached', 'AbortError')
const encoder = new TextEncoder()
const decoder = new TextDecoder('utf-8', { fatal: true })
const fileTextDecoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true })

type Open = Record<string, unknown>
type LiveSocket = {
  generation: number
  send(body: Uint8Array, tag: 0 | 1): Promise<void>
  close(): void
  closed: Promise<void>
}
type Frame = { tag: 0 | 1; body: Uint8Array }
type Rpc = <T>(method: string, params: object, generation?: number) => Promise<T>

type StreamsOptions = {
  rpc: Rpc
  owners: Owners
  carrier: Carrier
  connectionId(generation: number): string | null
  onLspDisconnected: (folderPath: string) => void
  emitLocal: (event: string, payload: unknown) => void
}

function checkedInteger(value: unknown, name: string): number {
  if (!Number.isSafeInteger(value) || (value as number) < 0) throw new Error(`Invalid ${name}`)
  return value as number
}

/** Decode a full tagged PTY output frame without copying its output bytes. */
function parsePtyRaw(frame: Uint8Array, expectedOffset: number): Uint8Array {
  if (frame[0] !== 1 || frame.length < 9 || frame.length - 1 > MAX_FRAME_BYTES) {
    throw new Error('Invalid PTY output frame')
  }
  const offset = new DataView(frame.buffer, frame.byteOffset + 1, 8).getBigUint64(0, false)
  if (offset > BigInt(Number.MAX_SAFE_INTEGER) || Number(offset) !== checkedInteger(expectedOffset, 'PTY cursor')) {
    throw new Error('Non-contiguous PTY output offset')
  }
  if (frame.length - 9 > Number.MAX_SAFE_INTEGER - expectedOffset) throw new Error('PTY output cursor overflow')
  return frame.subarray(9)
}

function jsonFrame(value: object): Uint8Array {
  const body = encoder.encode(JSON.stringify(value))
  if (body.length > MAX_FRAME_BYTES) throw new Error('Stream frame exceeds protocol limit')
  return body
}

/** Register the owner synchronously. The pipe can deliver output (even EOF)
 * before its stream ID has made the round trip. */
async function connect(
  options: StreamsOptions,
  open: Open,
  generation: number | undefined,
  onFrame: (frame: Frame) => void,
  onClose: (error: Error) => void,
  onCreated: (socket: LiveSocket) => void
): Promise<LiveSocket> {
  if (generation === undefined) throw disconnected()
  const id = options.connectionId(generation)
  if (id === null) throw disconnected()
  const routed = routeOpen(open, options.owners)
  const closed = Promise.withResolvers<void>()
  const opened = Promise.withResolvers<LiveSocket>()
  const timeout = setTimeout(() => fail(new Error('Stream open timed out')), 30_000)
  let link: StreamLink | undefined
  let active = true
  function close() {
    fail(new Error('Stream socket closed'))
  }
  function fail(error: unknown) {
    if (!active) return
    active = false
    clearTimeout(timeout)
    link?.close()
    closed.resolve()
    const reason = error instanceof Error ? error : new Error(String(error))
    opened.reject(reason)
    onClose(reason)
  }
  const live: LiveSocket = {
    generation,
    close,
    closed: closed.promise,
    async send(body, tag) {
      if (body.length > MAX_FRAME_BYTES) throw new Error('Stream send exceeds protocol byte budget')
      if (!link) await opened.promise
      if (!link || !active) throw disconnected()
      const frame = new Uint8Array(body.length + 1)
      frame[0] = tag
      frame.set(body, 1)
      await link.send(frame)
    }
  }
  onCreated(live)
  function frame(bytes: Uint8Array) {
    if (!active) return
    try {
      if (bytes.length < 1 || bytes.length - 1 > MAX_FRAME_BYTES || (bytes[0] !== 0 && bytes[0] !== 1)) {
        throw new Error('Invalid stream frame')
      }
      onFrame({ tag: bytes[0], body: bytes.subarray(1) })
    } catch (error) {
      fail(error)
    }
  }
  try {
    const json = JSON.stringify(routed)
    if (utf8ByteLength(json) > MAX_OPEN_BYTES) throw new Error('Stream Open exceeds protocol limit')
    void options.carrier.openStream(id, json, { frame, close }).then((stream) => {
      clearTimeout(timeout)
      if (!active) return stream.close()
      link = stream
      opened.resolve(live)
    }, fail)
  } catch (error) {
    fail(error)
  }
  return opened.promise
}

type PtyOwner = {
  runId: string
  folderPath: string
  identity: TerminalIdentity
  disposed: boolean
  socket: LiveSocket | null
  generation: number | undefined
  cursor: PtyCursor
  pendingSize: { cols: number; rows: number } | null
  canConnect: boolean
  synced: boolean
  reconnecting: boolean
  terminal: boolean
  retry: ReturnType<typeof setTimeout> | undefined
  attempts: number
  sinks: PtySinks
  pendingReplay: PromiseWithResolvers<void> | null
}

type ChatOwner = {
  attachId: string
  folderPath: string
  sessionId: string
  disposed: boolean
  socket: LiveSocket | null
  generation: number | undefined
  terminal: boolean
  retry: ReturnType<typeof setTimeout> | undefined
  attempts: number
  sinks: ChatSinks
  pendingStartup: PromiseWithResolvers<void>
}

type LspOwner = {
  sessionId: string
  folderPath: string
  disposed: boolean
  exited: boolean
  socket: LiveSocket | null
  generation: number | undefined
  submitted: boolean
  startup: Promise<void>
  stopPromise: Promise<void> | null
  readyFrame: PromiseWithResolvers<void>
  sinks: { onEvent: (event: LspEvent) => void }
  rejectStartup: (error: Error) => void
}

type FileOwner = {
  requestId: string
  projectPath: string
  filePath: string
  version: string
  size: number
  socket: LiveSocket | null
  assembly: FileAssembly | null
  cancelled: boolean
  done: boolean
  resolve: (value: FileBytes) => void
  reject: (reason: unknown) => void
  finished: PromiseWithResolvers<void>
}

type WatchOwner = {
  projectPath: string
  filePath: string
  socket: LiveSocket | null
  sinks: FileWatchSinks
  ready: PromiseWithResolvers<void>
  registered: boolean
}

export interface Streams {
  call<T>(method: string, params: object): Promise<T> | undefined
  /** Binary-safe project file read sharing the text facade's queue, slots, and cancellation by request ID. */
  readFileBytes(request: FileReadRequest): Promise<FileBytes>
  openStream: HostTransport['openStream']
  controlLost(generation: number, host?: string): void
  controlReady(generation: number, host?: string): void
  dispose(): void
}

export function createStreams(options: StreamsOptions): Streams {
  const { runHosts, lspHosts } = options.owners
  const offline = new Set<string>()
  const ptys = new Set<PtyOwner>()
  const chats = new Map<string, ChatOwner>()
  const lsps = new Map<string, LspOwner>()
  const stoppedLsps = new Map<string, Promise<void>>()
  const files = new Map<string, FileOwner>()
  const queue: FileOwner[] = []
  const watches = new Set<WatchOwner>()
  let slots = 0
  let currentGeneration: number | undefined
  let notifyingLoss = false
  let disposed = false

  async function sendPtyDimensions(owner: PtyOwner): Promise<void> {
    const { socket, pendingSize } = owner
    if (!pendingSize || !socket || !owner.synced || owner.generation !== currentGeneration) return
    owner.pendingSize = null
    try {
      await socket.send(jsonFrame({ kind: 'resize', ...pendingSize }), 0)
    } catch (error) {
      if (owner.socket === socket) {
        owner.pendingSize ??= pendingSize
        socket.close()
      }
      throw error
    }
  }

  function reconnecting(owner: PtyOwner) {
    if (owner.disposed || owner.terminal || owner.reconnecting) return
    owner.reconnecting = true
    options.emitLocal('run-status', { runId: owner.runId, state: 'reconnecting' })
  }

  function connectPty(owner: PtyOwner): void {
    if (!owner.canConnect || owner.disposed || owner.terminal || owner.socket || currentGeneration === undefined) return
    let created: LiveSocket | null = null
    // Every connection opens only an attachment, never repeats the start RPC.
    void connect(
      options,
      {
        kind: 'pty',
        run_id: owner.runId,
        folder_path: owner.folderPath,
        terminal: owner.identity,
        cursor: owner.cursor
      },
      currentGeneration,
      ({ tag, body }) => {
        if (owner.disposed || owner.terminal || owner.socket !== created || owner.generation !== currentGeneration)
          return
        if (tag === 1) {
          const full = new Uint8Array(body.buffer, body.byteOffset - 1, body.byteLength + 1)
          const start_offset = owner.cursor.output_offset
          if (!owner.cursor.incarnation) throw new Error('PTY output arrived before replay reset')
          const bytes = parsePtyRaw(full, start_offset)
          if (owner.sinks.onReplay({ kind: 'output', start_offset, bytes })) {
            owner.cursor = { ...owner.cursor, output_offset: start_offset + bytes.length }
          }
          return
        }
        const frame = JSON.parse(decoder.decode(body)) as {
          kind: string
          sequence?: number
          event?: PtyEvent
          cursor?: PtyCursor
          lost_bytes?: number
          error?: unknown
        }
        if (frame.kind === 'closed') {
          owner.terminal = true
          const error = normalizeWireError(frame.error, hostOf(owner.folderPath))
          owner.pendingReplay?.reject(error)
          owner.socket?.close()
          owner.sinks.onReplay({
            kind: 'closed',
            message: error instanceof Error ? error.message : String(error.message ?? error.kind)
          })
          return
        }
        if (frame.kind === 'reset') {
          const cursor = frame.cursor
          if (!cursor || typeof cursor.incarnation !== 'string' || !cursor.incarnation || cursor.event_sequence !== 0) {
            throw new Error('Invalid PTY reset cursor')
          }
          checkedInteger(cursor.output_offset, 'PTY reset offset')
          const lost_bytes = checkedInteger(frame.lost_bytes, 'PTY gap')
          if (owner.sinks.onReplay({ kind: 'reset', cursor, lost_bytes })) owner.cursor = cursor
          return
        }
        if (frame.kind !== 'event' || frame.event?.run_id !== owner.runId) throw new Error('Invalid PTY event')
        const event = frame.event
        const sequence = checkedInteger(frame.sequence, 'PTY event sequence')
        if (event.type === 'synced') {
          if (!owner.sinks.onReplay({ kind: 'event', sequence, event })) return
          const exited = event.exited === true
          owner.synced = !exited
          if (owner.reconnecting) {
            owner.reconnecting = false
            options.emitLocal('run-status', { runId: owner.runId, state: 'connected' })
          }
          owner.attempts = 0
          owner.pendingReplay?.resolve()
          if (exited) {
            owner.terminal = true
            owner.socket?.close()
          } else {
            void sendPtyDimensions(owner).catch(() => {})
          }
        } else if (sequence > owner.cursor.event_sequence) {
          if (!owner.sinks.onReplay({ kind: 'event', sequence, event })) return
          owner.cursor = { ...owner.cursor, event_sequence: sequence }
          if (event.type === 'exit' && owner.synced) {
            owner.terminal = true
            owner.socket?.close()
          }
        }
      },
      () => {
        if (owner.socket !== created) return
        owner.socket = null
        owner.synced = false
        reconnecting(owner)
        schedulePty(owner)
      },
      (socket) => {
        created = socket
        owner.socket = socket
        owner.generation = socket.generation
      }
    ).catch(() => schedulePty(owner))
  }

  function schedulePty(owner: PtyOwner): void {
    if (
      owner.retry ||
      !owner.canConnect ||
      owner.disposed ||
      owner.terminal ||
      owner.socket ||
      offline.has(hostOf(owner.folderPath) ?? '') ||
      currentGeneration === undefined
    )
      return
    const seconds = Math.min(2 ** owner.attempts++, 30)
    owner.retry = setTimeout(() => {
      owner.retry = undefined
      connectPty(owner)
    }, seconds * 1000)
  }

  function openPty(request: ShellStreamRequest | TaskStreamRequest, sinks: PtySinks): PtyStreamHandle {
    const { viewId: _viewId, ...params } = request.params
    const terminal: TerminalIdentity =
      'preset' in params ? { type: 'shell', preset: params.preset } : { type: 'task', taskId: params.taskId }
    // Only an explicit start sends this RPC. The daemon does not take a native view ID.
    const started = options.rpc<void>(request.method, params)
    return attachPty({ ...params, terminal, cursor: EMPTY_PTY_CURSOR }, sinks, started)
  }

  function attachPty(
    { runId, folderPath, terminal, cursor, cols, rows }: Omit<PtyAttachRequest['params'], 'viewId'>,
    sinks: PtySinks,
    started = Promise.resolve()
  ): PtyStreamHandle {
    runHosts.set(runId, hostOf(folderPath))
    const owner: PtyOwner = {
      runId,
      folderPath,
      identity: terminal,
      disposed: false,
      socket: null,
      generation: undefined,
      cursor,
      pendingSize: { cols, rows },
      canConnect: false,
      synced: false,
      reconnecting: false,
      terminal: false,
      retry: undefined,
      attempts: 0,
      sinks,
      pendingReplay: null
    }
    ptys.add(owner)
    const ready = started.then(async () => {
      if (owner.disposed) throw ptyDetached()
      owner.canConnect = true
      const attached = Promise.withResolvers<void>()
      owner.pendingReplay = attached
      connectPty(owner)
      try {
        await attached.promise
      } finally {
        owner.pendingReplay = null
      }
    })
    return {
      ready,
      started,
      write(data) {
        if (
          owner.disposed ||
          owner.terminal ||
          !owner.socket ||
          !owner.synced ||
          owner.generation !== currentGeneration
        )
          return Promise.reject(disconnected())
        return owner.socket.send(data, 1)
      },
      resize(cols, rows) {
        if (owner.disposed || owner.terminal) return Promise.resolve()
        owner.pendingSize = { cols, rows }
        return sendPtyDimensions(owner)
      },
      dispose: () => disposePty(owner)
    }
  }

  function disposePty(owner: PtyOwner): void {
    if (owner.disposed) return
    owner.disposed = true
    owner.pendingReplay?.reject(ptyDetached())
    clearTimeout(owner.retry)
    owner.socket?.close()
    ptys.delete(owner)
    if (![...ptys].some((other) => other.runId === owner.runId)) runHosts.delete(owner.runId)
  }

  function attachChat(owner: ChatOwner): Promise<void> {
    let created: LiveSocket | null = null
    return connect(
      options,
      { kind: 'chat', attach_id: owner.attachId, folder_path: owner.folderPath, session_id: owner.sessionId },
      currentGeneration,
      ({ tag, body }) => {
        if (owner.disposed || owner.terminal || owner.socket !== created || owner.generation !== currentGeneration)
          return
        if (tag !== 0) throw new Error('Invalid chat stream frame')
        const frame = JSON.parse(decoder.decode(body)) as {
          kind: string
          event?: ChatEvent
          error?: unknown
        }
        if (frame.kind === 'closed') {
          owner.terminal = true
          const error = normalizeWireError(frame.error, hostOf(owner.folderPath))
          owner.pendingStartup.resolve()
          owner.sinks.onEvent({
            type: 'closed',
            message: error instanceof Error ? error.message : String(error.message ?? error.kind),
            missing:
              typeof frame.error === 'object' &&
              frame.error !== null &&
              'kind' in frame.error &&
              frame.error.kind === 'not_found'
          })
          owner.socket?.close()
          return
        }
        if (frame.kind !== 'event' || !frame.event) throw new Error('Invalid chat event')
        if (frame.event.type === 'snapshot') {
          owner.attempts = 0
          owner.pendingStartup.resolve()
        } else if (frame.event.type === 'closed') {
          owner.terminal = true
          owner.pendingStartup.resolve()
        }
        owner.sinks.onEvent(frame.event)
        if (owner.terminal) owner.socket?.close()
      },
      () => {
        if (owner.socket !== created) return
        owner.socket = null
        if (owner.disposed || disposed) owner.pendingStartup.resolve()
        else if (!owner.terminal) {
          owner.sinks.onEvent({ type: 'reconnecting' })
          scheduleChat(owner)
        }
      },
      (socket) => {
        created = socket
        owner.socket = socket
        owner.generation = socket.generation
      }
    ).then((socket) => {
      if (owner.disposed || owner.terminal || owner.socket !== socket || socket.generation !== currentGeneration)
        socket.close()
    })
  }

  function scheduleChat(owner: ChatOwner): void {
    if (owner.socket || offline.has(hostOf(owner.folderPath) ?? '')) return
    if (owner.retry || owner.disposed || owner.terminal || currentGeneration === undefined) return
    const seconds = Math.min(2 ** owner.attempts++, 30)
    owner.retry = setTimeout(() => {
      owner.retry = undefined
      if (!owner.disposed && !owner.terminal && currentGeneration !== undefined)
        void attachChat(owner).catch(() => scheduleChat(owner))
    }, seconds * 1000)
  }

  function openChat(request: ChatStreamRequest, sinks: ChatSinks): StreamHandle<void> {
    const owner: ChatOwner = {
      ...request.params,
      disposed: false,
      socket: null,
      generation: undefined,
      terminal: false,
      retry: undefined,
      attempts: 0,
      sinks,
      pendingStartup: Promise.withResolvers<void>()
    }
    const replaced = chats.get(owner.attachId)
    if (replaced) {
      replaced.disposed = true
      replaced.pendingStartup.resolve()
      clearTimeout(replaced.retry)
      replaced.socket?.close()
    }
    chats.set(owner.attachId, owner)
    if (currentGeneration !== undefined) void attachChat(owner).catch(() => scheduleChat(owner))
    else sinks.onEvent({ type: 'reconnecting' })
    return {
      ready: owner.pendingStartup.promise,
      dispose() {
        if (owner.disposed) return
        owner.disposed = true
        owner.pendingStartup.resolve()
        clearTimeout(owner.retry)
        owner.socket?.close()
        if (chats.get(owner.attachId) === owner) chats.delete(owner.attachId)
      }
    }
  }

  function lostLsp(owner: LspOwner, error: Error, closeSocket = true): void {
    if (owner.disposed || owner.exited || disposed) return
    owner.exited = true
    owner.readyFrame.reject(error)
    owner.rejectStartup(error)
    // Recovery must record the folder before an exit listener can dispose the stream.
    try {
      options.onLspDisconnected(owner.folderPath)
    } catch (callbackError) {
      console.error('LSP disconnect listener failed', callbackError)
    }
    if (!owner.disposed && !disposed) {
      try {
        owner.sinks.onEvent({ type: 'exit', session_id: owner.sessionId, code: null })
      } catch (callbackError) {
        console.error('LSP exit listener failed', callbackError)
      }
    }
    if (closeSocket) owner.socket?.close()
  }

  function stopLsp(owner: LspOwner): Promise<void> {
    if (owner.stopPromise) return owner.stopPromise
    owner.disposed = true
    owner.stopPromise = (async () => {
      try {
        if (!owner.submitted) {
          owner.readyFrame.reject(new Error('LSP stream disposed before startup'))
          owner.rejectStartup(new Error('LSP stream disposed before startup'))
          if (notifyingLoss) await Promise.resolve()
          return
        }
        const started = await owner.startup.then(
          () => true,
          () => false
        )
        if (
          started &&
          owner.socket &&
          owner.generation !== undefined &&
          owner.generation === currentGeneration &&
          !owner.exited
        ) {
          await options.rpc<void>('lsp_stop', { sessionId: owner.sessionId }, owner.generation)
        }
      } finally {
        owner.socket?.close()
        await owner.socket?.closed
        if (lsps.get(owner.sessionId) === owner) {
          lsps.delete(owner.sessionId)
          lspHosts.delete(owner.sessionId)
        }
      }
    })()
    stoppedLsps.set(owner.sessionId, owner.stopPromise)
    void owner.stopPromise.catch(() => {})
    return owner.stopPromise
  }

  function openLsp(request: LspStreamRequest, sinks: { onEvent: (event: LspEvent) => void }): StreamHandle<void> {
    const { sessionId, folderPath } = request.params
    if (disposed) throw new Error(DISCONNECTED)
    if (lsps.has(sessionId)) throw new Error('LSP session id already in use')
    stoppedLsps.delete(sessionId)
    const frame = Promise.withResolvers<void>()
    void frame.promise.catch(() => {})
    const started = Promise.withResolvers<void>()
    const owner: LspOwner = {
      sessionId,
      folderPath,
      disposed: false,
      exited: false,
      submitted: false,
      socket: null,
      generation: undefined,
      startup: started.promise,
      stopPromise: null,
      readyFrame: frame,
      sinks,
      rejectStartup: started.reject
    }
    // The stream opens by ID alone, before the start RPC.
    lspHosts.set(sessionId, hostOf(folderPath))
    lsps.set(sessionId, owner)
    const handle: StreamHandle<void> = {
      ready: started.promise,
      dispose() {
        if (!owner.disposed) void stopLsp(owner)
      }
    }
    if (currentGeneration === undefined) {
      // A model can attach while the control connection is down. Keep its original
      // rejected handle, but let recovery rebuild its definition after reconnect.
      lostLsp(owner, disconnected())
      return handle
    }
    void connect(
      options,
      { kind: 'lsp', session_id: sessionId },
      currentGeneration,
      ({ tag, body }) => {
        if (tag !== 0) throw new Error('Invalid LSP stream frame')
        const message = JSON.parse(decoder.decode(body)) as { kind: string; event?: LspEvent }
        if (message.kind === 'ready') {
          frame.resolve()
          return
        }
        if (message.kind !== 'event' || !message.event) throw new Error('Invalid LSP event')
        if (message.event.type === 'exit') {
          owner.exited = true
          if (!owner.disposed) sinks.onEvent(message.event)
          frame.reject(new Error('LSP exited before startup completed'))
          owner.socket?.close()
        } else if (!owner.disposed && !owner.exited) sinks.onEvent(message.event)
      },
      (error) => {
        if (owner.disposed) {
          frame.reject(error)
          started.reject(error)
        } else lostLsp(owner, error)
      },
      (socket) => {
        owner.socket = socket
        owner.generation = socket.generation
      }
    )
      .then(async (socket) => {
        owner.socket = socket
        owner.generation = socket.generation
        await frame.promise
        if (owner.exited || owner.disposed) throw disconnected()
        owner.submitted = true
        await options.rpc<void>(request.method, request.params, socket.generation)
        started.resolve()
        if (owner.disposed) void stopLsp(owner)
      })
      .catch((error) => {
        started.reject(error)
        if (owner.disposed) owner.socket?.close()
        else if (!owner.exited && owner.socket) {
          // A server refusal is not an unexpected socket loss; relinquish its lease.
          owner.disposed = true
          owner.socket.close()
          if (lsps.get(owner.sessionId) === owner) {
            lsps.delete(owner.sessionId)
            lspHosts.delete(owner.sessionId)
          }
        } else if (!owner.exited) lostLsp(owner, error instanceof Error ? error : new Error(String(error)))
      })
    return handle
  }

  function rejectFile(owner: FileOwner, error: unknown): void {
    if (owner.done) return
    owner.done = true
    owner.reject(error)
    owner.finished.resolve()
    owner.socket?.close()
  }

  function pumpFiles(): void {
    while (!disposed && slots < 2 && queue.length) {
      const owner = queue.shift()!
      if (owner.done) continue
      slots++
      void runFile(owner).finally(() => {
        slots--
        if (files.get(owner.requestId) === owner) files.delete(owner.requestId)
        pumpFiles()
      })
    }
  }

  async function runFile(owner: FileOwner): Promise<void> {
    try {
      if (owner.cancelled || owner.done) return
      options.emitLocal('file-read-progress', {
        requestId: owner.requestId,
        folderPath: owner.projectPath,
        filePath: owner.filePath,
        bytes: 0,
        total: owner.size
      })
      const socket = await connect(
        options,
        {
          kind: 'file_read',
          project_path: owner.projectPath,
          file_path: owner.filePath,
          version: owner.version
        },
        currentGeneration,
        ({ tag, body }) => {
          if (owner.cancelled || owner.done) return
          if (owner.assembly?.isComplete) throw new Error('Unexpected file frame after completion')
          if (tag === 1) {
            const assembly = (owner.assembly ??= new FileAssembly(owner.size))
            assembly.append(body)
            options.emitLocal('file-read-progress', {
              requestId: owner.requestId,
              folderPath: owner.projectPath,
              filePath: owner.filePath,
              bytes: assembly.bytesReceived,
              total: owner.size
            })
            return
          }
          const message = JSON.parse(decoder.decode(body)) as { kind: string; version?: string; error?: unknown }
          if (message.kind === 'error') {
            rejectFile(owner, normalizeWireError(message.error, hostOf(owner.projectPath)))
            return
          }
          if (message.kind !== 'complete' || typeof message.version !== 'string')
            throw new Error('Invalid file read terminal frame')
          if (!owner.assembly && owner.size !== 0) throw new Error('File read completed before receiving bytes')
          const assembly = (owner.assembly ??= new FileAssembly(owner.size))
          // Marks completion synchronously, before normal server Close can arrive during digest.
          owner.finished.resolve()
          void assembly
            .complete(message.version)
            .then(owner.resolve, owner.reject)
            .finally(() => {
              owner.done = true
            })
        },
        (error) => {
          if (!owner.assembly?.isComplete)
            rejectFile(
              owner,
              error.message === 'Stream socket closed' ? new Error('File read closed before completion') : error
            )
          else if (error.message !== 'Stream socket closed') rejectFile(owner, error)
        },
        (socket) => {
          owner.socket = socket
        }
      )
      owner.socket = socket
      if (owner.cancelled || owner.done) socket.close()
      // The socket remains open until the terminal frame, or cancellation. The slot is held through native digest.
      await owner.finished.promise
    } catch (error) {
      // A short pipe read can deliver Complete and EOF before open resolves.
      // Its digest, not the opening promise, now owns the result.
      if (!owner.assembly?.isComplete) rejectFile(owner, error)
    } finally {
      await owner.assembly?.settled
      owner.socket?.close()
    }
  }

  function readFile(params: object): Promise<FileBytes> {
    const { requestId, projectPath, filePath, version, size } = params as Record<string, unknown>
    if (
      typeof requestId !== 'string' ||
      encoder.encode(requestId).length === 0 ||
      encoder.encode(requestId).length > 128
    ) {
      return Promise.reject(new Error('Invalid argument: Invalid file-read request id'))
    }
    if (files.has(requestId)) return Promise.reject(new Error('File-read request id already in use'))
    if (disposed || currentGeneration === undefined) return Promise.reject(new Error(DISCONNECTED))
    if (!Number.isSafeInteger(size) || (size as number) < 0 || (size as number) > MAX_FILE_BYTES) {
      return Promise.reject(new Error('Invalid argument: Invalid approved file size'))
    }
    if (typeof projectPath !== 'string' || typeof filePath !== 'string' || typeof version !== 'string') {
      return Promise.reject(new Error('Invalid argument: Invalid file read arguments'))
    }
    const result = Promise.withResolvers<FileBytes>()
    const owner: FileOwner = {
      requestId,
      projectPath,
      filePath,
      version,
      size: size as number,
      socket: null,
      assembly: null,
      cancelled: false,
      done: false,
      resolve: result.resolve,
      reject: result.reject,
      finished: Promise.withResolvers<void>()
    }
    files.set(requestId, owner)
    queue.push(owner)
    pumpFiles()
    return result.promise
  }

  function call<T>(method: string, params: object): Promise<T> | undefined {
    if (disposed) return Promise.reject(new Error(DISCONNECTED))
    if (method === 'file_read_stream')
      return readFile(params).then(({ bytes, version }): FileContent => ({
        content: fileTextDecoder.decode(bytes),
        version
      })) as unknown as Promise<T>
    if (method === 'file_read_stream_cancel') {
      const { requestId } = params as { requestId: string }
      const owner = files.get(requestId)
      if (owner) {
        if (!owner.cancelled && !owner.done) {
          owner.cancelled = true
          owner.assembly?.cancel()
          rejectFile(owner, cancelled())
          if (!owner.assembly) files.delete(requestId)
        }
      }
      return Promise.resolve(undefined as T)
    }
    if (method === 'lsp_stop') {
      const owner = lsps.get((params as { sessionId: string }).sessionId)
      if (owner) return stopLsp(owner).then(() => undefined as T)
      const recorded = stoppedLsps.get((params as { sessionId: string }).sessionId)
      return recorded ? recorded.then(() => undefined as T) : Promise.reject(disconnected())
    }
    if (method === 'lsp_send') {
      const owner = lsps.get((params as { sessionId: string }).sessionId)
      if (!owner?.socket || owner.disposed || owner.exited || owner.generation !== currentGeneration)
        return Promise.reject(disconnected())
      return owner.socket
        .send(jsonFrame({ kind: 'message', payload_json: (params as { messageJson: string }).messageJson }), 0)
        .then(() => undefined as T)
    }
    return undefined
  }

  function connectWatch(owner: WatchOwner) {
    const { projectPath, filePath, ready, sinks } = owner
    void connect(
      options,
      { kind: 'file_watch', project_path: projectPath, file_path: filePath },
      currentGeneration,
      ({ tag, body }) => {
        if (tag !== 0) throw new Error('Invalid document watch frame')
        const frame = JSON.parse(decoder.decode(body)) as { kind: string; error?: unknown }
        if (frame.kind === 'ready') {
          if (owner.registered) sinks.onChanged() // Catch up on edits missed during the gap.
          owner.registered = true
          ready.resolve()
        } else if (frame.kind === 'changed') sinks.onChanged()
        else if (frame.kind === 'error') {
          ready.reject(normalizeWireError(frame.error, hostOf(projectPath)))
          owner.socket?.close()
        } else throw new Error('Invalid document watch frame')
      },
      (error) => {
        owner.socket = null
        if (!owner.registered) ready.reject(error)
      },
      (socket) => {
        owner.socket = socket
      }
    ).catch(ready.reject)
  }

  function openFileWatch(request: FileWatchRequest, sinks: FileWatchSinks): StreamHandle<void> {
    if (currentGeneration === undefined) throw disconnected()
    const ready = Promise.withResolvers<void>()
    const owner: WatchOwner = { ...request.params, sinks, socket: null, ready, registered: false }
    watches.add(owner)
    connectWatch(owner)
    return {
      ready: ready.promise,
      dispose() {
        watches.delete(owner)
        ready.reject(new DOMException('File watch cancelled', 'AbortError'))
        owner.socket?.close()
      }
    }
  }

  function openStream(request: PtyStreamRequest, sinks: PtySinks): PtyStreamHandle
  function openStream(request: ChatStreamRequest, sinks: ChatSinks): StreamHandle<void>
  function openStream(request: FileWatchRequest, sinks: FileWatchSinks): StreamHandle<void>
  function openStream(request: LspStreamRequest, sinks: { onEvent: (event: LspEvent) => void }): StreamHandle<void>
  function openStream(
    request: PtyStreamRequest | ChatStreamRequest | FileWatchRequest | LspStreamRequest,
    sinks: PtySinks | ChatSinks | FileWatchSinks | { onEvent: (event: LspEvent) => void }
  ): StreamHandle<void> {
    if (disposed) throw new Error(DISCONNECTED)
    if (request.method === 'file_watch') return openFileWatch(request, sinks as FileWatchSinks)
    if (request.method === 'lsp_start') return openLsp(request, sinks as { onEvent: (event: LspEvent) => void })
    if (request.method === 'chat_attach') return openChat(request, sinks as ChatSinks)
    if (request.method === 'pty_attach_view') return attachPty(request.params, sinks as PtySinks)
    return openPty(request, sinks as PtySinks)
  }

  return {
    call,
    readFileBytes: readFile,
    openStream,
    controlLost(generation, host) {
      if (host) offline.add(host)
      else if (currentGeneration === generation) currentGeneration = undefined
      const affected = [...lsps.values()].filter(
        (owner) => owner.generation === generation && (!host || lspHosts.get(owner.sessionId) === host)
      )
      // Record every affected folder before any child socket is closed.
      notifyingLoss = true
      for (const owner of affected) lostLsp(owner, disconnected(), false)
      notifyingLoss = false
      for (const owner of ptys) {
        if (host && hostOf(owner.folderPath) !== host) continue
        owner.socket?.close()
        clearTimeout(owner.retry)
        owner.retry = undefined
      }
      for (const owner of chats.values()) {
        if (host && hostOf(owner.folderPath) !== host) continue
        owner.socket?.close()
        clearTimeout(owner.retry)
        owner.retry = undefined
      }
      for (const owner of affected) owner.socket?.close()
      for (const owner of files.values()) {
        if (!host || hostOf(owner.projectPath) === host) rejectFile(owner, disconnected())
      }
      for (const watch of watches) {
        if (!host || hostOf(watch.projectPath) === host) watch.socket?.close()
      }
    },
    controlReady(generation, host) {
      if (disposed) return
      currentGeneration = generation
      if (host) offline.delete(host)
      else offline.clear()
      for (const owner of ptys) {
        if (!host || hostOf(owner.folderPath) === host) connectPty(owner)
      }
      for (const owner of chats.values()) {
        if (host && hostOf(owner.folderPath) !== host) continue
        if (!owner.socket && !owner.disposed && !owner.terminal) void attachChat(owner).catch(() => scheduleChat(owner))
      }
      for (const watch of watches) {
        if (host && hostOf(watch.projectPath) !== host) continue
        if (watch.registered && !watch.socket) connectWatch(watch)
      }
    },
    dispose() {
      if (disposed) return
      disposed = true
      currentGeneration = undefined
      for (const owner of ptys) disposePty(owner)
      for (const owner of chats.values()) {
        owner.pendingStartup.resolve()
        owner.disposed = true
        clearTimeout(owner.retry)
        owner.socket?.close()
      }
      for (const owner of lsps.values()) {
        owner.disposed = true
        owner.readyFrame.reject(disconnected())
        owner.socket?.close()
      }
      for (const owner of files.values()) {
        owner.assembly?.cancel()
        rejectFile(owner, cancelled())
      }
      for (const watch of watches) watch.socket?.close()
      runHosts.clear()
      lspHosts.clear()
      watches.clear()
      chats.clear()
      lsps.clear()
      files.clear()
      queue.length = 0
    }
  }
}
