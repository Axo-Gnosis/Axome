import type { FileBytes, FileReadRequest } from './client.files'
import type { MachineStatus, ChatEvent, LspEvent, PtyEvent, TerminalIdentity } from '$lib/types/backend'

export type Unsubscribe = () => void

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
}

export interface PtyStreamHandle extends StreamHandle<void> {
  /** Web start acknowledgement, before its separate replay socket is ready. */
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

export type ShellStreamRequest = {
  method: 'shell_start'
  params: PtyViewParams & { preset: string | null }
}

export type TaskStreamRequest = {
  method: 'tasks_start'
  params: PtyViewParams & { taskId: string; activeFilePath: string | null }
}

export type PtyAttachRequest = {
  method: 'pty_attach_view'
  params: PtyViewParams & { terminal: TerminalIdentity; cursor: PtyCursor }
}

export type PtyStreamRequest = ShellStreamRequest | TaskStreamRequest | PtyAttachRequest

export type LspStreamRequest = {
  method: 'lsp_start'
  params: {
    sessionId: string
    folderPath: string
    serverDefinitionId: string
    rootPath: string
  }
}

export type ChatStreamRequest = {
  method: 'chat_attach'
  params: { attachId: string; folderPath: string; sessionId: string }
}

export type ChatSinks = {
  onEvent: (event: ChatEvent) => void
}

export type FileWatchRequest = {
  method: 'file_watch'
  params: { projectPath: string; filePath: string }
}

export type FileWatchSinks = { onChanged: () => void }

export interface HostTransport {
  statuses?(): Record<string, MachineStatus>
  readFileBytes?(request: FileReadRequest): Promise<Pick<FileBytes, 'bytes'>>
  /** Retry the existing connection without adding any user actions to replay. */
  reconnect?(): void
  /** Host-global calls can select a desktop host without adding to the daemon's params. */
  call<T>(method: string, params: object, hostFolder?: string | null): Promise<T>
  subscribe<T>(event: string, handler: (payload: T) => void): Promise<Unsubscribe>
  openStream(request: PtyStreamRequest, sinks: PtySinks): PtyStreamHandle
  openStream(request: ChatStreamRequest, sinks: ChatSinks): StreamHandle<void>
  openStream(request: FileWatchRequest, sinks: FileWatchSinks): StreamHandle<void>
  openStream(request: LspStreamRequest, sinks: { onEvent: (event: LspEvent) => void }): StreamHandle<void>
}

let transport: HostTransport | undefined

export function registerHostTransport(value: HostTransport): void {
  transport = value
}

export function getHostTransport(): HostTransport {
  if (!transport) throw new Error('Host transport is not registered')
  return transport
}
