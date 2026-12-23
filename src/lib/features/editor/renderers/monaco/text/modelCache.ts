import type { editor, Uri } from 'monaco-editor'
import { locationKey, splitLocation } from '$lib/utils/location'

type Monaco = typeof import('monaco-editor')
type MonacoModel = editor.ITextModel
type MonacoViewState = editor.ICodeEditorViewState
/** A text tab as seen by the cache: disk models are shared by path, untitled ones by tab. */
type TextModelOwner = {
  id: string
  target: { kind: 'disk'; path: string } | { kind: 'snapshot' } | { kind: 'untitled' }
}

interface TextModelEntry {
  key: string
  model: MonacoModel
  savedValue: string
  refs: number
  discardOnRelease: boolean
  /** Keyed by tab and editor kind; each editor reads back only what it saved. */
  viewStates: Map<string, unknown>
  liveViewStates: Map<string, () => unknown>
  lastAccess: number
}

/** A tab's hold on a model; `View` is the view state its editor saves. */
export interface TextModelHandle<View = MonacoViewState> {
  model: MonacoModel
  readonly refCount: number
  restoreViewState(): View | null
  saveViewState(viewState: View | null): void
  attachEditor(get: () => View | null): void
  detachEditor(): void
  release(): number
}

interface AcquireTextModelOptions {
  monaco: Monaco
  tabId: string
  diskPath: string | null
  value: string
  language: string
  /** Names a non-Monaco editor over the model, keeping its view states apart from the tab's Monaco ones. */
  viewKind?: string
}

const entries = new Map<string, TextModelEntry>()
// A definition preview has no tab, saved disk baseline or view state until an editor adopts it.
const previews = new Map<MonacoModel, { folderPath: string | null; version: number }>()
const definitionTargets = new Map<MonacoModel, Set<string>>()
const MAX_RETAINED_TEXT_MODELS = 64
const MAX_RETAINED_TEXT_MODEL_BYTES = 50 * 1024 * 1024
let monacoRef: Monaco | null = null

function untitledKey(tabId: string): string {
  return `untitled:${tabId}`
}

/** Scheme of remote model URIs; authority identifies the machine. */
export const REMOTE_MODEL_SCHEME = 'axome'

/** A remote workspace keeps its `axome://<machine-id>` authority in the model URI:
 * two machines' identical absolute paths must stay distinct models.
 *
 * Split by hand rather than parsed: `Uri.parse` reads `#` and `?` in a file
 * name as a fragment or query and silently truncates the path. */
export function textModelUri(monaco: Monaco, absolutePath: string) {
  const remote = splitLocation(absolutePath)
  if (!remote.host) return monaco.Uri.from({ scheme: 'file', path: absolutePath })
  return monaco.Uri.from({
    scheme: REMOTE_MODEL_SCHEME,
    authority: remote.host,
    path: remote.path
  })
}

/** Workspace-path space: the shape folderPath and openTextFile speak. */
export function modelWorkspacePath(uri: Uri): string | null {
  if (uri.scheme === 'file') return uri.fsPath
  return uri.scheme === REMOTE_MODEL_SCHEME ? locationKey(uri.authority, uri.path) : null
}

/** Host-absolute path, without the machine ID. */
export function modelHostPath(uri: Uri): string | null {
  if (uri.scheme === 'file') return uri.fsPath
  return uri.scheme === REMOTE_MODEL_SCHEME ? uri.path : null
}

function disposeEntry(entry: TextModelEntry): void {
  if (entries.get(entry.key) === entry) entries.delete(entry.key)
  if (!entry.model.isDisposed()) entry.model.dispose()
}

function detachEntry(entry: TextModelEntry): void {
  entries.delete(entry.key)
  entry.key = `${entry.key}:detached`
}

function touchEntry(entry: TextModelEntry): void {
  entry.lastAccess = Date.now()
}

function modelSizeBytes(model: MonacoModel): number {
  return model.getValueLength() * 2
}

function isDirty(entry: TextModelEntry): boolean {
  return !entry.model.isDisposed() && entry.model.getValue() !== entry.savedValue
}

// Standalone Monaco resolves hover and peek by URI *after* the provider returns. Keep the
// current result available while the source is mounted, including multi-file definitions.
export function setDefinitionTargets(source: MonacoModel, locations: { uri: Uri }[] | null): void {
  if (locations?.length) definitionTargets.set(source, new Set(locations.map(({ uri }) => uri.toString())))
  else if (!definitionTargets.delete(source)) return
  trimRetainedModels()
}

function inUse(model: MonacoModel): boolean {
  if (model.isAttachedToEditor()) return true
  for (const targets of definitionTargets.values()) {
    if (targets.has(model.uri.toString())) return true
  }
  return false
}

export function preloadTextModel(monaco: Monaco, folderPath: string, uri: Uri, value: string, language: string): void {
  // A tab or another folder may have loaded this URI while the disk read was in flight.
  if (monaco.editor.getModel(uri)) return
  const model = monaco.editor.createModel(value, language, uri)
  previews.set(model, { folderPath, version: model.getAlternativeVersionId() })
  model.onWillDispose(() => previews.delete(model))
  model.onDidChangeAttached(() => {
    // Monaco fires this before it finishes detaching a Peek editor.
    if (previews.has(model) && !model.isAttachedToEditor()) queueMicrotask(trimRetainedModels)
  })
  trimRetainedModels()
}

export function releaseTextModelPreviews(folderPath: string): void {
  for (const preview of previews.values()) {
    if (preview.folderPath === folderPath) preview.folderPath = null
  }
  trimRetainedModels()
}

function trimRetainedModels(): void {
  let bytes = 0
  for (const { model } of entries.values()) bytes += modelSizeBytes(model)
  for (const model of previews.keys()) bytes += modelSizeBytes(model)
  const fits = () => entries.size + previews.size <= MAX_RETAINED_TEXT_MODELS && bytes <= MAX_RETAINED_TEXT_MODEL_BYTES

  // Reclaim speculative models before evicting a tab's undo history or view state.
  for (const [model, preview] of previews) {
    if (preview.folderPath !== null && fits()) continue
    if (model.getAlternativeVersionId() !== preview.version || inUse(model)) continue
    bytes -= modelSizeBytes(model)
    model.dispose()
  }
  if (fits()) return

  const candidates = [...entries.values()]
    .filter((entry) => entry.refs === 0 && !entry.discardOnRelease)
    .sort((a, b) => a.lastAccess - b.lastAccess)
  for (const entry of candidates) {
    if (isDirty(entry) || inUse(entry.model)) continue
    bytes -= modelSizeBytes(entry.model)
    disposeEntry(entry)
    if (fits()) return
  }
}

function diskModel(monaco: Monaco, uri: Uri, value: string, language: string): MonacoModel {
  const model = monaco.editor.getModel(uri)
  if (!model) return monaco.editor.createModel(value, language, uri)
  // Adoption transfers ownership. As before, the tab's disk read or renamed buffer is authoritative.
  previews.delete(model)
  if (model.getValue() !== value) model.setValue(value)
  return model
}

function makeHandle<View>(entry: TextModelEntry, tabId: string, viewKind?: string): TextModelHandle<View> {
  let released = false
  const viewKey = viewKind ? `${tabId}:${viewKind}` : tabId
  return {
    model: entry.model,
    get refCount() {
      return entry.refs
    },
    restoreViewState() {
      return (entry.viewStates.get(viewKey) as View | undefined) ?? null
    },
    saveViewState(viewState) {
      if (viewState) entry.viewStates.set(viewKey, viewState)
      else entry.viewStates.delete(viewKey)
    },
    attachEditor(get) {
      entry.liveViewStates.set(viewKey, get)
    },
    detachEditor() {
      entry.liveViewStates.delete(viewKey)
    },
    release() {
      if (released) return entry.refs
      released = true
      entry.refs = Math.max(0, entry.refs - 1)
      touchEntry(entry)
      if (entry.refs === 0 && entry.discardOnRelease) {
        disposeEntry(entry)
      }
      trimRetainedModels()
      return entry.refs
    }
  }
}

/** Reopen dirty buffers without reading a potentially much larger replacement. */
export function retainedTextModel(diskPath: string): { base: string; value: string } | null {
  const entry = entries.get(diskPath)
  return entry && isDirty(entry) ? { base: entry.savedValue, value: entry.model.getValue() } : null
}

export function acquireTextModel<View = MonacoViewState>(
  options: AcquireTextModelOptions
): TextModelHandle<View> | null {
  const { monaco, tabId, diskPath, value, language, viewKind } = options
  monacoRef = monaco
  const key = diskPath ?? untitledKey(tabId)
  const existing = entries.get(key)
  if (existing && !existing.model.isDisposed()) {
    existing.discardOnRelease = false
    touchEntry(existing)
    existing.refs += 1
    return makeHandle(existing, tabId, viewKind)
  }
  if (existing) entries.delete(key)

  const uri = diskPath != null ? textModelUri(monaco, diskPath) : null
  const model = uri ? diskModel(monaco, uri, value, language) : monaco.editor.createModel(value, language)

  const entry: TextModelEntry = {
    key,
    model,
    savedValue: value,
    refs: 1,
    discardOnRelease: false,
    viewStates: new Map(),
    liveViewStates: new Map(),
    lastAccess: Date.now()
  }
  entries.set(key, entry)
  trimRetainedModels()
  return makeHandle(entry, tabId, viewKind)
}

export function markTextModelBufferSaved(path: string, value: string, reload = false): boolean {
  const entry = entries.get(path)
  if (!entry) return false
  entry.savedValue = value
  if (reload && entry.model.getValue() !== value) entry.model.setValue(value)
  touchEntry(entry)
  trimRetainedModels()
  return isDirty(entry)
}

export function renameTextModelBuffer(oldKey: string, newKey: string): void {
  const entry = entries.get(oldKey)
  if (!entry || oldKey === newKey) return
  const existingTarget = entries.get(newKey)
  if (existingTarget && existingTarget !== entry) {
    if (existingTarget.refs > 0) {
      existingTarget.discardOnRelease = true
      detachEntry(existingTarget)
    } else {
      disposeEntry(existingTarget)
    }
  }

  const nextModel = createRenamedModel(entry, newKey)
  if (!nextModel) {
    entries.delete(oldKey)
    entry.key = newKey
    touchEntry(entry)
    entries.set(newKey, entry)
    return
  }

  if (entry.refs > 0) {
    detachEntry(entry)
    entry.discardOnRelease = true
    const viewStates = new Map(entry.viewStates)
    for (const [tabId, get] of entry.liveViewStates) {
      const state = get()
      if (state) viewStates.set(tabId, state)
    }
    entries.set(newKey, {
      ...entry,
      key: newKey,
      model: nextModel,
      refs: 0,
      discardOnRelease: false,
      viewStates,
      liveViewStates: new Map(),
      lastAccess: Date.now()
    })
    trimRetainedModels()
    return
  }

  entries.delete(oldKey)
  if (nextModel !== entry.model && !entry.model.isDisposed()) entry.model.dispose()
  entry.key = newKey
  entry.model = nextModel
  touchEntry(entry)
  entries.set(newKey, entry)
  trimRetainedModels()
}

function createRenamedModel(entry: TextModelEntry, newPath: string): MonacoModel | null {
  if (!monacoRef) return null

  const value = entry.model.getValue()
  const language = entry.model.getLanguageId()
  const uri = textModelUri(monacoRef, newPath)
  return diskModel(monacoRef, uri, value, language)
}

export function discardTextModelBuffer(diskPath: string | null, tabId: string): void {
  const entry = entries.get(diskPath ?? untitledKey(tabId))
  if (!entry) return
  if (entry.refs > 0) entry.discardOnRelease = true
  else disposeEntry(entry)
}

function entryForTab(tab: TextModelOwner): TextModelEntry | undefined {
  if (tab.target.kind === 'snapshot') return undefined
  return entries.get(tab.target.kind === 'disk' ? tab.target.path : untitledKey(tab.id))
}

export interface TextModelRevision {
  model: MonacoModel
  version: number
}

/** Unsaved-close consent applies only to this exact model and edit generation. */
export function textModelRevision(tab: TextModelOwner): TextModelRevision | null {
  const entry = entryForTab(tab)
  if (!entry || entry.model.isDisposed()) return null
  return { model: entry.model, version: entry.model.getVersionId() }
}
