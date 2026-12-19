import { Channel, invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import type { LspEvent } from '$lib/types/backend'
import type {
  ChatSinks,
  ChatStreamRequest,
  FileWatchRequest,
  FileWatchSinks,
  HostTransport,
  LspStreamRequest,
  PtyReplay,
  PtySinks,
  PtyStreamHandle,
  PtyStreamRequest,
  StreamHandle
} from './transport'

/** Channels exist before invoke so startup output cannot arrive ahead of its listeners. */
function openChannels<T>(
  command: string,
  params: object,
  handlers: Record<string, (message: never) => void>
): StreamHandle<T> {
  let disposed = false
  const channels: Record<string, Channel<never>> = {}
  for (const [name, handler] of Object.entries(handlers)) {
    const channel = new Channel<never>()
    channel.onmessage = (message) => {
      if (!disposed) handler(message)
    }
    channels[name] = channel
  }
  return {
    ready: invoke<T>(command, { ...params, ...channels }),
    dispose() {
      if (disposed) return
      disposed = true
      for (const channel of Object.values(channels)) channel.onmessage = () => {}
    }
  }
}

function openDesktopPtyStream(request: PtyStreamRequest, sinks: PtySinks): PtyStreamHandle {
  const { runId } = request.params
  type NativeDelivery =
    Exclude<PtyReplay, { kind: 'output' }> | { kind: 'output'; start_offset: number; bytes: number[] }
  const handle = openChannels<number>(request.method, request.params, {
    delivery: (frame: NativeDelivery) =>
      sinks.onReplay(frame.kind === 'output' ? { ...frame, bytes: new Uint8Array(frame.bytes) } : frame)
  })
  let disposed = false

  async function send(method: 'run_write' | 'run_resize', params: object): Promise<void> {
    if (disposed) return
    const attachmentToken = await handle.ready
    if (!disposed) await invoke<void>(method, { ...params, runId, attachmentToken })
  }

  return {
    ready: handle.ready.then(() => {}),
    write: (data) => send('run_write', { data: Array.from(data) }),
    resize: (cols, rows) => send('run_resize', { cols, rows }),
    dispose() {
      if (disposed) return
      disposed = true
      handle.dispose()
      // Disposal may happen before invoke returns the registration to release.
      void handle.ready.then((attachmentToken) => invoke('pty_detach_view', { runId, attachmentToken })).catch(() => {})
    }
  }
}

function openFileWatch(request: FileWatchRequest, sinks: FileWatchSinks): StreamHandle<void> {
  const requestId = crypto.randomUUID()
  const ready = Promise.withResolvers<void>()
  const events = new Channel<{ kind: 'ready' | 'changed' }>()
  events.onmessage = ({ kind }) => {
    if (kind === 'ready') ready.resolve()
    else sinks.onChanged()
  }
  let closed = false
  void invoke<void>(request.method, { ...request.params, requestId, events })
    .then(() => ready.reject(new Error('File watch closed')), ready.reject)
    .finally(() => {
      closed = true
      events.onmessage = () => {}
    })
  return {
    ready: ready.promise,
    dispose() {
      if (closed) return
      closed = true
      events.onmessage = () => {}
      ready.reject(new DOMException('File watch cancelled', 'AbortError'))
      void invoke('file_read_stream_cancel', { requestId }).catch(() => {})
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
  if (request.method === 'file_watch') return openFileWatch(request, sinks as FileWatchSinks)
  if (request.method === 'chat_attach') {
    const handle = openChannels<void>(request.method, request.params, { events: (sinks as ChatSinks).onEvent })
    let disposed = false
    return {
      ready: handle.ready,
      dispose() {
        if (disposed) return
        disposed = true
        handle.dispose()
        void invoke('chat_detach', { attachId: request.params.attachId }).catch(() => {})
      }
    }
  }
  return request.method === 'lsp_start'
    ? openChannels(request.method, request.params, {
        events: (sinks as { onEvent: (event: LspEvent) => void }).onEvent
      })
    : openDesktopPtyStream(request, sinks as PtySinks)
}

export const desktopHostTransport: HostTransport = {
  async readFileBytes(request) {
    const bytes = await invoke<ArrayBuffer | number[]>('file_read_bytes', { ...request })
    return { bytes: bytes instanceof ArrayBuffer ? new Uint8Array(bytes) : Uint8Array.from(bytes) }
  },
  call<T>(method: string, params: Record<string, unknown>, hostFolder?: string | null): Promise<T> {
    return invoke<T>(method, hostFolder === undefined ? params : { ...params, folderPath: hostFolder })
  },
  subscribe<T>(event: string, handler: (payload: T) => void): Promise<() => void> {
    return listen<T>(event, ({ payload }) => handler(payload))
  },
  openStream
}
