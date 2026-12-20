import { backend } from '$lib/api/backend'
import type { StreamHandle } from '$lib/api/client.streams'
import { filePathToLanguage, isBinaryFile } from '$lib/features/editor/languageMap'
import {
  modelWorkspacePath,
  preloadTextModel,
  releaseTextModelPreviews,
  REMOTE_MODEL_SCHEME,
  setDefinitionTargets
} from '$lib/features/editor/renderers/monaco/text/modelCache'
import type { LspDocumentSelector, LspEvent, LspServerSettingsEntry } from '$lib/types/backend'
import { splitLocation } from '$lib/utils/location'
import { basename, toProjectRelativePath } from '$lib/utils/paths'
import { platform } from '$lib/platform'

const LSP_MARKER_OWNER = 'axome-lsp'
const TEXT_DOCUMENT_SYNC_FULL = 1
const TEXT_DOCUMENT_SYNC_INCREMENTAL = 2
const LSP_INSTANCE_IDLE_STOP_MS = 30_000
/** Deadline for a server reply. Generous: `initialize` on a cold index is slow. */
const LSP_REQUEST_TIMEOUT_MS = 60_000
let monacoRef: Monaco | null = null

type Monaco = typeof import('monaco-editor')
type MonacoModel = import('monaco-editor').editor.ITextModel
type MonacoPosition = import('monaco-editor').Position
type MonacoHover = import('monaco-editor').languages.Hover
type MonacoLocation = import('monaco-editor').languages.Location
type MonacoCompletionList = import('monaco-editor').languages.CompletionList
type MonacoTextEdit = import('monaco-editor').languages.TextEdit
type MonacoDisposable = import('monaco-editor').IDisposable
type MonacoContentChangeEvent = import('monaco-editor').editor.IModelContentChangedEvent
type MonacoSelectionOrPosition = import('monaco-editor').IRange | import('monaco-editor').IPosition

type OpenLspText = (
  folderPath: string,
  filePath: string,
  reveal: ReturnType<typeof toEditorRevealTarget> | null
) => Promise<unknown>
let openLspText: OpenLspText | null = null

type JsonRpcId = number

function changedLspServerIds(oldEntries: LspServerSettingsEntry[], newEntries: LspServerSettingsEntry[]): Set<string> {
  const oldById = new Map(oldEntries.map((entry) => [entry.server.server_definition_id, JSON.stringify(entry.config)]))
  const newById = new Map(newEntries.map((entry) => [entry.server.server_definition_id, JSON.stringify(entry.config)]))
  const changed = new Set<string>()

  for (const [serverId, serialized] of newById) {
    if (oldById.get(serverId) !== serialized) changed.add(serverId)
  }
  for (const serverId of oldById.keys()) {
    if (!newById.has(serverId)) changed.add(serverId)
  }

  return changed
}

interface DocumentContext {
  folderPath: string
}

interface ManagedDocument {
  model: MonacoModel
  context: DocumentContext
  version: number
  attachments: Set<string>
  openBy: Set<string>
  diagnosticsByServer: Map<string, unknown[]>
  changeDisposable: MonacoDisposable
}

interface PendingRequest {
  resolve: (value: unknown) => void
  reject: (error: unknown) => void
  method: string
}

interface ServerInstance {
  key: string
  sessionId: string
  folderPath: string
  /** Set when the workspace runs on a daemon: LSP URIs carry no workspace prefix. */
  remoteServer: string | null
  /** `folderPath` as the server sees it: always host-absolute. */
  rootLspPath: string
  order: number
  entry: LspServerSettingsEntry
  status: 'starting' | 'ready' | 'failed'
  syncKind: number
  capabilities: Record<string, unknown> | null
  pending: Map<JsonRpcId, PendingRequest>
  nextRequestId: number
  documents: Set<string>
  startPromise: Promise<void> | null
  stream: StreamHandle<void> | null
  /** Set once teardown starts: an exit event, an idle timer and a refresh all stop the same instance. */
  stopPromise: Promise<void> | null
  settings: unknown
  idleStopTimer: ReturnType<typeof setTimeout> | null
}

class LspRegistry {
  private registeredLanguages = new Set<string>()
  private documents = new Map<string, ManagedDocument>()
  private serverInstances = new Map<string, ServerInstance>()
  private serverEntriesByFolder = new Map<string, Promise<LspServerSettingsEntry[]>>()
  /** Each folder lifetime has its own in-flight definition reads, even across a quick release and reopen. */
  private knownFolders = new Map<string, Map<string, Promise<boolean>>>()
  /** Teardown in flight per instance key, awaited by the next start for that key. */
  private stopsByKey = new Map<string, Promise<void>>()
  /** Includes removed instances until their host acknowledges process exit. */
  private stoppingInstances = new Set<ServerInstance>()
  private editorOpenerRegistered = false

  ensureMonaco(monaco: Monaco): void {
    monacoRef = monaco
    this.registerEditorOpener(monaco)
  }

  async attachModel(model: MonacoModel, context: DocumentContext): Promise<void> {
    if (!monacoRef) return

    const uri = model.uri.toString()
    this.detachModel(model)
    if (!this.knownFolders.has(context.folderPath)) this.knownFolders.set(context.folderPath, new Map())

    const document: ManagedDocument = {
      model,
      context,
      version: 1,
      attachments: new Set(),
      openBy: new Set(),
      diagnosticsByServer: new Map(),
      changeDisposable: model.onDidChangeContent((event) => {
        void this.handleDocumentChange(uri, event)
      })
    }

    this.documents.set(uri, document)

    try {
      await this.attachMatchingServers(document)
    } catch (error) {
      console.error('Failed to attach LSP model', error)
    }
  }

  detachModel(model: MonacoModel) {
    const uri = model.uri.toString()
    const document = this.documents.get(uri)
    if (!document) return

    document.changeDisposable.dispose()

    for (const key of document.attachments) {
      const instance = this.serverInstances.get(key)
      if (!instance) continue
      instance.documents.delete(uri)
      void this.closeDocument(instance, document)
      if (instance.documents.size === 0) this.scheduleIdleStop(instance)
    }

    this.documents.delete(uri)
    setDefinitionTargets(document.model, null)
    this.clearMarkers(document.model)
  }

  invalidateServerEntries(folderPath?: string) {
    if (folderPath) {
      this.serverEntriesByFolder.delete(folderPath)
      return
    }
    this.serverEntriesByFolder.clear()
  }

  async refreshFolder(folderPath: string, current: () => boolean = () => true): Promise<void> {
    const oldEntries = await this.serverEntriesByFolder.get(folderPath)?.catch(() => [])
    if (!current()) return
    this.invalidateServerEntries(folderPath)
    const newEntries = await this.getFolderServerEntries(folderPath)
    if (!current()) return
    const changedServerIds = changedLspServerIds(oldEntries ?? [], newEntries)
    if (changedServerIds.size === 0) return

    const instances = [...this.serverInstances.values()].filter(
      (instance) =>
        instance.folderPath === folderPath && changedServerIds.has(instance.entry.server.server_definition_id)
    )
    await Promise.all(instances.map((instance) => this.stopInstance(instance)))
    if (!current()) return

    const documents = [...this.documents.values()].filter((document) => document.context.folderPath === folderPath)
    await Promise.all(
      documents.map((document) =>
        this.attachMatchingServers(document, (entry) => changedServerIds.has(entry.server.server_definition_id))
      )
    )
  }

  async refreshAllFolders(): Promise<void> {
    const folderPaths = new Set([
      ...this.knownFolders.keys(),
      ...[...this.serverInstances.values()].map((instance) => instance.folderPath)
    ])
    await Promise.all([...folderPaths].map((folderPath) => this.refreshFolder(folderPath)))
  }

  /** Forget the folder and stop its servers; called when the workbench releases the folder. */
  async releaseFolder(folderPath: string): Promise<void> {
    this.knownFolders.delete(folderPath)
    for (const document of this.documents.values()) {
      if (document.context.folderPath === folderPath) setDefinitionTargets(document.model, null)
    }
    releaseTextModelPreviews(folderPath)
    this.serverEntriesByFolder.delete(folderPath)
    const instances = new Set(
      [...this.serverInstances.values(), ...this.stoppingInstances].filter(
        (instance) => instance.folderPath === folderPath
      )
    )
    await Promise.all([...instances].map((instance) => this.stopInstance(instance)))
  }

  async restartServerDefinition(serverDefinitionId: string, isActive: () => boolean): Promise<void> {
    if (!isActive()) return
    const matchingInstances = [...this.serverInstances.values()].filter(
      (instance) => instance.entry.server.server_definition_id === serverDefinitionId
    )

    await Promise.all(matchingInstances.map((instance) => this.stopInstance(instance)))
    if (!isActive()) return

    await Promise.all(
      [...this.documents.values()].map((document) =>
        this.attachMatchingServers(document, (entry) => entry.server.server_definition_id === serverDefinitionId)
      )
    )
  }

  async provideHover(model: MonacoModel, position: MonacoPosition): Promise<MonacoHover | null> {
    const document = await this.getReadyDocument(model)
    if (!document) return null

    const params = {
      textDocument: { uri: lspUriForModel(model) },
      position: toLspPosition(position)
    }

    const responses = await this.requestAll(document, 'textDocument/hover', params, (instance) =>
      Boolean((instance.capabilities ?? {}).hoverProvider)
    )

    const contents: import('monaco-editor').IMarkdownString[] = []
    let hoverRange: import('monaco-editor').IRange | undefined

    for (const response of responses) {
      if (!response || typeof response !== 'object') continue
      const hover = response as { contents?: unknown; range?: unknown }
      if (!hoverRange && hover.range) {
        hoverRange = fromLspRange(hover.range)
      }
      contents.push(...toMarkdownContents(hover.contents))
    }

    return contents.length > 0 ? { contents, range: hoverRange } : null
  }

  async provideDefinition(model: MonacoModel, position: MonacoPosition): Promise<MonacoLocation[] | null> {
    const document = await this.getReadyDocument(model)
    if (!document) return null

    const params = {
      textDocument: { uri: lspUriForModel(model) },
      position: toLspPosition(position)
    }

    const primary = await this.requestPrimary(document, 'textDocument/definition', params, (instance) =>
      Boolean((instance.capabilities ?? {}).definitionProvider)
    )
    if (this.documents.get(model.uri.toString()) !== document || !this.knownFolders.has(document.context.folderPath)) {
      return null
    }
    const locations = primary ? toMonacoLocations(primary.result, primary.instance) : null
    setDefinitionTargets(model, locations)
    return this.materializeLocations(document, locations)
  }

  async provideDocumentFormattingEdits(model: MonacoModel): Promise<MonacoTextEdit[]> {
    const document = await this.getReadyDocument(model)
    if (!document) return []

    const primary = await this.requestPrimary(
      document,
      'textDocument/formatting',
      {
        textDocument: { uri: lspUriForModel(model) },
        options: {
          tabSize: model.getOptions().tabSize,
          insertSpaces: model.getOptions().insertSpaces
        }
      },
      (instance) => Boolean((instance.capabilities ?? {}).documentFormattingProvider)
    )

    const edits = primary?.result
    return Array.isArray(edits) ? edits.map(toMonacoTextEdit).filter(isPresent) : []
  }

  async provideCompletionItems(model: MonacoModel, position: MonacoPosition): Promise<MonacoCompletionList> {
    const document = await this.getReadyDocument(model)
    if (!document) return { suggestions: [] }

    const params = {
      textDocument: { uri: lspUriForModel(model) },
      position: toLspPosition(position)
    }

    const responses = await this.requestAll(document, 'textDocument/completion', params, (instance) =>
      Boolean((instance.capabilities ?? {}).completionProvider)
    )

    const suggestions = responses.flatMap((response) =>
      completionItemsFromResponse(response).map((item) => toMonacoCompletionItem(item, model, position))
    )

    return { suggestions }
  }

  ensureLanguageProviders(monaco: Monaco, languageIds: string[]): void {
    for (const languageId of languageIds) {
      if (this.registeredLanguages.has(languageId)) continue
      this.registeredLanguages.add(languageId)

      monaco.languages.registerHoverProvider(languageId, {
        provideHover: (model, position) => this.provideHover(model, position)
      })

      monaco.languages.registerDefinitionProvider(languageId, {
        provideDefinition: (model, position) => this.provideDefinition(model, position)
      })

      monaco.languages.registerCompletionItemProvider(languageId, {
        triggerCharacters: ['.', ':', '"', "'", '/', '-', '<', ' '],
        provideCompletionItems: (model, position) => this.provideCompletionItems(model, position)
      })
    }
  }

  getDocumentContext(model: MonacoModel): DocumentContext | null {
    return this.documents.get(model.uri.toString())?.context ?? null
  }

  private registerEditorOpener(monaco: Monaco) {
    if (this.editorOpenerRegistered) return

    monaco.editor.registerEditorOpener({
      openCodeEditor: async (source, resource, selectionOrPosition) => {
        const sourceModel = source.getModel()
        if (!sourceModel) return false

        if (sourceModel.uri.toString() === resource.toString()) {
          applyEditorSelection(source, selectionOrPosition)
          source.focus()
          return true
        }

        const targetPath = modelWorkspacePath(resource)
        if (!targetPath || isBinaryFile(targetPath)) return false

        const context = this.resolveTargetContext(sourceModel.uri.toString(), targetPath)
        if (!context) return false

        const relativePath = toProjectRelativePath(context.folderPath, targetPath) || null
        const openText = openLspText
        if (!relativePath || !openText) return false

        const folder = this.knownFolders.get(context.folderPath)
        const modelReady = await this.ensureFileModel(resource, context)
        if (!modelReady || openText !== openLspText || folder !== this.knownFolders.get(context.folderPath)) {
          return false
        }

        await openText(
          context.folderPath,
          relativePath,
          selectionOrPosition ? toEditorRevealTarget(selectionOrPosition) : null
        )
        return true
      }
    })

    this.editorOpenerRegistered = true
  }

  private async getFolderServerEntries(folderPath: string): Promise<LspServerSettingsEntry[]> {
    const cached = this.serverEntriesByFolder.get(folderPath)
    if (cached) return cached

    const promise = backend.lsp.listServers(folderPath).catch((error) => {
      if (this.serverEntriesByFolder.get(folderPath) === promise) this.serverEntriesByFolder.delete(folderPath)
      throw error
    })
    this.serverEntriesByFolder.set(folderPath, promise)
    return promise
  }

  private ensureServerInstance(context: DocumentContext, entry: LspServerSettingsEntry, order: number): ServerInstance {
    const key = `${entry.server.server_definition_id}:${context.folderPath}`
    const existing = this.serverInstances.get(key)
    if (existing) return existing

    const remote = splitLocation(context.folderPath)
    const settings = entry.config.settings ?? null
    const instance: ServerInstance = {
      key,
      // Views of the same folder share one session within this client, but a
      // different window or browser tab needs its own stream lease.
      sessionId: `${key}@${platform.clientId}`,
      folderPath: context.folderPath,
      remoteServer: remote.host,
      rootLspPath: remote.path,
      order,
      entry,
      status: 'starting',
      syncKind: TEXT_DOCUMENT_SYNC_FULL,
      capabilities: null,
      pending: new Map(),
      nextRequestId: 1,
      documents: new Set(),
      stream: null,
      startPromise: null,
      stopPromise: null,
      settings,
      idleStopTimer: null
    }

    this.serverInstances.set(key, instance)
    instance.startPromise = this.startServer(instance)
    return instance
  }

  private async startServer(instance: ServerInstance, replaceOrphan = true): Promise<void> {
    try {
      // One lease per session id, and a duplicate start is refused: wait for the
      // previous instance's stop to release the id before claiming it again.
      await this.stopsByKey.get(instance.key)
      // Stopped while waiting: never claim the id back for a dead instance.
      if (this.serverInstances.get(instance.key) !== instance) {
        instance.status = 'failed'
        return
      }

      const stream = backend.lsp.start(
        instance.sessionId,
        instance.folderPath,
        instance.entry.server.server_definition_id,
        instance.folderPath,
        { onEvent: (event) => this.onServerEvent(instance, event) }
      )
      instance.stream = stream
      await stream.ready
      if (this.serverInstances.get(instance.key) !== instance) return

      const initializeResult = (await this.request(instance, 'initialize', {
        processId: null,
        clientInfo: { name: 'Axome' },
        rootUri: modelPathToFileUri(instance.rootLspPath),
        rootPath: instance.rootLspPath,
        initializationOptions: instance.entry.server.initialization_options ?? undefined,
        capabilities: clientCapabilities(),
        workspaceFolders: [
          {
            uri: modelPathToFileUri(instance.rootLspPath),
            name: basename(instance.rootLspPath)
          }
        ]
      })) as { capabilities?: Record<string, unknown> } | null

      instance.capabilities = initializeResult?.capabilities ?? {}
      instance.syncKind = getTextDocumentSyncKind(instance.capabilities?.textDocumentSync)
      instance.status = 'ready'

      await this.notify(instance, 'initialized', {})
      if (instance.settings != null) {
        await this.notify(instance, 'workspace/didChangeConfiguration', {
          settings: instance.settings
        })
      }

      for (const uri of instance.documents) {
        const document = this.documents.get(uri)
        if (document) {
          await this.openDocument(instance, document)
        }
      }
    } catch (error) {
      instance.stream?.dispose()
      instance.stream = null
      if (this.serverInstances.get(instance.key) !== instance) return
      if (replaceOrphan && isLspAlreadyActive(error)) {
        // A desktop reload keeps the window label and can leave an orphan to
        // replace. Web reconnects reuse this document's ID, but a reload gets a
        // new ID and the host cleans up sessions when their control socket closes.
        try {
          await backend.lsp.stop(instance.sessionId)
        } catch (stopError) {
          console.warn(`Failed to release orphaned LSP session ${instance.sessionId}`, stopError)
        }
        return this.startServer(instance, false)
      }
      // Drop the key so the next attach retries instead of adopting a
      // tombstone: `ensureServerInstance` returns whatever holds the key.
      if (this.serverInstances.get(instance.key) === instance) this.serverInstances.delete(instance.key)
      instance.status = 'failed'
      this.rejectPending(instance, error)
      console.error(`Failed to start LSP server ${instance.entry.server.label}`, error)
    }
  }

  private stopInstance(instance: ServerInstance): Promise<void> {
    this.cancelIdleStop(instance)
    // Only give up the key while this instance still holds it: a late exit event
    // or idle timer must never unregister the instance that replaced it.
    if (this.serverInstances.get(instance.key) === instance) this.serverInstances.delete(instance.key)
    if (instance.stopPromise) return instance.stopPromise
    this.stoppingInstances.add(instance)

    const stop = (async () => {
      const stream = instance.stream
      stream?.dispose()
      instance.stream = null
      this.rejectPending(instance, new Error(`LSP server stopped: ${instance.key}`))
      for (const uri of instance.documents) {
        const document = this.documents.get(uri)
        if (!document) continue
        document.attachments.delete(instance.key)
        document.openBy.delete(instance.key)
        document.diagnosticsByServer.delete(instance.key)
        this.applyDiagnostics(document)
      }
      await stream?.ready.catch(() => {})
      await backend.lsp.stop(instance.sessionId)
      this.stoppingInstances.delete(instance)
    })()
    // The session id outlives the instance, so the next start for this key waits
    // here for the backend to release the lease.
    this.stopsByKey.set(instance.key, stop)
    instance.stopPromise = stop.then(
      () => {
        if (this.stopsByKey.get(instance.key) === stop) this.stopsByKey.delete(instance.key)
      },
      (error) => {
        // A later folder release can retry a failed stop.
        instance.stopPromise = null
        console.warn(`Failed to stop LSP server ${instance.sessionId}`, error)
      }
    )
    return instance.stopPromise
  }

  private async attachMatchingServers(
    document: ManagedDocument,
    entryFilter: (entry: LspServerSettingsEntry) => boolean = () => true
  ): Promise<void> {
    const entries = await this.getFolderServerEntries(document.context.folderPath)
    if (
      this.documents.get(document.model.uri.toString()) !== document ||
      !this.knownFolders.has(document.context.folderPath)
    )
      return
    const matches = entries
      .map((entry, index) => ({ entry, index }))
      .filter(({ entry }) => entryFilter(entry))
      .filter(({ entry }) => entry.config.enabled)
      .filter(({ entry }) =>
        lspSelectorsMatch(
          entry.server.document_selectors,
          document.model.getLanguageId(),
          basename(document.model.uri.path)
        )
      )

    const instances: ServerInstance[] = []
    for (const { entry, index } of matches) {
      const instance = this.ensureServerInstance(document.context, entry, index)
      this.cancelIdleStop(instance)
      document.attachments.add(instance.key)
      instance.documents.add(document.model.uri.toString())
      instances.push(instance)
    }

    await Promise.all(instances.map((instance) => instance.startPromise).filter(Boolean))

    await Promise.all(
      instances.map(async (instance) => {
        if (instance.status !== 'ready') return
        await this.openDocument(instance, document)
      })
    )
  }

  private async getReadyDocument(model: MonacoModel): Promise<ManagedDocument | null> {
    const document = this.documents.get(model.uri.toString())
    if (!document) return null

    await Promise.all(
      [...document.attachments].map((key) => this.serverInstances.get(key)?.startPromise ?? null).filter(Boolean)
    )

    return document
  }

  private async materializeLocations(
    document: ManagedDocument,
    locations: MonacoLocation[] | null
  ): Promise<MonacoLocation[] | null> {
    if (!locations || locations.length === 0) return null

    const resolved = await Promise.all(
      locations.map(async (location) => {
        if (monacoRef?.editor.getModel(location.uri)) return location

        const targetPath = modelWorkspacePath(location.uri)
        if (!targetPath || isBinaryFile(targetPath)) return null

        const context = this.resolveTargetContext(document.model.uri.toString(), targetPath)
        if (!context) return null

        return (await this.ensureFileModel(location.uri, context)) ? location : null
      })
    )

    const filtered = resolved.filter(isPresent)
    return filtered.length > 0 ? filtered : null
  }

  private resolveTargetContext(sourceUri: string, targetPath: string): DocumentContext | null {
    const sourceContext = this.documents.get(sourceUri)?.context
    if (sourceContext && toProjectRelativePath(sourceContext.folderPath, targetPath) !== null) {
      return sourceContext
    }

    const candidates = [...this.knownFolders.keys()]
      .map((folderPath) => ({ folderPath }))
      .filter((context) => toProjectRelativePath(context.folderPath, targetPath) !== null)
      .sort((a, b) => b.folderPath.length - a.folderPath.length)

    return candidates[0] ?? null
  }

  private async ensureFileModel(resource: import('monaco-editor').Uri, context: DocumentContext): Promise<boolean> {
    const monaco = monacoRef
    const reads = this.knownFolders.get(context.folderPath)
    if (!monaco || !reads) return false
    if (monaco.editor.getModel(resource)) return true

    const targetPath = modelWorkspacePath(resource)
    if (!targetPath || isBinaryFile(targetPath)) return false

    const relativePath = toProjectRelativePath(context.folderPath, targetPath) || null
    if (!relativePath) return false

    const key = resource.toString()
    const pending = reads.get(key)
    if (pending) return pending
    const read = backend.files
      .read(context.folderPath, relativePath)
      .then(({ content }) => {
        if (this.knownFolders.get(context.folderPath) !== reads) return false
        const language = filePathToLanguage(context.folderPath, targetPath)
        preloadTextModel(monaco, context.folderPath, resource, content, language)
        return true
      })
      .catch((error) => {
        console.warn(`Failed to preload LSP target model ${targetPath}`, error)
        return false
      })
      .finally(() => reads.delete(key))
    reads.set(key, read)
    return read
  }

  private scheduleIdleStop(instance: ServerInstance) {
    if (instance.idleStopTimer || instance.documents.size > 0) return

    instance.idleStopTimer = setTimeout(() => {
      instance.idleStopTimer = null
      if (instance.documents.size > 0) return
      void this.stopInstance(instance)
    }, LSP_INSTANCE_IDLE_STOP_MS)
  }

  private cancelIdleStop(instance: ServerInstance) {
    if (!instance.idleStopTimer) return
    clearTimeout(instance.idleStopTimer)
    instance.idleStopTimer = null
  }

  private async handleDocumentChange(uri: string, event: MonacoContentChangeEvent) {
    const document = this.documents.get(uri)
    if (!document) return

    document.version += 1

    await Promise.all(
      [...document.attachments].map(async (key) => {
        const instance = this.serverInstances.get(key)
        if (!instance || instance.status !== 'ready' || !document.openBy.has(key)) return

        const contentChanges =
          instance.syncKind === TEXT_DOCUMENT_SYNC_INCREMENTAL
            ? event.changes.map((change) => ({
                range: toLspRange(change.range),
                rangeLength: change.rangeLength,
                text: change.text
              }))
            : [{ text: document.model.getValue() }]

        try {
          await this.notify(instance, 'textDocument/didChange', {
            textDocument: { uri: lspUriForModel(document.model), version: document.version },
            contentChanges
          })
        } catch (error) {
          // A dropped change desynchronizes an incrementally-synced document
          // for good: every later edit applies to text the server never saw.
          // Stop the instance so the next attach starts a server in sync.
          console.warn(`LSP ${instance.entry.server.label} lost a document change; restarting`, error)
          void this.stopInstance(instance)
        }
      })
    )
  }

  private async openDocument(instance: ServerInstance, document: ManagedDocument) {
    if (instance.status !== 'ready' || document.openBy.has(instance.key)) return
    document.openBy.add(instance.key)
    await this.notify(instance, 'textDocument/didOpen', {
      textDocument: {
        uri: lspUriForModel(document.model),
        languageId: document.model.getLanguageId(),
        version: document.version,
        text: document.model.getValue()
      }
    })
  }

  private async closeDocument(instance: ServerInstance, document: ManagedDocument) {
    if (instance.status !== 'ready' || !document.openBy.has(instance.key)) return
    document.openBy.delete(instance.key)
    await this.notify(instance, 'textDocument/didClose', {
      textDocument: { uri: lspUriForModel(document.model) }
    })
  }

  private async request(instance: ServerInstance, method: string, params: unknown): Promise<unknown> {
    const id = instance.nextRequestId++
    const { promise, resolve, reject } = Promise.withResolvers<unknown>()
    // A reply can go missing — a dropped stream frame, a server that simply
    // never answers — and a pending entry without a deadline wedges whatever
    // editor feature is waiting on it for the rest of the session.
    const timer = setTimeout(() => {
      instance.pending.delete(id)
      reject(new Error(`LSP request timed out: ${method}`))
    }, LSP_REQUEST_TIMEOUT_MS)
    // Every exit from this request clears the deadline, whether the server
    // answered, the send failed, or the timer fired first.
    const settle = <T>(finish: (value: T) => void, value: T) => {
      clearTimeout(timer)
      instance.pending.delete(id)
      finish(value)
    }
    instance.pending.set(id, {
      resolve: (value) => settle(resolve, value),
      reject: (error) => settle(reject, error),
      method
    })

    backend.lsp
      .send(instance.sessionId, JSON.stringify({ jsonrpc: '2.0', id, method, params }))
      .catch((error) => settle(reject, error))
    return promise
  }

  private async notify(instance: ServerInstance, method: string, params: unknown): Promise<void> {
    await backend.lsp.send(
      instance.sessionId,
      JSON.stringify({
        jsonrpc: '2.0',
        method,
        params
      })
    )
  }

  private onServerEvent(instance: ServerInstance, event: LspEvent) {
    // Late events from a stopped or replaced session share the instance key, so
    // they must not be applied to whoever holds that key now.
    if (this.serverInstances.get(instance.key) !== instance) return

    switch (event.type) {
      case 'message':
        this.handleServerMessage(instance, event.payload_json)
        break
      case 'trace':
        if (instance.entry.config.trace !== 'off') {
          console.debug(`[lsp:${instance.entry.server.label}]`, event.direction, event.payload)
        }
        break
      case 'error':
        console.warn(`[lsp:${instance.entry.server.label}] ${event.message}`)
        break
      case 'exit':
        void this.stopInstance(instance)
        break
      case 'started':
        break
    }
  }

  private handleServerMessage(instance: ServerInstance, payloadJson: string) {
    let message: Record<string, unknown>
    try {
      message = JSON.parse(payloadJson)
    } catch (error) {
      console.warn('Failed to parse LSP payload', error)
      return
    }

    if ('id' in message && !('method' in message)) {
      const pending = instance.pending.get(message.id as JsonRpcId)
      if (!pending) return
      instance.pending.delete(message.id as JsonRpcId)
      if ('error' in message && message.error) {
        pending.reject(message.error)
      } else {
        pending.resolve(message.result)
      }
      return
    }

    const method = typeof message.method === 'string' ? message.method : null
    if (!method) return

    if ('id' in message) {
      void this.handleServerRequest(instance, message.id as JsonRpcId, method, message.params)
      return
    }

    this.handleServerNotification(instance, method, message.params)
  }

  private async handleServerRequest(instance: ServerInstance, id: JsonRpcId, method: string, params: unknown) {
    if (method === 'workspace/configuration') {
      const items = Array.isArray((params as { items?: unknown[] } | undefined)?.items)
        ? ((params as { items: unknown[] }).items as unknown[])
        : []
      const result = items.map((item) => configurationValueForSection(instance.settings, item))
      await backend.lsp.send(instance.sessionId, JSON.stringify({ jsonrpc: '2.0', id, result }))
      return
    }

    if (method === 'client/registerCapability' || method === 'client/unregisterCapability') {
      await backend.lsp.send(instance.sessionId, JSON.stringify({ jsonrpc: '2.0', id, result: null }))
      return
    }

    await backend.lsp.send(
      instance.sessionId,
      JSON.stringify({
        jsonrpc: '2.0',
        id,
        error: {
          code: -32601,
          message: `Unsupported client method ${method}`
        }
      })
    )
  }

  private handleServerNotification(instance: ServerInstance, method: string, params: unknown) {
    if (method === 'textDocument/publishDiagnostics') {
      const uri = (params as { uri?: string } | undefined)?.uri
      if (!uri) return
      const document = this.documents.get(modelUriFromLspUri(instance, uri).toString())
      if (!document) return
      const diagnostics = Array.isArray((params as { diagnostics?: unknown[] }).diagnostics)
        ? ((params as { diagnostics: unknown[] }).diagnostics as unknown[])
        : []
      document.diagnosticsByServer.set(instance.key, diagnostics)
      this.applyDiagnostics(document)
      return
    }

    if (method === 'window/logMessage' || method === 'window/showMessage') {
      const message = (params as { message?: string } | undefined)?.message
      if (message) {
        console.info(`[lsp:${instance.entry.server.label}] ${message}`)
      }
    }
  }

  private applyDiagnostics(document: ManagedDocument) {
    if (!monacoRef) return

    const markers = [...document.diagnosticsByServer.values()]
      .flat()
      .map((diagnostic) => toMonacoMarker(diagnostic))
      .filter(isPresent)

    monacoRef.editor.setModelMarkers(document.model, LSP_MARKER_OWNER, markers)
  }

  private clearMarkers(model: MonacoModel) {
    if (!monacoRef) return
    monacoRef.editor.setModelMarkers(model, LSP_MARKER_OWNER, [])
  }

  private rejectPending(instance: ServerInstance, error: unknown) {
    for (const pending of instance.pending.values()) {
      pending.reject(error)
    }
    instance.pending.clear()
  }

  private async requestAll(
    document: ManagedDocument,
    method: string,
    params: unknown,
    capabilityCheck: (instance: ServerInstance) => boolean
  ): Promise<unknown[]> {
    const instances = this.readyInstances(document, capabilityCheck)
    return Promise.all(instances.map((instance) => this.request(instance, method, params).catch(() => null)))
  }

  private async requestPrimary(
    document: ManagedDocument,
    method: string,
    params: unknown,
    capabilityCheck: (instance: ServerInstance) => boolean
  ): Promise<{ instance: ServerInstance; result: unknown } | null> {
    for (const instance of this.readyInstances(document, capabilityCheck)) {
      try {
        const result = await this.request(instance, method, params)
        if (hasMeaningfulResult(result)) return { instance, result }
      } catch (error) {
        console.warn(`LSP ${method} failed for ${instance.entry.server.label}`, error)
      }
    }
    return null
  }

  private readyInstances(
    document: ManagedDocument,
    capabilityCheck: (instance: ServerInstance) => boolean
  ): ServerInstance[] {
    return [...document.attachments]
      .map((key) => this.serverInstances.get(key))
      .filter((instance): instance is ServerInstance => instance != null)
      .filter((instance): instance is ServerInstance => instance.status === 'ready')
      .filter((instance) => capabilityCheck(instance))
      .sort((a, b) => a.order - b.order)
  }
}

const registry = new LspRegistry()

export function bindLspTextOpener(open: OpenLspText): () => void {
  openLspText = open
  return () => {
    if (openLspText === open) openLspText = null
  }
}

export function ensureMonacoLsp(monaco: Monaco) {
  return registry.ensureMonaco(monaco)
}

export function ensureLspLanguageProviders(monaco: Monaco, languageIds: string[]): void {
  registry.ensureLanguageProviders(monaco, languageIds)
}

export function attachLspModel(model: MonacoModel, context: DocumentContext) {
  return registry.attachModel(model, context)
}

export function detachLspModel(model: MonacoModel) {
  registry.detachModel(model)
}

export function invalidateLspServerEntries(folderPath?: string) {
  registry.invalidateServerEntries(folderPath)
}

export function restartLspServerDefinition(serverDefinitionId: string, isActive: () => boolean = () => true) {
  return registry.restartServerDefinition(serverDefinitionId, isActive)
}

export function refreshLspFolderEnvironment(folderPath: string, current?: () => boolean) {
  return registry.refreshFolder(folderPath, current)
}

export function refreshAllLspFolderEnvironments() {
  return registry.refreshAllFolders()
}

export function releaseLspFolder(folderPath: string) {
  return registry.releaseFolder(folderPath)
}

export function formatDocumentWithLsp(model: MonacoModel) {
  return registry.provideDocumentFormattingEdits(model)
}

export function getLspDocumentContext(model: MonacoModel) {
  return registry.getDocumentContext(model)
}

export function lspSelectorsMatch(selectors: LspDocumentSelector[], languageId: string, fileName: string): boolean {
  if (selectors.length === 0) return false

  const extension = normalizeExtension(fileName.includes('.') ? fileName.slice(fileName.lastIndexOf('.')) : '')

  return selectors.some((selector) => {
    const languageMatch = selector.language ? selector.language === languageId : false
    const extensionMatch = extension
      ? selector.extensions.some((value) => normalizeExtension(value) === extension)
      : false
    const fileMatch = selector.filenames.some((value) => value === fileName)
    return languageMatch || extensionMatch || fileMatch
  })
}

function normalizeExtension(value: string): string {
  const trimmed = value.trim().toLowerCase()
  if (!trimmed) return ''
  return trimmed.startsWith('.') ? trimmed : `.${trimmed}`
}

/**
 * The host refused a start because this session id still has a live server.
 * Typed by the backend so only the id's owner replaces its own orphan.
 */
function isLspAlreadyActive(error: unknown): boolean {
  return (
    typeof error === 'object' &&
    error !== null &&
    'kind' in error &&
    (error as { kind?: unknown }).kind === 'lspAlreadyActive'
  )
}

function toLspPosition(position: MonacoPosition) {
  return {
    line: position.lineNumber - 1,
    character: position.column - 1
  }
}

function toLspRange(range: import('monaco-editor').IRange) {
  return {
    start: {
      line: range.startLineNumber - 1,
      character: range.startColumn - 1
    },
    end: {
      line: range.endLineNumber - 1,
      character: range.endColumn - 1
    }
  }
}

function fromLspRange(value: unknown): import('monaco-editor').IRange | undefined {
  const range = value as {
    start?: { line?: number; character?: number }
    end?: { line?: number; character?: number }
  }
  if (
    typeof range?.start?.line !== 'number' ||
    typeof range?.start?.character !== 'number' ||
    typeof range?.end?.line !== 'number' ||
    typeof range?.end?.character !== 'number'
  ) {
    return undefined
  }

  return {
    startLineNumber: range.start.line + 1,
    startColumn: range.start.character + 1,
    endLineNumber: range.end.line + 1,
    endColumn: range.end.character + 1
  }
}

function clientCapabilities() {
  return {
    textDocument: {
      synchronization: {
        didSave: false,
        willSave: false,
        willSaveWaitUntil: false
      },
      hover: {
        contentFormat: ['markdown', 'plaintext']
      },
      completion: {
        completionItem: {
          snippetSupport: true,
          documentationFormat: ['markdown', 'plaintext'],
          insertReplaceSupport: true,
          labelDetailsSupport: true
        }
      },
      definition: {
        linkSupport: true
      },
      formatting: {}
    },
    workspace: {
      configuration: true,
      workspaceFolders: true
    }
  }
}

function getTextDocumentSyncKind(sync: unknown): number {
  if (typeof sync === 'number') return sync
  if (sync && typeof sync === 'object' && typeof (sync as { change?: unknown }).change === 'number') {
    return (sync as { change: number }).change
  }
  return TEXT_DOCUMENT_SYNC_FULL
}

function modelPathToFileUri(path: string): string {
  return `file://${encodeURI(path).replace(/#/g, '%23')}`
}

/** The URI a language server sees for one of our models: always `file://` with a
 * host-absolute path, remote workspace or not. */
function lspUriForModel(model: MonacoModel): string {
  return model.uri.scheme === REMOTE_MODEL_SCHEME ? modelPathToFileUri(model.uri.path) : model.uri.toString()
}

/** A server's URI translated into this workspace's model space. */
function modelUriFromLspUri(instance: ServerInstance, uri: string) {
  const parsed = parseUri(uri)
  if (!instance.remoteServer || parsed.scheme !== 'file') return parsed
  if (!monacoRef) {
    throw new Error('Monaco is not initialized')
  }
  return monacoRef.Uri.from({ scheme: REMOTE_MODEL_SCHEME, authority: instance.remoteServer, path: parsed.path })
}

function isRangeSelection(value: MonacoSelectionOrPosition): value is import('monaco-editor').IRange {
  return 'endLineNumber' in value && 'endColumn' in value
}

function applyEditorSelection(
  editor: import('monaco-editor').editor.ICodeEditor,
  selectionOrPosition?: MonacoSelectionOrPosition
) {
  if (!selectionOrPosition) return

  if (isRangeSelection(selectionOrPosition)) {
    editor.setSelection(selectionOrPosition)
    editor.revealRangeInCenter(selectionOrPosition)
    return
  }

  editor.setPosition(selectionOrPosition)
  editor.revealPositionInCenter(selectionOrPosition)
}

function toEditorRevealTarget(selectionOrPosition: MonacoSelectionOrPosition) {
  if (isRangeSelection(selectionOrPosition)) {
    return {
      kind: 'range' as const,
      startLineNumber: selectionOrPosition.startLineNumber,
      startColumn: selectionOrPosition.startColumn,
      endLineNumber: selectionOrPosition.endLineNumber,
      endColumn: selectionOrPosition.endColumn
    }
  }

  return {
    kind: 'position' as const,
    lineNumber: selectionOrPosition.lineNumber,
    column: selectionOrPosition.column
  }
}

function toMarkdownContents(contents: unknown): import('monaco-editor').IMarkdownString[] {
  if (!contents) return []
  if (typeof contents === 'string') {
    return [{ value: contents }]
  }
  if (Array.isArray(contents)) {
    return contents.flatMap((entry) => toMarkdownContents(entry))
  }
  if (typeof contents === 'object') {
    if (typeof (contents as { value?: unknown }).value === 'string') {
      return [{ value: (contents as { value: string }).value }]
    }
  }
  return []
}

function completionItemsFromResponse(response: unknown): Record<string, unknown>[] {
  if (Array.isArray(response)) return response as Record<string, unknown>[]
  if (response && typeof response === 'object' && Array.isArray((response as { items?: unknown[] }).items)) {
    return (response as { items: Record<string, unknown>[] }).items
  }
  return []
}

function toMonacoCompletionItem(
  item: Record<string, unknown>,
  model: MonacoModel,
  position: MonacoPosition
): import('monaco-editor').languages.CompletionItem {
  const word = model.getWordUntilPosition(position)
  const fallbackRange = {
    startLineNumber: position.lineNumber,
    endLineNumber: position.lineNumber,
    startColumn: word.startColumn,
    endColumn: word.endColumn
  }

  const textEdit = item.textEdit as
    { newText?: string; range?: unknown; insert?: unknown; replace?: unknown } | undefined

  const range =
    textEdit?.insert && textEdit?.replace
      ? {
          insert: fromLspRange(textEdit.insert) ?? fallbackRange,
          replace: fromLspRange(textEdit.replace) ?? fallbackRange
        }
      : (fromLspRange(textEdit?.range) ?? fallbackRange)

  return {
    label: typeof item.label === 'string' ? item.label : String(item.label ?? ''),
    kind: lspCompletionKindToMonaco(typeof item.kind === 'number' ? item.kind : 9),
    detail: typeof item.detail === 'string' ? item.detail : undefined,
    documentation:
      typeof item.documentation === 'string'
        ? item.documentation
        : typeof (item.documentation as { value?: unknown } | undefined)?.value === 'string'
          ? ((item.documentation as { value: string }).value ?? undefined)
          : undefined,
    insertText:
      typeof textEdit?.newText === 'string'
        ? textEdit.newText
        : typeof item.insertText === 'string'
          ? item.insertText
          : typeof item.label === 'string'
            ? item.label
            : '',
    insertTextRules: item.insertTextFormat === 2 ? 4 : undefined,
    range,
    sortText: typeof item.sortText === 'string' ? item.sortText : undefined,
    filterText: typeof item.filterText === 'string' ? item.filterText : undefined
  }
}

function lspCompletionKindToMonaco(kind: number): number {
  const map: Record<number, number> = {
    1: 18,
    2: 0,
    3: 1,
    4: 2,
    5: 3,
    6: 4,
    7: 5,
    8: 6,
    9: 7,
    10: 8,
    11: 9,
    12: 10,
    13: 11,
    14: 12,
    15: 13,
    16: 14,
    17: 15,
    18: 16,
    19: 17,
    20: 20,
    21: 21,
    22: 22,
    23: 23,
    24: 24,
    25: 25
  }
  return map[kind] ?? 9
}

function toMonacoLocations(response: unknown, instance: ServerInstance): MonacoLocation[] | null {
  const items = Array.isArray(response) ? response : response ? [response] : []
  const locations = items.flatMap((item) => {
    const uri =
      typeof (item as { targetUri?: unknown }).targetUri === 'string'
        ? (item as { targetUri: string }).targetUri
        : typeof (item as { uri?: unknown }).uri === 'string'
          ? (item as { uri: string }).uri
          : null
    const range =
      (item as { targetSelectionRange?: unknown }).targetSelectionRange ?? (item as { range?: unknown }).range
    if (!uri) return []
    const monacoRange = fromLspRange(range)
    if (!monacoRange) return []
    return [{ uri: modelUriFromLspUri(instance, uri), range: monacoRange }]
  })

  return locations.length > 0 ? locations : null
}

function parseUri(uri: string) {
  if (!monacoRef) {
    throw new Error('Monaco is not initialized')
  }
  return monacoRef.Uri.parse(uri)
}

function toMonacoTextEdit(edit: unknown): MonacoTextEdit | null {
  const range = fromLspRange((edit as { range?: unknown } | undefined)?.range)
  const text =
    typeof (edit as { newText?: unknown } | undefined)?.newText === 'string'
      ? ((edit as { newText: string }).newText ?? '')
      : ''
  return range ? { range, text } : null
}

function toMonacoMarker(diagnostic: unknown): import('monaco-editor').editor.IMarkerData | null {
  const range = fromLspRange((diagnostic as { range?: unknown } | undefined)?.range)
  if (!range) return null

  const severityMap: Record<number, number> = {
    1: 8,
    2: 4,
    3: 2,
    4: 1
  }

  return {
    ...range,
    message:
      typeof (diagnostic as { message?: unknown } | undefined)?.message === 'string'
        ? ((diagnostic as { message: string }).message ?? '')
        : 'LSP diagnostic',
    severity: severityMap[Number((diagnostic as { severity?: unknown }).severity)] ?? 4,
    code:
      typeof (diagnostic as { code?: unknown } | undefined)?.code === 'string' ||
      typeof (diagnostic as { code?: unknown } | undefined)?.code === 'number'
        ? String((diagnostic as { code: string | number }).code)
        : undefined,
    source:
      typeof (diagnostic as { source?: unknown } | undefined)?.source === 'string'
        ? ((diagnostic as { source: string }).source ?? undefined)
        : undefined
  }
}

function configurationValueForSection(settings: unknown, item: unknown): unknown {
  const section =
    typeof (item as { section?: unknown } | undefined)?.section === 'string'
      ? ((item as { section: string }).section ?? '')
      : ''

  if (!section.trim()) {
    return settings ?? null
  }

  let current: unknown = settings
  for (const segment of section.split('.').filter(Boolean)) {
    if (current == null) return null

    if (Array.isArray(current)) {
      const index = Number(segment)
      if (!Number.isInteger(index) || index < 0 || index >= current.length) return null
      current = current[index]
      continue
    }

    if (typeof current !== 'object') return null
    if (!Object.prototype.hasOwnProperty.call(current, segment)) return null
    current = (current as Record<string, unknown>)[segment]
  }

  return current ?? null
}

function hasMeaningfulResult(value: unknown): boolean {
  if (value == null) return false
  if (Array.isArray(value)) return value.length > 0
  return true
}

function isPresent<T>(value: T | null | undefined): value is T {
  return value != null
}
