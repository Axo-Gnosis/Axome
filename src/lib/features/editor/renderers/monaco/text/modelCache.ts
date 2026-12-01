import type { editor, Uri } from 'monaco-editor'
import { splitRemotePath } from '$lib/utils/paths'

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
const MAX_RETAINED_TEXT_MODELS = 64
const MAX_RETAINED_TEXT_MODEL_BYTES = 50 * 1024 * 1024
let monacoRef: Monaco | null = null

function untitledKey(tabId: string): string {
  return `untitled:${tabId}`
}

/** Scheme of remote model URIs; authority identifies the server. */
export const REMOTE_MODEL_SCHEME = 'axome'

/** A remote workspace keeps its `axome://<server>` authority in the model URI:
 * two servers' identical absolute paths must stay distinct models.
 *
 * Split by hand rather than parsed: `Uri.parse` reads `#` and `?` in a file
 * name as a fragment or query and silently truncates the path. */
export function textModelUri(monaco: Monaco, absolutePath: string) {
  const remote = splitRemotePath(absolutePath)
  if (!remote) return monaco.Uri.from({ scheme: 'file', path: absolutePath })
  return monaco.Uri.from({
    scheme: REMOTE_MODEL_SCHEME,
    authority: remote.server,
    path: remote.path
  })
}

/** Workspace-path space: the shape folderPath and openTextFile speak. */
export function modelWorkspacePath(uri: Uri): string | null {
  if (uri.scheme === 'file') return uri.fsPath
  return uri.scheme === REMOTE_MODEL_SCHEME ? `${REMOTE_MODEL_SCHEME}://${uri.authority}${uri.path}` : null
}

/** Host-absolute path, without a remote model's server authority. */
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

function modelSizeBytes(entry: TextModelEntry): number {
  return entry.model.getValueLength() * 2
}

function isDirty(entry: TextModelEntry): boolean {
  return !entry.model.isDisposed() && entry.model.getValue() !== entry.savedValue
}

function trimRetainedModels(): void {
  const candidates = [...entries.values()]
    .filter((entry) => entry.refs === 0 && !entry.discardOnRelease && !isDirty(entry))
    .sort((a, b) => a.lastAccess - b.lastAccess)

  let retainedBytes = [...entries.values()].reduce((sum, entry) => sum + modelSizeBytes(entry), 0)
  for (const entry of candidates) {
    if (entries.size <= MAX_RETAINED_TEXT_MODELS && retainedBytes <= MAX_RETAINED_TEXT_MODEL_BYTES) return
    retainedBytes -= modelSizeBytes(entry)
    disposeEntry(entry)
  }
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
export function retainedTextModelBase(diskPath: string): string | null {
  const entry = entries.get(diskPath)
  return entry && isDirty(entry) ? entry.savedValue : null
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
  const existingModel = uri ? monaco.editor.getModel(uri) : null
  if (existingModel && existingModel.getValue() !== value) {
    existingModel.setValue(value)
  }
  const model =
    existingModel ??
    (uri ? monaco.editor.createModel(value, language, uri) : monaco.editor.createModel(value, language))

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
  const existing = monacoRef.editor.getModel(uri)
  if (existing) {
    if (existing.getValue() !== value) existing.setValue(value)
    return existing
  }

  return monacoRef.editor.createModel(value, language, uri)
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
  model: object
  version: number
}

/** Unsaved-close consent applies only to this exact model and edit generation. */
export function textModelRevision(tab: TextModelOwner): TextModelRevision | null {
  const entry = entryForTab(tab)
  if (!entry || entry.model.isDisposed()) return null
  return { model: entry.model, version: entry.model.getVersionId() }
}
