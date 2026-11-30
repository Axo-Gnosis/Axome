import { backend } from '$lib/api/backend'
import type { PtySinks, PtyStreamHandle, PtyViewParams } from '$lib/api/transport'
import { resolveTerminalKey } from './terminalKeymap'
import type { TerminalBehavior, TerminalViewBindings } from './behaviors'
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
import { splitRemotePath } from '$lib/utils/paths'

const textEncoder = new TextEncoder()

type ErrorListener = (message: string | null) => void
type OpenPty = (params: PtyViewParams, sinks: PtySinks) => PtyStreamHandle
type SurfaceMount = { container: HTMLElement }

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
  // A restart may reuse the run ID; callbacks belong to one stream, not just that ID.
  private streamGeneration = 0
  private openedRun = false
  private runState: 'idle' | 'starting' | 'running' = 'idle'
  // A manager can represent an existing host run before it has opened a stream.
  private stopNeeded = true
  private disposed = false
  private lastError: string | null = null
  // Keep explicit starts single-flight, even if the surface changes during setup.
  private startPromise: Promise<void> | null = null
  private stopPromise: Promise<void> | null = null
  private textDecoder = new TextDecoder()
  private readonly titleParser = new TerminalTitleParser()
  private readonly errorListeners = new Set<ErrorListener>()
  private reconnecting = false
  private readonly reconnectListeners = new Set<(reconnecting: boolean) => void>()
  private stopRemoteStatus: (() => void) | null = null

  // Hidden sessions defer xterm parsing until attached again.
  private static readonly DEFERRED_BYTES_CAP = 4 * 1024 * 1024
  private deferredOutput: Uint8Array[] = []
  private deferredByteCount = 0

  constructor(
    readonly id: string,
    readonly folderPath: string,
    readonly behavior: TerminalBehavior,
    private readonly view: TerminalViewBindings
  ) {
    if (splitRemotePath(folderPath) && platform.native) {
      void platform.native.remotes
        .onRunStatus((event) => {
          if (this.disposed || this.runState === 'idle' || event.runId !== this.id) return
          this.setReconnecting(event.state === 'reconnecting')
        })
        .then((stop) => {
          if (this.disposed) stop()
          else this.stopRemoteStatus = stop
        })
        .catch((error) => console.error('Remote run status listener failed:', error))
    }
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
    if (container && this.hostEl?.parentElement === container && this.view.canFocus()) this.terminal?.focus()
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
    return {
      ready: this.mountTerminal(mount),
      attachRun: () => this.attachRun(mount),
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

    // Drain bytes that arrived while we were detached. One concatenated
    // write minimizes xterm parser overhead vs. per-chunk replay; xterm
    // chunks the work internally across frames anyway.
    this.flushDeferredBytes()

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
    this.releaseStream()
    this.resizeObserver?.disconnect()
    this.resizeObserver = null
    this.webglContextLossDisposable?.dispose()
    this.webglContextLossDisposable = null
    this.webglAddon?.dispose()
    this.webglAddon = null

    if (this.hostEl?.parentElement === container) container.removeChild(this.hostEl)
  }

  private async attachRun(mount: SurfaceMount): Promise<void> {
    // A successful local stop removes the run and its archive; there is nothing to replay.
    const canAttach = () =>
      this.mount === mount && !this.disposed && !this.stream && !this.stopPromise && this.stopNeeded
    if (!canAttach()) return
    if (this.startPromise) {
      await this.startPromise
      if (!canAttach()) return
    }
    await this.openStream(
      (params, sinks) => backend.pty.attach({ ...params, terminal: this.behavior.identity }, sinks),
      {
        replay: true
      }
    )
  }

  /** Launch authority comes from the current action, never from a retained manager or a view. */
  async launch(open: OpenPty, { clear = false } = {}): Promise<void> {
    if (this.disposed) return
    if (this.startPromise) return this.startPromise
    const promise = (async () => {
      if ((this.openedRun && this.stopNeeded) || this.stopPromise) await this.stopPty(false)
      if (this.disposed) return
      try {
        await this.openStream(open, { clear })
      } catch (error) {
        if (!this.disposed && !this.stopPromise) {
          if (this.behavior.renderErrors && this.lastError === null) {
            this.renderOutput(textEncoder.encode(`\r\n\x1b[31m${String(error)}\x1b[0m\r\n`))
          }
          this.lastError = String(error)
          this.emitError(this.lastError)
          this.behavior.onEvent({ type: 'error', run_id: this.id, message: this.lastError })
        }
        throw error
      }
    })()
    this.startPromise = promise
    try {
      await promise
    } finally {
      if (this.startPromise === promise) this.startPromise = null
    }
  }

  private async openStream(open: OpenPty, options: { replay?: boolean; clear?: boolean }): Promise<void> {
    this.releaseStream()
    if (options.clear) this.terminal?.clear()
    this.textDecoder = new TextDecoder()
    this.titleParser.reset()
    this.lastError = null
    this.emitError(null)
    this.stopNeeded = true
    this.runState = 'starting'
    const generation = this.streamGeneration
    const isCurrent = () => !this.disposed && generation === this.streamGeneration
    const cols = this.terminal?.cols ?? 80
    const rows = this.terminal?.rows ?? 24
    let replaceTranscript = options.replay
    const prepareReplay = () => {
      if (!replaceTranscript) return
      replaceTranscript = false
      // New registrations replay from zero. Queue a reset ahead of the replay bytes.
      this.terminal?.write('\x1bc')
      this.deferredOutput = []
      this.deferredByteCount = 0
    }
    try {
      // Use a new view ID per registration: an invoke still in flight after detach must not replace its successor.
      const stream = open(
        { folderPath: this.folderPath, runId: this.id, viewId: crypto.randomUUID(), cols, rows },
        {
          onOutput: (data) => {
            if (!isCurrent()) return
            prepareReplay()
            this.handleOutput(data)
          },
          onEvent: (event) => {
            if (!isCurrent() || event.run_id !== this.id) return
            if (event.type !== 'error') prepareReplay()
            if (event.type !== 'synced') this.handlePtyEvent(event)
          }
        }
      )
      if (isCurrent()) this.stream = stream
      else stream.dispose()
      await stream.ready
      if (!options.replay) this.openedRun = true
      if (!isCurrent()) return
      this.openedRun = true
      if (this.runState === 'starting') this.runState = 'running'
      if (!this.mount) this.releaseStream()
      else if (this.terminal && (this.terminal.cols !== cols || this.terminal.rows !== rows)) this.fitAndSyncSize()
    } catch (error) {
      if (isCurrent()) {
        this.releaseStream()
      } else if (options.replay) {
        return
      } else if (error instanceof DOMException && error.name === 'AbortError') {
        // The web view was cancelled after its start RPC succeeded.
        this.openedRun = true
        return
      }
      throw error
    }
  }

  private handleOutput(bytes: Uint8Array): void {
    const text = this.textDecoder.decode(bytes, { stream: true })
    const title = this.titleParser.push(text)
    if (title !== null) {
      this.behavior.onTitle?.(title)
    }
    this.renderOutput(bytes)
  }

  private handlePtyEvent(event: PtyEvent): void {
    if (event.type === 'started') {
      this.openedRun = true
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

  stopPty(waitForStart = true): Promise<void> {
    if (this.stopPromise) return this.stopPromise
    const pendingStart = waitForStart ? this.startPromise : null
    const stop = (async () => {
      await pendingStart?.catch(() => {})
      if (!this.stopNeeded) return
      await this.behavior.stop(this.id)
      this.stopNeeded = false
      this.openedRun = false
      this.releaseStream()
      if (!this.disposed) this.behavior.onEvent({ type: 'exit', run_id: this.id })
    })()
    this.stopPromise = stop.finally(() => {
      this.stopPromise = null
    })
    return this.stopPromise
  }

  dispose(): void {
    if (this.disposed) return
    this.disposed = true
    if (this.stopNeeded || this.startPromise) void this.stopPty().catch(() => {})
    this.releaseStream()
    this.disposeSurface()
  }

  private disposeSurface(): void {
    this.stopRemoteStatus?.()
    this.stopRemoteStatus = null
    this.setReconnecting(false)
    this.reconnectListeners.clear()
    this.detach()
    this.inputDisposable?.dispose()
    this.inputDisposable = null
    this.oscDisposable?.dispose()
    this.oscDisposable = null
    this.webglContextLossDisposable?.dispose()
    this.webglContextLossDisposable = null
    this.linkProviderDisposable?.dispose()
    this.linkProviderDisposable = null
    this.fontDisposable?.dispose()
    this.fontDisposable = null
    this.terminal?.dispose()
    this.terminal = null
    this.fitAddon = null
    this.imageAddon = null
    this.webglAddon = null
    this.hostEl = null
    this.errorListeners.clear()
    this.deferredOutput = []
    this.deferredByteCount = 0
  }

  sendText(text: string): void {
    this.writeToPty(text)
  }

  private renderOutput(bytes: Uint8Array): void {
    if (this.mount && this.terminal) {
      this.terminal.write(bytes)
      return
    }
    this.deferredOutput.push(bytes)
    this.deferredByteCount += bytes.byteLength
    // Drop oldest chunks to stay within the cap, but always keep the newest.
    while (this.deferredByteCount > TerminalManager.DEFERRED_BYTES_CAP && this.deferredOutput.length > 1) {
      this.deferredByteCount -= this.deferredOutput.shift()!.byteLength
    }
  }

  private flushDeferredBytes(): void {
    if (this.deferredOutput.length === 0 || !this.terminal) return
    const merged = new Uint8Array(this.deferredByteCount)
    let offset = 0
    for (const chunk of this.deferredOutput) {
      merged.set(chunk, offset)
      offset += chunk.byteLength
    }
    this.deferredOutput = []
    this.deferredByteCount = 0
    this.terminal.write(merged)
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
        this.view.openLink(text)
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
      linkHandler: { ...linkHandlers, allowNonHttpProtocols: true }
    })
    this.fontDisposable = followTerminalFont(this.terminal, () => this.fitAndSyncSize())
    this.fitAddon = new FitAddon()
    // xterm core does not render SIXEL / iTerm images; it needs the parser addon.
    // Kitty stays off: the addon lacks Unicode placeholders (U=1) yet would answer
    // Kitty queries, so placement-aware CLIs would draw placeholder glyphs over text.
    this.imageAddon = new ImageAddon({ kittySupport: false })
    this.terminal.loadAddon(this.fitAddon)
    this.terminal.loadAddon(this.imageAddon)
    this.linkProviderDisposable = this.terminal.registerLinkProvider(
      new TerminalLinkProvider(this.terminal, linkHandlers)
    )
    this.terminal.open(this.hostEl)
    // xterm creates its joiner service in open(); registering earlier throws.
    this.terminal.registerCharacterJoiner(joinLigatures)

    this.terminal.attachCustomKeyEventHandler((ev) => {
      const action = resolveTerminalKey(ev)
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
