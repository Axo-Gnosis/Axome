import type { ChatEvent, LspEvent, PtyEvent, TerminalIdentity } from '$lib/types/backend'

export type Unsubscribe = () => void

export interface StreamHandle<T> {
  readonly ready: Promise<T>
  dispose(): void
}

export type PtySinks = {
  onOutput: (bytes: Uint8Array) => void
  onEvent: (event: PtyEvent) => void
}

export interface PtyStreamHandle extends StreamHandle<void> {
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
  params: PtyViewParams & { terminal: TerminalIdentity }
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

export interface HostTransport {
  call<T>(method: string, params: object): Promise<T>
  subscribe<T>(event: string, handler: (payload: T) => void): Promise<Unsubscribe>
  openStream(request: PtyStreamRequest, sinks: PtySinks): PtyStreamHandle
  openStream(request: ChatStreamRequest, sinks: ChatSinks): StreamHandle<void>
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
