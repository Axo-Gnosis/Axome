import { backend } from '$lib/api/backend'
import {
  EMPTY_PTY_CURSOR,
  type PtyCursor,
  type PtyReplay,
  type PtySinks,
  type PtyStreamHandle,
  type PtyViewParams
} from '$lib/api/client.streams'
import { resolveTerminalKey } from './terminalKeymap'
import type { TerminalBehavior, TerminalViewBindings } from './behaviors'
import { terminalIdentity, type TerminalDescriptor } from './identity'
import { TerminalTitleParser } from './terminalTitle'
import { followTerminalFont, loadTerminalFont, terminalOptions } from './xterm'
import { joinLigatures } from './ligatures'
import type { PtyEvent } from '$lib/types/backend'
import { platform } from '$lib/platform'
import { FitAddon } from '@xterm/addon-fit'
import { ImageAddon } from '@xterm/addon-image'
import { TerminalLinkProvider } from './TerminalLinkProvider'
import { WebglAddon } from '@xterm/addon-webgl'
import { Terminal, type IDisposable } from '@xterm/xterm'
import { getErrorMessage } from '$lib/utils/client-error'

const textEncoder = new TextEncoder()

type ErrorListener = (message: string | null) => void
type OpenPty = (params: PtyViewParams, sinks: PtySinks) => PtyStreamHandle
type SurfaceMount = { container: HTMLElement }

function isLaunchRejected(error: unknown): boolean {
  return (
    typeof error === 'object' &&
    error !== null &&
    'kind' in error &&
    error.kind === 'runLaunchRejected' &&
    'message' in error &&
    typeof error.message === 'string'
  )
}

/** Convert a single ASCII character (`@`–`_`, `a`–`z`) into its Ctrl control byte, or null if not modifiable. */
export function applyCtrlModifier(data: string): string | null {
  if (data.length !== 1) return null
  const code = data.charCodeAt(0)
  if ((code >= 64 && code <= 95) || (code >= 97 && code <= 122)) {
    return String.fromCharCode(code & 0x1f)
  }
  return null
}

export class TerminalManager {
  private terminal: Terminal | null = null
  private fitAddon: FitAddon | null = null
  private imageAddon: ImageAddon | null = null
  private linkProviderDisposable: IDisposable | null = null
  private webglAddon: WebglAddon | null = null
  private fontDisposable: IDisposable | null = null
  private webglContextLossDisposable: IDisposable | null = null
  private hostEl: HTMLDivElement | null = null
  private mount: SurfaceMount | null = null
  private resizeObserver: ResizeObserver | null = null
  private inputDisposable: IDisposable | null = null
  private oscDisposable: IDisposable | null = null
  private stream: PtyStreamHandle | null = null
  // A detached registration may still deliver; callbacks belong to one stream, not just the run ID.
  private streamGeneration = 0
  private runState: 'idle' | 'starting' | 'running' = 'idle'
  // A rejected launch has no host run to replay.
  private rejected = false
  /** This client submitted the start, so a missing run is a launch failure to keep visible. */
  launched = false
  private disposed = false
  private lastError: string | null = null
  // Keep explicit starts single-flight, but don't make Stop wait for stream replay.
  private startPromise: Promise<void> | null = null
  private startPending: Promise<void> | null = null
  private replayCursor: PtyCursor | null = null
  private rendererDirty = false
  private textDecoder = new TextDecoder()
  private readonly titleParser = new TerminalTitleParser()
  private readonly errorListeners = new Set<ErrorListener>()
  private reconnecting = false
  private readonly reconnectListeners = new Set<(reconnecting: boolean) => void>()
  private ctrlArmed = false
  private readonly ctrlListeners = new Set<(armed: boolean) => void>()

  // Startup can fail before a renderer exists; host bytes instead replay from the host.
  private pendingNotice: Uint8Array | null = null

  constructor(
    readonly id: string,
    readonly folderPath: string,
    readonly behavior: TerminalBehavior,
    private readonly view: TerminalViewBindings | null
  ) {}

  /** No tab bindings, registry entry or launch authority. Release with the preview DOM. */
  static preview(descriptor: TerminalDescriptor): TerminalManager {
    return new TerminalManager(
      descriptor.runId,
      descriptor.folderPath,
      {
        identity: terminalIdentity(descriptor),
        onTitle: null,
        onEvent() {},
        renderErrors: false,
        canInteract: () => false
      },
      null
    )
  }

  private isPtyActive(): boolean {
    return this.runState === 'running'
  }

  getLastError(): string | null {
    return this.lastError
  }

  /**
   * Give DOM focus to xterm's hidden textarea. Called after transient
   * modals close so keys like Shift+Tab reach the PTY instead of
   * triggering browser focus-navigation from a stale body focus.
   */
  focus(): void {
    const container = this.mount?.container
    if (container && this.hostEl?.parentElement === container && this.view?.canFocus()) this.terminal?.focus()
  }

  registerErrorListener(listener: ErrorListener): () => void {
    this.errorListeners.add(listener)
    return () => {
      this.errorListeners.delete(listener)
    }
  }

  registerReconnectListener(listener: (reconnecting: boolean) => void): () => void {
    this.reconnectListeners.add(listener)
    listener(this.reconnecting)
    return () => {
      this.reconnectListeners.delete(listener)
    }
  }

  private setReconnecting(reconnecting: boolean): void {
    if (this.reconnecting === reconnecting) return
    this.reconnecting = reconnecting
    for (const listener of this.reconnectListeners) listener(reconnecting)
  }

  attach(container: HTMLElement) {
    this.detach()
    const mount = { container }
    this.mount = mount
    const ready = this.mountTerminal(mount)
    return {
      ready,
      attachRun: () => this.attachRun(mount, ready),
      dispose: () => {
        if (this.mount === mount) this.detach()
      }
    }
  }

  private async mountTerminal(mount: SurfaceMount): Promise<boolean> {
    if (this.disposed) throw new Error(`Terminal session ${this.id} has been disposed`)
    if (!this.terminal) await loadTerminalFont()
    // Only the newest attachment may install xterm, even if both mounts used the same element.
    if (this.mount !== mount) return false
    if (!this.terminal) this.initializeTerminal()
    const { container } = mount
    if (!this.hostEl) return false
    container.append(this.hostEl)
    // WebGL must be initialized against connected, measured DOM. Immediate runs
    // may finish before another resize or output write can repaint the canvas.
    this.fitTerminal()
    // detach() drops the WebGL context so hidden sessions don't hold
    // GPU resources; bring it back for the visible one.
    if (this.webglAddon === null) {
      this.enableWebglRenderer()
    }

    this.resizeObserver?.disconnect()
    this.resizeObserver = new ResizeObserver(() => {
      this.fitAndSyncSize()
    })
    this.resizeObserver.observe(container)

    const notice = this.pendingNotice
    this.pendingNotice = null
    if (notice) this.renderOutput(notice)

    requestAnimationFrame(() => {
      if (this.mount !== mount || !this.terminal) return
      this.fitTerminal()
      this.terminal.refresh(0, this.terminal.rows - 1)
    })
    return true
  }

  private detach(): void {
    if (!this.mount) return
    const { container } = this.mount
    this.mount = null
    this.setCtrlArmed(false)
    this.releaseStream()
    this.resizeObserver?.disconnect()
    this.resizeObserver = null
    this.webglContextLossDisposable?.dispose()
    this.webglContextLossDisposable = null
    this.webglAddon?.dispose()
    this.webglAddon = null

    if (this.hostEl?.parentElement === container) container.removeChild(this.hostEl)
  }

  private async attachRun(mount: SurfaceMount, ready: Promise<boolean>): Promise<void> {
    const canAttach = () => this.mount === mount && !this.disposed && !this.rejected
    if (!canAttach() || !(await ready) || !canAttach()) return
    // A launch without a renderer owns a temporary registration until startup finishes.
    if (this.startPromise) await this.startPromise
    if (!canAttach() || this.stream) return
    await this.openStream(
      (params, sinks) =>
        backend.pty.attach(
          {
            ...params,
            terminal: this.behavior.identity,
            cursor: this.replayCursor ?? EMPTY_PTY_CURSOR
          },
          sinks
        ),
      {
        replay: true
      }
    )
  }

  /** Launch authority comes from the current action, never from a retained manager or a view. */
  async launch(open: OpenPty): Promise<void> {
    if (this.disposed) return
    if (!this.view) throw new Error('Cannot launch a terminal from a preview')
    if (this.startPromise) return this.startPromise
    this.launched = true
    const started = Promise.withResolvers<void>()
    this.startPending = started.promise
    const promise = this.openStream(open, { settleStart: started.resolve }).catch((error) => {
      if (!this.disposed) {
        const message = getErrorMessage(error)
        if (this.behavior.renderErrors && this.lastError === null) {
          this.renderOutput(textEncoder.encode(`\r\n\x1b[31m${message}\x1b[0m\r\n`))
        }
        this.lastError = message
        this.emitError(message)
        this.view?.update({ status: this.rejected ? 'failed' : 'unknown' })
      }
      throw error
    })
    this.startPromise = promise
    try {
      await promise
    } finally {
      started.resolve()
      if (this.startPromise === promise) {
        this.startPromise = null
        this.startPending = null
      }
    }
  }

  private async openStream(open: OpenPty, options: { replay?: boolean; settleStart?: () => void } = {}): Promise<void> {
    this.releaseStream()
    this.lastError = null
    this.emitError(null)
    this.runState = 'starting'
    const generation = this.streamGeneration
    const isCurrent = () => !this.disposed && generation === this.streamGeneration
    const canRender = this.mount !== null && this.terminal !== null
    if (!canRender) this.replayCursor = null
    const cols = this.terminal?.cols ?? 80
    const rows = this.terminal?.rows ?? 24
    try {
      // Use a new view ID per registration: an invoke still in flight after detach must not replace its successor.
      const stream = open(
        { folderPath: this.folderPath, runId: this.id, viewId: crypto.randomUUID(), cols, rows },
        {
          onReplay: (frame) => {
            if (!isCurrent()) return false
            // Web startup still needs to consume the initial replay through Synced. The
            // renderer needs a separate replay from empty even if it mounts in the meantime.
            if (!canRender && (frame.kind === 'reset' || frame.kind === 'output')) return true
            return this.acceptReplay(frame)
          },
          onReconnecting: (reconnecting) => {
            if (isCurrent()) this.setReconnecting(reconnecting)
          }
        }
      )
      if (isCurrent()) this.stream = stream
      else stream.dispose()
      if (options.settleStart) {
        const acknowledged = (stream.started ?? stream.ready)
          .catch((error) => {
            if (isLaunchRejected(error)) this.rejected = true
            throw error
          })
          .finally(options.settleStart)
        await Promise.all([stream.ready, acknowledged])
      } else {
        await stream.ready
      }
      if (!isCurrent()) return
      if (this.runState === 'starting') this.runState = 'running'
      if (!canRender) this.releaseStream()
      else if (this.terminal && (this.terminal.cols !== cols || this.terminal.rows !== rows)) this.fitAndSyncSize()
    } catch (error) {
      if (isCurrent()) {
        this.releaseStream()
      } else if (options.replay) {
        return
      } else if (error instanceof DOMException && error.name === 'AbortError') {
        // The web view was cancelled after its start RPC succeeded.
        return
      }
      throw error
    }
  }

  private acceptReplay(frame: PtyReplay): boolean {
    switch (frame.kind) {
      case 'reset':
        this.resetRenderer()
        this.replayCursor = frame.cursor
        if (frame.lost_bytes > 0) {
          this.renderOutput(textEncoder.encode(`\r\n[${frame.lost_bytes} bytes of terminal history were lost]\r\n`))
        }
        return true
      case 'output': {
        const cursor = this.replayCursor
        if (!cursor || cursor.output_offset !== frame.start_offset) return false
        this.renderOutput(frame.bytes)
        this.replayCursor = { ...cursor, output_offset: frame.start_offset + frame.bytes.length }
        const title = this.titleParser.push(this.textDecoder.decode(frame.bytes, { stream: true }))
        if (title !== null) this.behavior.onTitle?.(title)
        return true
      }
      case 'event': {
        const { sequence, event } = frame
        if (event.run_id !== this.id) return false
        if (event.type === 'synced') {
          this.runState = event.exited ? 'idle' : 'running'
          if (!event.exited) this.view?.update({ status: 'running' })
          this.setReconnecting(false)
        } else {
          const cursor = this.replayCursor
          if (cursor) {
            if (sequence <= cursor.event_sequence) return true
            this.replayCursor = { ...cursor, event_sequence: sequence }
          }
          this.handlePtyEvent(event)
        }
        return true
      }
      case 'closed':
        if (this.runState !== 'idle') this.view?.update({ status: 'unknown' })
        this.releaseStream()
        this.handlePtyEvent({ type: 'error', run_id: this.id, message: frame.message })
        return true
    }
  }

  private resetRenderer(): void {
    this.replayCursor = null
    this.textDecoder = new TextDecoder()
    this.titleParser.reset()
    this.pendingNotice = null
    if (!this.rendererDirty) return
    const container = this.mount?.container
    const hadFocus = container && this.hostEl?.contains(document.activeElement)
    // xterm.reset() leaves parser and partial UTF-8 state intact, so a
    // discontinuity needs a new renderer, not a queued escape sequence.
    this.disposeRenderer()
    this.initializeTerminal()
    if (container && this.hostEl) {
      container.append(this.hostEl)
      this.fitTerminal()
      this.enableWebglRenderer()
      if (hadFocus) this.focus()
    }
  }

  private handlePtyEvent(event: PtyEvent): void {
    if (event.type === 'started') {
      this.setReconnecting(false)
      this.lastError = null
      this.emitError(null)
      this.behavior.onEvent(event)
    } else if (event.type === 'exit') {
      this.runState = 'idle'
      this.setReconnecting(false)
      this.behavior.onEvent(event)
      this.renderOutput(textEncoder.encode('\r\n\x1b[33m[Process exited]\x1b[0m\r\n'))
    } else if (event.type === 'error') {
      this.lastError = event.message ?? 'Unknown PTY error'
      this.emitError(this.lastError)
      if (this.behavior.renderErrors) {
        this.renderOutput(textEncoder.encode(`\r\n\x1b[31m${this.lastError}\x1b[0m\r\n`))
      }
      this.behavior.onEvent(event)
    }
  }

  release(): void {
    if (this.disposed) return
    this.disposed = true
    this.releaseStream()
    this.disposeSurface()
  }

  /** Host actions wait for a submitted start so they cannot overtake it. */
  async awaitStart(): Promise<void> {
    await this.startPending
  }

  private disposeSurface(): void {
    this.setReconnecting(false)
    this.reconnectListeners.clear()
    this.detach()
    this.disposeRenderer()
    this.errorListeners.clear()
    this.pendingNotice = null
  }

  private disposeRenderer(): void {
    this.inputDisposable?.dispose()
    this.inputDisposable = null
    this.oscDisposable?.dispose()
    this.oscDisposable = null
    this.webglContextLossDisposable?.dispose()
    this.webglContextLossDisposable = null
    this.webglAddon?.dispose()
    this.linkProviderDisposable?.dispose()
    this.linkProviderDisposable = null
    this.fontDisposable?.dispose()
    this.fontDisposable = null
    this.terminal?.dispose()
    this.terminal = null
    this.fitAddon = null
    this.imageAddon = null
    this.webglAddon = null
    this.hostEl?.remove()
    this.hostEl = null
    this.replayCursor = null
    this.rendererDirty = false
  }

  sendText(text: string): void {
    this.setCtrlArmed(false)
    this.writeToPty(text)
  }

  setCtrlArmed(armed: boolean): void {
    if (this.ctrlArmed === armed) return
    this.ctrlArmed = armed
    for (const listener of this.ctrlListeners) listener(armed)
  }

  registerCtrlListener(listener: (armed: boolean) => void): () => void {
    this.ctrlListeners.add(listener)
    listener(this.ctrlArmed)
    return () => {
      this.ctrlListeners.delete(listener)
    }
  }

  private renderOutput(bytes: Uint8Array): void {
    if (this.terminal) {
      this.terminal.write(bytes)
      this.rendererDirty = true
    } else {
      this.pendingNotice = bytes
    }
  }

  private enableWebglRenderer(): void {
    if (!this.terminal) return

    try {
      const addon = new WebglAddon()
      this.webglContextLossDisposable = addon.onContextLoss(() => {
        addon.dispose()
        this.webglAddon = null
        this.webglContextLossDisposable?.dispose()
        this.webglContextLossDisposable = null
        console.warn('WebGL terminal renderer lost its context; using DOM renderer.')
      })
      this.terminal.loadAddon(addon)
      this.webglAddon = addon
    } catch (error) {
      this.webglContextLossDisposable?.dispose()
      this.webglContextLossDisposable = null
      this.webglAddon = null
      console.warn('WebGL terminal renderer unavailable; using DOM renderer.', error)
    }
  }

  private initializeTerminal(): void {
    this.hostEl = document.createElement('div')
    this.hostEl.className = 'terminal-session-host'
    Object.assign(this.hostEl.style, {
      width: '100%',
      height: '100%'
    })

    const linkHandlers = {
      activate: (event: MouseEvent, text: string) => {
        if (!(event.ctrlKey || event.metaKey)) return
        this.view?.openLink(text)
      },
      hover: (_event: MouseEvent, text: string) => {
        if (this.hostEl) this.hostEl.title = `Ctrl+click to follow: ${text}`
      },
      leave: () => {
        if (this.hostEl) this.hostEl.title = ''
      }
    }
    this.terminal = new Terminal({
      ...terminalOptions(),
      disableStdin: !this.view,
      linkHandler: this.view ? { ...linkHandlers, allowNonHttpProtocols: true } : { activate() {} }
    })
    this.fontDisposable = followTerminalFont(this.terminal, () => this.fitAndSyncSize())
    this.fitAddon = new FitAddon()
    // xterm core does not render SIXEL / iTerm images; it needs the parser addon.
    // Kitty stays off: the addon lacks Unicode placeholders (U=1) yet would answer
    // Kitty queries, so placement-aware CLIs would draw placeholder glyphs over text.
    this.imageAddon = new ImageAddon({ kittySupport: false })
    this.terminal.loadAddon(this.fitAddon)
    this.terminal.loadAddon(this.imageAddon)
    if (this.view) {
      this.linkProviderDisposable = this.terminal.registerLinkProvider(
        new TerminalLinkProvider(this.terminal, linkHandlers)
      )
    } else {
      // Do not let retained OSC 8 hyperlinks reach xterm's default browser opener.
      this.oscDisposable = this.terminal.parser.registerOscHandler(8, () => true)
    }
    this.terminal.open(this.hostEl)
    // xterm creates its joiner service in open(); registering earlier throws.
    this.terminal.registerCharacterJoiner(joinLigatures)

    this.terminal.attachCustomKeyEventHandler((ev) => {
      const action = resolveTerminalKey(ev)
      if (!this.view && action.kind !== 'copy-or-sigint') return false
      switch (action.kind) {
        case 'pass':
          return true
        case 'browser':
          return false
        case 'send-pty':
          ev.preventDefault()
          this.writeToPty(action.bytes)
          return false
        case 'paste-text-or-image':
          ev.preventDefault()
          void this.handlePasteKey(false)
          return false
        case 'paste-text-only':
          ev.preventDefault()
          void this.handlePasteKey(true)
          return false
        case 'copy-or-sigint':
          // Only the manager can see the live selection, so the decision
          // lives here while the policy (which key + when) stays in the
          // keymap. With a selection, copy to OS clipboard; without, let
          // xterm send SIGINT like a real terminal.
          if (this.terminal?.hasSelection()) {
            const text = this.terminal.getSelection()
            platform.clipboard.writeText(text).catch((err) => {
              console.warn('Ctrl+C copy failed:', err)
            })
            this.terminal.clearSelection()
            ev.preventDefault()
            return false
          }
          return true
        default: {
          // Forces a compile error if a new KeyAction kind is added
          // to terminalKeymap.ts without a case here. Default returns
          // true (pass-through) so a forgotten variant degrades to
          // xterm's native handling rather than silently swallowing
          // the keypress.
          const _exhaustive: never = action
          void _exhaustive
          return true
        }
      }
    })

    // A preview permits explicit copy, never clipboard escape writes or PTY input.
    if (!this.view) return

    // Handle OSC 52 clipboard sequences from TUI apps (helix, neovim, …).
    // Format: \x1b]52;<target>;<base64-data>\x07
    this.oscDisposable = this.terminal.parser.registerOscHandler(52, (data) => {
      const sepIdx = data.indexOf(';')
      if (sepIdx === -1) return false
      const payload = data.slice(sepIdx + 1)
      if (payload === '?') return false // clipboard query — not supported
      try {
        const raw = atob(payload)
        const bytes = Uint8Array.from(raw, (c) => c.charCodeAt(0))
        const text = new TextDecoder().decode(bytes)
        platform.clipboard.writeText(text).catch((err) => {
          console.error('OSC 52 clipboard write failed:', err)
        })
      } catch {
        // invalid base64
      }
      return true
    })

    this.inputDisposable = this.terminal.onData((data) => {
      if (this.ctrlArmed) {
        const modified = applyCtrlModifier(data)
        if (modified !== null) {
          this.setCtrlArmed(false)
          this.writeToPty(modified)
          return
        }
      }
      this.writeToPty(data)
    })
  }

  /**
   * Handle Ctrl+V or Ctrl+Shift+V: read the OS clipboard and deliver
   * text as a bracketed paste. If the clipboard has no text (e.g.
   * image-only), emit the kitty-mode Ctrl+V sequence so image-aware
   * agents (Claude Code, Codex) can still attach the image.
   *
   * Ctrl+Shift+V always ends after the text-paste attempt — the
   * Shift modifier signals "terminal paste" and must not fall back
   * into the agent's image-paste path, which would surprise users
   * expecting classic terminal semantics.
   */
  private async handlePasteKey(shiftHeld: boolean): Promise<void> {
    let text = ''
    try {
      text = (await platform.clipboard.readText()) ?? ''
    } catch (error) {
      console.warn('clipboard read failed:', error)
    }

    if (text.length > 0) {
      // Strip any embedded paste-end sequence so a hostile clipboard
      // payload can't break out of the bracketed-paste envelope and
      // inject commands into the agent's interpreter. Real terminals
      // do the same filtering.
      const safe = text.replaceAll('\x1b[201~', '')
      this.writeToPty(`\x1b[200~${safe}\x1b[201~`)
      return
    }

    if (shiftHeld) return

    // No text on the clipboard — let image-aware TUIs grab whatever
    // is there by forwarding the kitty-encoded Ctrl+V byte sequence.
    this.writeToPty('\x1b[118;5u')
  }

  private writeToPty(data: string): void {
    if (!this.isPtyActive() || !this.behavior.canInteract()) return
    const encoded = textEncoder.encode(data)
    this.stream?.write(encoded).catch((error) => {
      console.error('Terminal write error:', error)
    })
  }

  private fitAndSyncSize(): void {
    this.fitTerminal()
    if (this.isPtyActive() && this.terminal && this.behavior.canInteract()) {
      void this.stream?.resize(this.terminal.cols, this.terminal.rows).catch(() => {})
    }
  }

  private fitTerminal(): void {
    try {
      this.fitAddon?.fit()
    } catch {
      // Ignore fit failures while a container is hidden or mid-layout.
    }
  }

  private releaseStream(): void {
    this.streamGeneration++
    this.runState = 'idle'
    this.stream?.dispose()
    this.stream = null
    this.setReconnecting(false)
  }

  private emitError(message: string | null): void {
    for (const listener of this.errorListeners) {
      listener(message)
    }
  }
}
