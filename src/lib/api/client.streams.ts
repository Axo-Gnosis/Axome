import { getErrorMessage } from '$lib/utils/client-error'
import { hostOf, splitLocation } from '$lib/utils/location'
import type { Carrier, StreamLink } from './carrier'
import type {
  ChatBoardEvent,
  ChatEvent,
  FileContent,
  LspEvent,
  PtyEvent,
  TerminalIdentity
} from '$lib/types/backend'
import { FileAssembly, MAX_FILE_BYTES, type FileBytes, type FileReadRequest } from './client.files'
import { utf8ByteLength, DISCONNECTED, MAX_FRAME_BYTES, normalizeWireError, OUTCOME_UNKNOWN } from './client.protocol'

export interface StreamHandle<T> {
  readonly ready: Promise<T>
  dispose(): void
}

export type PtyCursor = {
  incarnation: string | null
  output_offset: number
  event_sequence: number
}

export const EMPTY_PTY_CURSOR: PtyCursor = { incarnation: null, output_offset: 0, event_sequence: 0 }

export type PtyReplay =
  | { kind: 'reset'; cursor: PtyCursor; lost_bytes: number }
  | { kind: 'output'; start_offset: number; bytes: Uint8Array }
  | { kind: 'event'; sequence: number; event: PtyEvent }
  | { kind: 'closed'; message: string }

export type PtySinks = {
  /** False means this registration no longer accepts deliveries. */
  onReplay: (frame: PtyReplay) => boolean
  /** True while the attachment is lost and retrying, false once it has replayed again. */
  onReconnecting: (reconnecting: boolean) => void
}

export interface PtyStreamHandle extends StreamHandle<void> {
  /** Start acknowledgement, before the separate replay stream is ready. */
  readonly started?: Promise<void>
  write(data: Uint8Array): Promise<void>
  resize(cols: number, rows: number): Promise<void>
}

export type PtyViewParams = {
  runId: string
  folderPath: string
  viewId: string
  cols: number
  rows: number
}

export type ShellStartParams = PtyViewParams & { preset: string | null }
export type TaskStartParams = PtyViewParams & { taskId: string; activeFilePath: string | null }
export type PtyAttachParams = PtyViewParams & { terminal: TerminalIdentity; cursor: PtyCursor }

export type LspStartParams = {
  sessionId: string
  folderPath: string
  serverDefinitionId: string
  rootPath: string
}
export type LspSinks = { onEvent: (event: LspEvent) => void }

export type ChatAttachParams = { attachId: string; folderPath: string; sessionId: string }
export type ChatSinks = { onEvent: (event: ChatEvent) => void }

export type ChatBoardAttachParams = {
  attachId: string
  folderPath: string
  rootSessionId: string
}
export type ChatBoardSinks = { onEvent: (event: ChatBoardEvent) => void }

export type FileWatchParams = { folderPath: string; filePath: string }
export type FileWatchSinks = { onChanged: () => void }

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
/** A JSON frame arrives decoded; a raw frame keeps its bytes. */
type Frame = { tag: 0; message: unknown } | { tag: 1; body: Uint8Array }
/** Why a stream ended: its transport went away, or the service refused it
 * before serving (one `{ Err }` first frame, whatever the stream kind). */
type StreamEnd =
  { refused: false; error: Error } | { refused: true; kind: unknown; error: Error | Record<string, unknown> }
type Rpc = <T>(method: string, params: object, generation?: number, host?: string | null) => Promise<T>

type StreamsOptions = {
  rpc: Rpc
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
  host: string | null,
  open: Open,
  generation: number | undefined,
  onFrame: (frame: Frame) => void,
  onClose: (end: StreamEnd) => void,
  onCreated: (socket: LiveSocket) => void
): Promise<LiveSocket> {
  if (generation === undefined) throw disconnected()
  const id = options.connectionId(generation)
  if (id === null) throw disconnected()
  const closed = Promise.withResolvers<void>()
  const opened = Promise.withResolvers<LiveSocket>()
  const timeout = setTimeout(() => fail(new Error('Stream open timed out')), 30_000)
  let link: StreamLink | undefined
  let active = true
  let first = true
  function close() {
    fail(new Error('Stream socket closed'))
  }
  function fail(error: unknown) {
    end({ refused: false, error: error instanceof Error ? error : new Error(String(error)) })
  }
  function end(reason: StreamEnd) {
    if (!active) return
    active = false
    clearTimeout(timeout)
    link?.close()
    closed.resolve()
    opened.reject(reason.error)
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
      const opening = first
      first = false
      if (bytes[0] === 1) return onFrame({ tag: 1, body: bytes.subarray(1) })
      const message: unknown = JSON.parse(decoder.decode(bytes.subarray(1)))
      if (opening && isRefusal(message)) {
        const kind = (message.Err as { kind?: unknown } | null)?.kind
        return end({ refused: true, kind, error: normalizeWireError(message.Err, host) })
      }
      onFrame({ tag: 0, message })
    } catch (error) {
      fail(error)
    }
  }
  try {
    const json = JSON.stringify({ host: host ?? undefined, open })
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

function isRefusal(message: unknown): message is { Err: unknown } {
  return typeof message === 'object' && message !== null && Object.keys(message).length === 1 && 'Err' in message
}

/** An unreachable machine is retried like a lost transport; every other refusal is final. */
function retryable(end: StreamEnd): boolean {
  return !end.refused || end.kind === 'host_unavailable'
}

/** One owner's reopen schedule after its stream ends on its own. It is live
 * while registered with the streams, and disposal unregisters it. */
type Reopen = {
  /** Host-qualified folder: the schedule waits while its machine is offline. */
  location: string
  timer: ReturnType<typeof setTimeout> | undefined
  attempts: number
  /** The owner wants a stream and has none. */
  idle(): boolean
  open(): void
  close(): void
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
  reopen: Reopen
  sinks: PtySinks
  pendingReplay: PromiseWithResolvers<void> | null
}

type StreamLifecycleEvent = { type: 'closed'; message: string; missing: boolean } | { type: 'reconnecting' }

type EventStreamBase = {
  disposed: boolean
  socket: LiveSocket | null
  reopen: Reopen
  pendingStartup: PromiseWithResolvers<void>
}

type EventStreamOwner<TEvent extends { type: string }> = EventStreamBase & {
  key: string
  label: string
  folderPath: string
  open: Open
  generation: number | undefined
  terminal: boolean
  onEvent: (event: TEvent | StreamLifecycleEvent) => void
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
  sinks: LspSinks
  rejectStartup: (error: unknown) => void
}

type FileOwner = {
  requestId: string
  folderPath: string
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
  folderPath: string
  filePath: string
  socket: LiveSocket | null
  sinks: FileWatchSinks
  ready: PromiseWithResolvers<void>
  registered: boolean
  /** The service ended the watch for good; it does not reopen. */
  terminal: boolean
  reopen: Reopen
}

export interface HostStreams {
  /** Project file text over a stream; shares the byte read's queue, slots and cancellation by request ID. */
  readFile(request: FileReadRequest): Promise<FileContent>
  readFileBytes(request: FileReadRequest): Promise<FileBytes>
  cancelFileRead(requestId: string): void
  startShell(params: ShellStartParams, sinks: PtySinks): PtyStreamHandle
  startTask(params: TaskStartParams, sinks: PtySinks): PtyStreamHandle
  /** Subscribe to an existing terminal without launching a process. */
  attachPty(params: PtyAttachParams, sinks: PtySinks): PtyStreamHandle
  attachChat(params: ChatAttachParams, sinks: ChatSinks): StreamHandle<void>
  attachBoard(params: ChatBoardAttachParams, sinks: ChatBoardSinks): StreamHandle<void>
  watchFile(params: FileWatchParams, sinks: FileWatchSinks): StreamHandle<void>
  startLsp(params: LspStartParams, sinks: LspSinks): StreamHandle<void>
  sendLsp(sessionId: string, messageJson: string): Promise<void>
  stopLsp(sessionId: string): Promise<void>
}

interface Streams extends HostStreams {
  controlLost(generation: number, host?: string): void
  controlReady(generation: number, host?: string): void
  dispose(): void
}

export function createStreams(options: StreamsOptions): Streams {
  const offline = new Set<string>()
  const ptys = new Set<PtyOwner>()
  const eventStreams = new Map<string, EventStreamBase>()
  const lsps = new Map<string, LspOwner>()
  const stoppedLsps = new Map<string, Promise<void>>()
  const files = new Map<string, FileOwner>()
  const queue: FileOwner[] = []
  const watches = new Set<WatchOwner>()
  const reopens = new Set<Reopen>()
  let slots = 0
  let currentGeneration: number | undefined
  let notifyingLoss = false
  let disposed = false

  function trackReopen(location: string, hooks: Pick<Reopen, 'idle' | 'open' | 'close'>): Reopen {
    const reopen: Reopen = { location, timer: undefined, attempts: 0, ...hooks }
    reopens.add(reopen)
    return reopen
  }

  function forgetReopen(reopen: Reopen): void {
    reopens.delete(reopen)
    clearTimeout(reopen.timer)
    reopen.timer = undefined
  }

  /** Reopen with backoff, unless the owner is gone, satisfied, or its machine is offline. */
  function reopenLater(reopen: Reopen): void {
    if (
      reopen.timer ||
      !reopens.has(reopen) ||
      !reopen.idle() ||
      offline.has(hostOf(reopen.location) ?? '') ||
      currentGeneration === undefined
    )
      return
    const seconds = Math.min(2 ** reopen.attempts++, 30)
    reopen.timer = setTimeout(() => {
      reopen.timer = undefined
      if (reopens.has(reopen) && reopen.idle() && currentGeneration !== undefined) reopen.open()
    }, seconds * 1000)
  }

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
    owner.sinks.onReconnecting(true)
  }

  function closePty(owner: PtyOwner, error: unknown): void {
    owner.terminal = true
    owner.pendingReplay?.reject(error)
    owner.socket?.close()
    owner.sinks.onReplay({ kind: 'closed', message: getErrorMessage(error) })
  }

  function connectPty(owner: PtyOwner): void {
    if (!owner.reopen.idle() || currentGeneration === undefined) return
    let created: LiveSocket | null = null
    const { host, path } = splitLocation(owner.folderPath)
    // Every connection opens only an attachment, never repeats the start RPC.
    void connect(
      options,
      host,
      {
        kind: 'pty',
        run_id: owner.runId,
        folder_path: path,
        terminal: owner.identity,
        cursor: owner.cursor
      },
      currentGeneration,
      (received) => {
        if (owner.disposed || owner.terminal || owner.socket !== created || owner.generation !== currentGeneration)
          return
        if (received.tag === 1) {
          const { body } = received
          const full = new Uint8Array(body.buffer, body.byteOffset - 1, body.byteLength + 1)
          const start_offset = owner.cursor.output_offset
          if (!owner.cursor.incarnation) throw new Error('PTY output arrived before replay reset')
          const bytes = parsePtyRaw(full, start_offset)
          if (owner.sinks.onReplay({ kind: 'output', start_offset, bytes })) {
            owner.cursor = { ...owner.cursor, output_offset: start_offset + bytes.length }
          }
          return
        }
        const frame = received.message as {
          kind: string
          sequence?: number
          event?: PtyEvent
          cursor?: PtyCursor
          lost_bytes?: number
          error?: unknown
        }
        if (frame.kind === 'closed') return closePty(owner, normalizeWireError(frame.error, hostOf(owner.folderPath)))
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
            owner.sinks.onReconnecting(false)
          }
          owner.reopen.attempts = 0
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
      (end) => {
        if (owner.socket !== created) return
        owner.socket = null
        owner.synced = false
        if (!retryable(end)) return closePty(owner, end.error)
        // A retried end leaves the first replay pending: the manager releases the
        // terminal when `ready` rejects, which would cancel this retry.
        reconnecting(owner)
        reopenLater(owner.reopen)
      },
      (socket) => {
        created = socket
        owner.socket = socket
        owner.generation = socket.generation
      }
    ).catch(() => reopenLater(owner.reopen))
  }

  function startPty(
    method: 'shell_start' | 'tasks_start',
    { viewId: _viewId, ...params }: ShellStartParams | TaskStartParams,
    terminal: TerminalIdentity,
    sinks: PtySinks
  ): PtyStreamHandle {
    if (disposed) throw new Error(DISCONNECTED)
    // Only an explicit start sends this RPC. The daemon does not take a native view ID.
    const started = options.rpc<void>(method, params)
    return attachPty({ ...params, terminal, cursor: EMPTY_PTY_CURSOR }, sinks, started)
  }

  function attachPty(
    { runId, folderPath, terminal, cursor, cols, rows }: Omit<PtyAttachParams, 'viewId'>,
    sinks: PtySinks,
    started = Promise.resolve()
  ): PtyStreamHandle {
    if (disposed) throw new Error(DISCONNECTED)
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
      reopen: trackReopen(folderPath, {
        idle: () => owner.canConnect && !owner.disposed && !owner.terminal && !owner.socket,
        open: () => connectPty(owner),
        close: () => owner.socket?.close()
      }),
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
    forgetReopen(owner.reopen)
    owner.socket?.close()
    ptys.delete(owner)
  }

  function closeEventStream<TEvent extends { type: string }>(
    owner: EventStreamOwner<TEvent>,
    kind: unknown,
    error: unknown
  ): void {
    owner.terminal = true
    owner.pendingStartup.resolve()
    owner.onEvent({
      type: 'closed',
      message: getErrorMessage(error),
      missing: kind === 'not_found'
    })
    owner.socket?.close()
  }

  function connectEventStream<TEvent extends { type: string }>(owner: EventStreamOwner<TEvent>): Promise<void> {
    let created: LiveSocket | null = null
    const { host } = splitLocation(owner.folderPath)
    return connect(
      options,
      host,
      owner.open,
      currentGeneration,
      (received) => {
        if (owner.disposed || owner.terminal || owner.socket !== created || owner.generation !== currentGeneration)
          return
        if (received.tag !== 0) throw new Error(`Invalid ${owner.label} stream frame`)
        const frame = received.message as {
          kind: string
          event?: TEvent
          error?: { kind?: unknown } | null
        }
        if (frame.kind === 'closed') {
          return closeEventStream(owner, frame.error?.kind, normalizeWireError(frame.error, hostOf(owner.folderPath)))
        }
        if (frame.kind !== 'event' || !frame.event) throw new Error(`Invalid ${owner.label} event`)
        if (frame.event.type === 'snapshot') {
          owner.reopen.attempts = 0
          owner.pendingStartup.resolve()
        } else if (frame.event.type === 'closed') {
          owner.terminal = true
          owner.pendingStartup.resolve()
        }
        owner.onEvent(frame.event)
        if (owner.terminal) owner.socket?.close()
      },
      (end) => {
        if (owner.socket !== created) return
        owner.socket = null
        if (owner.disposed || disposed) return owner.pendingStartup.resolve()
        if (owner.terminal) return
        if (end.refused) {
          if (!retryable(end)) return closeEventStream(owner, end.kind, end.error)
          // The attempt is over even though the stream is retried.
          owner.pendingStartup.resolve()
        }
        owner.onEvent({ type: 'reconnecting' })
        reopenLater(owner.reopen)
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

  function openEventStream<TEvent extends { type: string }>(owner: EventStreamOwner<TEvent>): void {
    void connectEventStream(owner).catch(() => reopenLater(owner.reopen))
  }

  function attachEventStream<TEvent extends { type: string }>(
    label: string,
    attachId: string,
    folderPath: string,
    open: Open,
    sinks: { onEvent: (event: TEvent | StreamLifecycleEvent) => void }
  ): StreamHandle<void> {
    if (disposed) throw new Error(DISCONNECTED)
    const owner: EventStreamOwner<TEvent> = {
      key: `${label}:${attachId}`,
      label,
      folderPath,
      open,
      disposed: false,
      socket: null,
      generation: undefined,
      terminal: false,
      reopen: trackReopen(folderPath, {
        idle: () => !owner.disposed && !owner.terminal && !owner.socket,
        open: () => openEventStream(owner),
        close: () => owner.socket?.close()
      }),
      onEvent: sinks.onEvent,
      pendingStartup: Promise.withResolvers<void>()
    }
    const replaced = eventStreams.get(owner.key)
    if (replaced) {
      replaced.disposed = true
      replaced.pendingStartup.resolve()
      forgetReopen(replaced.reopen)
      replaced.socket?.close()
    }
    eventStreams.set(owner.key, owner)
    if (currentGeneration !== undefined) openEventStream(owner)
    else owner.onEvent({ type: 'reconnecting' })
    return {
      ready: owner.pendingStartup.promise,
      dispose() {
        if (owner.disposed) return
        owner.disposed = true
        owner.pendingStartup.resolve()
        forgetReopen(owner.reopen)
        owner.socket?.close()
        if (eventStreams.get(owner.key) === owner) eventStreams.delete(owner.key)
      }
    }
  }

  function attachChat(params: ChatAttachParams, sinks: ChatSinks): StreamHandle<void> {
    const { path } = splitLocation(params.folderPath)
    return attachEventStream<ChatEvent>(
      'chat',
      params.attachId,
      params.folderPath,
      { kind: 'chat', attach_id: params.attachId, folder_path: path, session_id: params.sessionId },
      sinks
    )
  }

  function attachBoard(params: ChatBoardAttachParams, sinks: ChatBoardSinks): StreamHandle<void> {
    const { path } = splitLocation(params.folderPath)
    return attachEventStream<ChatBoardEvent>(
      'board',
      params.attachId,
      params.folderPath,
      { kind: 'chat_board', attach_id: params.attachId, folder_path: path, root_session_id: params.rootSessionId },
      sinks
    )
  }

  function lostLsp(owner: LspOwner, error: unknown, closeSocket = true): void {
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
          await options.rpc<void>(
            'lsp_stop',
            { sessionId: owner.sessionId },
            owner.generation,
            hostOf(owner.folderPath)
          )
        }
      } finally {
        owner.socket?.close()
        await owner.socket?.closed
        if (lsps.get(owner.sessionId) === owner) lsps.delete(owner.sessionId)
      }
    })()
    stoppedLsps.set(owner.sessionId, owner.stopPromise)
    void owner.stopPromise.catch(() => {})
    return owner.stopPromise
  }

  function startLsp(params: LspStartParams, sinks: LspSinks): StreamHandle<void> {
    const { sessionId, folderPath } = params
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
    // The stream opens by ID alone, before the start RPC.
    void connect(
      options,
      hostOf(folderPath),
      { kind: 'lsp', session_id: sessionId },
      currentGeneration,
      (received) => {
        if (received.tag !== 0) throw new Error('Invalid LSP stream frame')
        const message = received.message as { kind: string; event?: LspEvent }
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
      (end) => {
        // A final refusal is not a loss: the open's rejection below relinquishes the lease.
        if (owner.disposed || !retryable(end)) {
          frame.reject(end.error)
          started.reject(end.error)
        } else lostLsp(owner, end.error)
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
        await options.rpc<void>('lsp_start', params, socket.generation)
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
          if (lsps.get(owner.sessionId) === owner) lsps.delete(owner.sessionId)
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
        folderPath: owner.folderPath,
        filePath: owner.filePath,
        bytes: 0,
        total: owner.size
      })
      const { host, path } = splitLocation(owner.folderPath)
      const socket = await connect(
        options,
        host,
        {
          kind: 'file_read',
          folder_path: path,
          file_path: owner.filePath,
          version: owner.version
        },
        currentGeneration,
        (received) => {
          if (owner.cancelled || owner.done) return
          if (owner.assembly?.isComplete) throw new Error('Unexpected file frame after completion')
          if (received.tag === 1) {
            const assembly = (owner.assembly ??= new FileAssembly(owner.size))
            assembly.append(received.body)
            options.emitLocal('file-read-progress', {
              requestId: owner.requestId,
              folderPath: owner.folderPath,
              filePath: owner.filePath,
              bytes: assembly.bytesReceived,
              total: owner.size
            })
            return
          }
          const message = received.message as { kind: string; version?: string; error?: unknown }
          if (message.kind === 'error') {
            rejectFile(owner, normalizeWireError(message.error, hostOf(owner.folderPath)))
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
        (end) => {
          const { error } = end
          if (end.refused) rejectFile(owner, error)
          else if (!owner.assembly?.isComplete)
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

  function readFileBytes({ requestId, folderPath, filePath, version, size }: FileReadRequest): Promise<FileBytes> {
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
    if (typeof folderPath !== 'string' || typeof filePath !== 'string' || typeof version !== 'string') {
      return Promise.reject(new Error('Invalid argument: Invalid file read arguments'))
    }
    const result = Promise.withResolvers<FileBytes>()
    const owner: FileOwner = {
      requestId,
      folderPath,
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

  async function readFile(request: FileReadRequest): Promise<FileContent> {
    const { bytes, version } = await readFileBytes(request)
    return { content: fileTextDecoder.decode(bytes), version }
  }

  function cancelFileRead(requestId: string): void {
    const owner = files.get(requestId)
    if (!owner || owner.cancelled || owner.done) return
    owner.cancelled = true
    owner.assembly?.cancel()
    rejectFile(owner, cancelled())
    if (!owner.assembly) files.delete(requestId)
  }

  function stopLspSession(sessionId: string): Promise<void> {
    if (disposed) return Promise.reject(new Error(DISCONNECTED))
    const owner = lsps.get(sessionId)
    if (owner) return stopLsp(owner)
    return stoppedLsps.get(sessionId) ?? Promise.reject(disconnected())
  }

  async function sendLsp(sessionId: string, messageJson: string): Promise<void> {
    if (disposed) throw new Error(DISCONNECTED)
    const owner = lsps.get(sessionId)
    if (!owner?.socket || owner.disposed || owner.exited || owner.generation !== currentGeneration) throw disconnected()
    await owner.socket.send(jsonFrame({ kind: 'message', payload_json: messageJson }), 0)
  }

  function connectWatch(owner: WatchOwner) {
    const { folderPath, filePath, ready, sinks } = owner
    const { host, path } = splitLocation(folderPath)
    let created: LiveSocket | null = null
    void connect(
      options,
      host,
      { kind: 'file_watch', folder_path: path, file_path: filePath },
      currentGeneration,
      (received) => {
        if (received.tag !== 0) throw new Error('Invalid document watch frame')
        const frame = received.message as { kind: string; error?: unknown }
        if (frame.kind === 'ready') {
          if (owner.registered) sinks.onChanged() // Catch up on edits missed during the gap.
          owner.registered = true
          owner.reopen.attempts = 0
          ready.resolve()
        } else if (frame.kind === 'changed') sinks.onChanged()
        else if (frame.kind === 'error') {
          owner.terminal = true
          ready.reject(normalizeWireError(frame.error, hostOf(folderPath)))
          owner.socket?.close()
        } else throw new Error('Invalid document watch frame')
      },
      (end) => {
        if (owner.socket !== created) return
        owner.socket = null
        if (!retryable(end)) owner.terminal = true
        // Only a watch that once registered reopens; a first attempt settles `ready`.
        if (!owner.registered) ready.reject(end.error)
        else reopenLater(owner.reopen)
      },
      (socket) => {
        created = socket
        owner.socket = socket
      }
    ).catch((error) => {
      ready.reject(error)
      reopenLater(owner.reopen)
    })
  }

  function watchFile(params: FileWatchParams, sinks: FileWatchSinks): StreamHandle<void> {
    if (disposed) throw new Error(DISCONNECTED)
    if (currentGeneration === undefined) throw disconnected()
    const ready = Promise.withResolvers<void>()
    const owner: WatchOwner = {
      ...params,
      sinks,
      socket: null,
      ready,
      registered: false,
      terminal: false,
      reopen: trackReopen(params.folderPath, {
        idle: () => owner.registered && !owner.terminal && !owner.socket,
        open: () => connectWatch(owner),
        close: () => owner.socket?.close()
      })
    }
    watches.add(owner)
    connectWatch(owner)
    return {
      ready: ready.promise,
      dispose() {
        watches.delete(owner)
        forgetReopen(owner.reopen)
        ready.reject(new DOMException('File watch cancelled', 'AbortError'))
        owner.socket?.close()
      }
    }
  }

  return {
    readFile,
    readFileBytes,
    cancelFileRead,
    startShell: (params, sinks) => startPty('shell_start', params, { type: 'shell', preset: params.preset }, sinks),
    startTask: (params, sinks) => startPty('tasks_start', params, { type: 'task', taskId: params.taskId }, sinks),
    attachPty: (params, sinks) => attachPty(params, sinks),
    attachChat,
    attachBoard,
    watchFile,
    startLsp,
    sendLsp,
    stopLsp: stopLspSession,
    controlLost(generation, host) {
      if (host) offline.add(host)
      else if (currentGeneration === generation) currentGeneration = undefined
      const affected = [...lsps.values()].filter(
        (owner) => owner.generation === generation && (!host || hostOf(owner.folderPath) === host)
      )
      // Record every affected folder before any child socket is closed.
      notifyingLoss = true
      for (const owner of affected) lostLsp(owner, disconnected(), false)
      notifyingLoss = false
      for (const reopen of reopens) {
        if (host && hostOf(reopen.location) !== host) continue
        clearTimeout(reopen.timer)
        reopen.timer = undefined
        reopen.close()
      }
      for (const owner of affected) owner.socket?.close()
      for (const owner of files.values()) {
        if (!host || hostOf(owner.folderPath) === host) rejectFile(owner, disconnected())
      }
    },
    controlReady(generation, host) {
      if (disposed) return
      currentGeneration = generation
      if (host) offline.delete(host)
      else offline.clear()
      for (const reopen of reopens) {
        if ((!host || hostOf(reopen.location) === host) && reopen.idle()) reopen.open()
      }
    },
    dispose() {
      if (disposed) return
      disposed = true
      currentGeneration = undefined
      for (const owner of ptys) disposePty(owner)
      for (const owner of eventStreams.values()) {
        owner.pendingStartup.resolve()
        owner.disposed = true
        owner.socket?.close()
      }
      for (const reopen of reopens) forgetReopen(reopen)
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
      watches.clear()
      eventStreams.clear()
      lsps.clear()
      files.clear()
      queue.length = 0
    }
  }
}
