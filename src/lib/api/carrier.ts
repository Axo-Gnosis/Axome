export interface ControlLink {
  connectionId: string
  send(text: string): void
  bufferedAmount(): number
  close(): void
}

export interface StreamLink {
  send(frame: Uint8Array<ArrayBuffer>): Promise<void>
  close(): void
}

/** Why a control link closed: `quit` when the local service quit on request. */
export type CloseReason = 'quit' | undefined

/** After a requested quit, only explicit Retry may start the local service again. */
export type ConnectMode = 'bootstrap' | 'retry' | 'discover'

/** Handlers are installed before opening: even the first frame can precede resolution.
 * Each link reports close once. The opening JSON is untagged; subsequent frames
 * are [tag][body], tag 0 for JSON and 1 for raw bytes. Web never starts a service. */
export interface Carrier {
  openControl(
    on: { text(message: string): void; close(reason?: CloseReason): void },
    mode: ConnectMode
  ): Promise<ControlLink>
  openStream(
    connectionId: string,
    open: string,
    on: { frame(frame: Uint8Array): void; close(): void }
  ): Promise<StreamLink>
}
