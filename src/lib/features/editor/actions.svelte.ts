// Reactive bridge between text editors and the app command palette.
//
// Actions persist as long as a text surface is mounted. Blur is delayed
// so the command palette can steal focus without losing the active
// editor command set. Editors are identified by an owner object: the
// engine's editor instance.

export interface EditorAction {
  id: string
  label: string
  defaultKeybindings: string[]
  run: () => void
}

let actions = $state<EditorAction[]>([])
let editorFocused = $state(false)
let blurTimer: ReturnType<typeof setTimeout> | null = null
let registeredOwner: object | null = null

function cancelBlurTimer() {
  if (blurTimer) {
    clearTimeout(blurTimer)
    blurTimer = null
  }
}

export function publishEditorActions(owner: object, list: EditorAction[]): void {
  cancelBlurTimer()
  registeredOwner = owner
  actions = list
}

export function onEditorFocus(owner: object, list: () => EditorAction[]): void {
  cancelBlurTimer()
  editorFocused = true
  if (registeredOwner !== owner) {
    registeredOwner = owner
    actions = list()
  }
}

export function onEditorBlur(): void {
  cancelBlurTimer()
  blurTimer = setTimeout(() => {
    editorFocused = false
    blurTimer = null
  }, 400)
}

export function onEditorDestroy(owner: object): void {
  cancelBlurTimer()
  if (registeredOwner === owner) {
    editorFocused = false
    actions = []
    registeredOwner = null
  }
}

export function isTextEditorFocused(): boolean {
  return editorFocused
}

export function getTextEditorActions(): EditorAction[] {
  return actions
}
