<script lang="ts">
  import { mount, unmount, onMount, tick, untrack, type Snippet } from 'svelte'
  import { EditorState, Plugin, TextSelection } from 'prosemirror-state'
  import { Decoration, DecorationSet, EditorView } from 'prosemirror-view'
  import { keydownHandler, keymap } from 'prosemirror-keymap'
  import { closeHistory, history, undo, redo } from 'prosemirror-history'
  import { deleteSelection, selectAll } from 'prosemirror-commands'
  import type { Node } from 'prosemirror-model'
  import { Button, IconButton } from '$lib/components/ui/button'
  import Icon, { type IconData } from '$lib/icons/Icon.svelte'
  import type { ChatCommand, ChatKeywordMatch, ChatModel, ChatPart } from '$lib/types/backend'
  import {
    ArrowUp02Icon,
    Layers01Icon,
    Navigation03Icon,
    Queue01Icon,
    SlashIcon,
    StopIcon,
    BookOpen01Icon,
    NoteIcon
  } from '@hugeicons/core-free-icons'
  import { Checkbox } from '$lib/components/ui/checkbox'
  import { chipVariants } from '$lib/components/ui/chip'
  import { notify } from '$lib/features/notifications/state.svelte'
  import { stoppedCommandTarget } from '$lib/features/chat/extensions'
  import { openExtensionSettings } from '$lib/features/settings/dialog/actions'
  import type { ExtensionSettingsTarget } from '$lib/features/settings/dialog/state.svelte'
  import type { ExtensionsState } from '$lib/features/settings/state/extensions.svelte'
  import PartChip from '$lib/features/chat/parts/PartChip.svelte'
  import {
    CONTENT_LIMIT,
    CONTENT_LIMIT_MESSAGE,
    contentBytes,
    hasContent,
    invokedCommand,
    isLargePaste,
    partText,
    partsText
  } from '$lib/features/chat/parts/parts'
  import { chatShortcut } from '$lib/features/chat/keymap/bindings.svelte'
  import { getChatKeys, type KeyScope } from '$lib/features/chat/keymap/router.svelte'
  import { resolveProjectFile } from '$lib/utils/paths'
  import { ARTIFACT_SCHEME, NOTE_SCHEME } from '$lib/utils/urls'
  import { getShareHosts } from '$lib/features/sharing/state.svelte'
  import { hostOf } from '$lib/utils/location'
  import {
    promptSchema,
    partsDocument,
    documentParts,
    documentTargets,
    documentPosition,
    documentText,
    leafText,
    commandFields,
    commandArguments,
    fieldChoices,
    offeredCommand,
    parseCommandLine,
    chipOrigin,
    type CommandArgument,
    type CommandLine
  } from './document'
  import PromptSuggestions, { type Suggestion } from './PromptSuggestions.svelte'
  import { DND_MIME, type DragPayload } from '$lib/features/dnd/payload'
  import { promptInputDropTarget } from '$lib/features/dnd/adapters/prompt-input'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { blobBase64, fileReference, onHost, readAttachment, uniqueName } from './attachments'
  import {
    artifactMentionAt,
    listedMentions,
    matchShareUrl,
    mentionAt,
    mentionLister,
    outsidePrefix,
    type Listing
  } from './mentions'
  import { cn } from '$lib/utils/cn'
  import { KeyHint } from '$lib/components/ui/kbd'
  import PromptTextView from './PromptTextView.svelte'
  import { createPredictRequester, type TypedRun } from './predict'

  let {
    parts = $bindable([]),
    disabled = false,
    blocked = null,
    paused = false,
    placeholder,
    hints = false,
    commands,
    models = [],
    extensions = null,
    running = false,
    canSteer = true,
    owner,
    onSubmit,
    onFollowUp,
    onCommand,
    onMode,
    onCancel,
    onStop,
    onLeaveUp,
    keywords = [],
    keywordMatches,
    cap,
    start,
    end,
    hint = null,
    textView = false,
    suggestionsBelow,
    sendButton = true,
    checklist = false,
    predict = true,
    notes,
    artifacts,
    targets,
    class: className
  }: {
    parts?: ChatPart[]
    disabled?: boolean
    blocked?: string | null
    /** Pause submissions without making the draft read-only. */
    paused?: boolean
    placeholder: string
    /** Name the composer's triggers beside the placeholder; the field's accessible name stays `placeholder`. */
    hints?: boolean
    commands: ChatCommand[]
    models?: ChatModel[]
    extensions?: ExtensionsState | null
    running?: boolean
    /** Whether mid-turn steering is supported by the active backend; false routes Enter to follow-up while running. */
    canSteer?: boolean
    owner: { folderPath: string; sessionId: string | null }
    onSubmit: () => unknown
    onFollowUp?: () => unknown
    onCommand?: (name: string, args: Record<string, unknown>) => Promise<string | null>
    /** Enters the mode, then submits `parts` (the message without its `/name`) when non-empty. */
    onMode?: (name: string, parts: ChatPart[]) => Promise<string | null>
    /** Leave (Esc by default): abandons an inline edit. */
    onCancel?: () => void
    /** Stop the run (Esc by default) for the session this input steers. */
    onStop?: () => void
    /** Previous (↑) with the caret at the very start: move up into the transcript. */
    onLeaveUp?: () => void
    /** Names of the session's keywords; a text containing none skips the `keywordMatches` round trip. */
    keywords?: string[]
    keywordMatches?: (texts: string[]) => Promise<ChatKeywordMatch[][]>
    /** Optional unified dock cap rendered inside the composer shell above the editor. */
    cap?: Snippet
    start?: Snippet
    end?: Snippet
    /** Shown above the input as the last fallback while the draft has content. */
    hint?: { title: string; text: string } | null
    /** Offer the Monaco text view (Toggle Text View) for this composer. */
    textView?: boolean
    /** Hang the `@`, `/` and `#` suggestions below this element (a note card) instead of above the input. */
    suggestionsBelow?: HTMLElement
    /** Show the built-in send button. */
    sendButton?: boolean
    /** Draw `- [ ]` lines as checkboxes and enable `toggleChecklist`. */
    checklist?: boolean
    /** Ask for ghost-text predictions. */
    predict?: boolean
    /** Notes the `#` picker offers; omitted: `#` is plain text. */
    notes?: (query: string) => { id: string; label: string; detail?: string }[]
    /** Artifacts the `@@` picker offers; omitted: `@@` is plain text. */
    artifacts?: (query: string) => { artifactId: string; title: string; subtitle?: string }[]
    /** Targets the `!` picker offers (e.g. team members to wake); omitted: `!` is plain text. */
    targets?: {
      group?: string
      options: (query: string) => { id: string; label: string; detail?: string }[]
      onChange?: (ids: string[]) => void
    }
    /** Merged onto the root element. */
    class?: string
  } = $props()
  const id = $props.id()
  const keys = getChatKeys()
  let host: HTMLDivElement
  let root = $state<HTMLDivElement>()
  let view: EditorView | undefined
  // The open text view: where its caret starts, and whether the paste there opens unfolded.
  let textOpen = $state.raw<{ caret: number; unfold: boolean } | null>(null)
  let editor = $state<PromptTextView>()
  // Lines of the paste that just became a chip; the next edit clears it.
  let pasteHint = $state<number | null>(null)
  let lastParts: ChatPart[] = []
  let validation = $state.raw<{ message: string; link?: ExtensionSettingsTarget } | null>(null)
  const alertMessage = $derived(validation?.message || blocked)
  // The argument a failed send flagged; cleared by the next edit.
  let invalid = $state<string | null>(null)
  let submitting = $state(false)
  let altHeld = $state(false)
  const sendMode = $derived<'send' | 'steer' | 'followUp'>(
    running ? ((!canSteer || altHeld) && onFollowUp ? 'followUp' : 'steer') : 'send'
  )
  const skill = $derived(invokedCommand(parts, commands, 'skill'))
  // Only a composer that can enter modes treats `/<mode>` as one; elsewhere it is plain text.
  const mode = $derived(onMode ? invokedCommand(parts, commands, 'mode') : null)
  const registered = $derived(onCommand ? invokedCommand(parts, commands, 'registered') : null)
  type Query =
    | { kind: 'file' | 'command' | 'note' | 'artifact' | 'target'; text: string; from: number; to: number }
    | { kind: 'argument'; text: string; from: number; to: number; arg: CommandArgument }
  let query = $state.raw<Query | null>(null)
  let hasTargetNodes = $state(false)
  // The built-in command being typed, re-read on every editor change.
  let line = $state.raw<CommandLine | null>(null)
  const canSend = $derived(
    !disabled && !paused && !submitting && (!blocked || !!line || !!mode || !!registered) && hasContent(parts)
  )
  // Single primary action slot: Stop while running with an empty draft; swaps to Steer/Send once typing.
  const showStop = $derived(running && !!onStop && !hasContent(parts) && !hasTargetNodes)
  let dismissed = ''
  let active = $state(0)
  const listMentions = mentionLister()
  // What file rows rank within, one listing per kind; `asked` is the request each kind last made.
  let listings = $state.raw<Listing>({})
  const asked: Partial<Record<'paths' | 'outside', Promise<Listing>>> = {}
  const catalog = $derived(commands.filter(offeredCommand))
  type Item = Suggestion & {
    command?: ChatCommand
    path?: string
    value?: string
    noteId?: string
    artifactId?: string
    targetId?: string
    stoppedTarget?: ExtensionSettingsTarget | null
  }
  const catalogRank: Record<ChatCommand['kind'], number> = { builtin: 0, registered: 1, mode: 2, skill: 3 }
  const catalogGroup: Record<ChatCommand['kind'], string> = {
    builtin: 'Commands',
    registered: 'Commands',
    mode: 'Modes',
    skill: 'Skills'
  }
  const catalogIcon: Record<ChatCommand['kind'], IconData> = {
    builtin: SlashIcon,
    registered: SlashIcon,
    mode: Layers01Icon,
    skill: BookOpen01Icon
  }
  const items = $derived.by((): Item[] => {
    if (query?.kind === 'argument') {
      const { arg, text } = query
      const typed = text.toLowerCase()
      return (fieldChoices(arg.field, models) ?? [])
        .filter((choice) => choice.label.toLowerCase().includes(typed) || choice.value.toLowerCase().includes(typed))
        .map((choice) => ({
          key: choice.value,
          group: arg.name,
          label: choice.label,
          detail: choice.detail,
          value: choice.value
        }))
    }
    if (query?.kind === 'file') {
      return listedMentions(listings, query.text, owner.folderPath).map((mention) => ({
        key: mention.path,
        group: 'Files',
        label: mention.label,
        detail: mention.detail,
        file: { name: mention.label, folder: mention.folder },
        path: mention.path,
        complete: mention.complete
      }))
    }
    if (query?.kind === 'note') {
      return (notes?.(query.text) ?? []).map((note) => ({
        key: note.id,
        group: 'Notes',
        label: note.label,
        detail: note.detail,
        icon: NoteIcon,
        noteId: note.id
      }))
    }
    if (query?.kind === 'artifact') {
      return (artifacts?.(query.text) ?? []).map((artifact) => ({
        key: artifact.artifactId,
        group: 'Artifacts',
        label: artifact.title,
        detail: artifact.subtitle,
        icon: Layers01Icon,
        artifactId: artifact.artifactId
      }))
    }
    if (query?.kind === 'target') {
      const group = targets?.group ?? 'Wake'
      return (targets?.options(query.text) ?? []).map((option) => ({
        key: option.id,
        group,
        label: option.label,
        detail: option.detail,
        targetId: option.id
      }))
    }
    if (query)
      return catalog
        .filter((item) => item.name.startsWith(query!.text))
        .sort((a, b) => catalogRank[a.kind] - catalogRank[b.kind])
        .map((item) => {
          const stoppedTarget = stoppedCommandTarget(extensions, owner.folderPath, item.origin)
          return {
            key: item.name,
            group: catalogGroup[item.kind],
            label: item.name,
            icon: catalogIcon[item.kind],
            origin: item.origin ?? undefined,
            stopped: !!stoppedTarget,
            stoppedTarget,
            detail: item.description,
            fields:
              item.kind === 'builtin'
                ? commandFields(item).map(([name]) => name)
                : item.argumentHint
                  ? [item.argumentHint]
                  : undefined,
            blocked: !stoppedTarget && running && item.policy === 'when_idle' ? 'when idle' : undefined,
            command: item
          }
        })
    return []
  })
  const open = $derived(!disabled && !textOpen && !!query)
  // What the line above the input explains: the argument under the caret or the command being typed.
  const context = $derived.by(() => {
    if (line?.slot) {
      const required = (line.command.parameters.required ?? []) as string[]
      return {
        title: line.slot.name,
        note: required.includes(line.slot.name) ? undefined : 'optional',
        text: line.slot.field.description ?? ''
      }
    }
    if (line)
      return {
        title: '/' + line.command.name,
        note: running && line.command.policy === 'when_idle' ? 'when idle' : undefined,
        text: line.command.description
      }
    const invoked = registered ?? skill ?? mode
    if (invoked)
      return { title: '/' + invoked.name, note: invoked.argumentHint ?? undefined, text: invoked.description }
    if (hint && hasContent(parts)) return { title: hint.title, note: undefined, text: hint.text }
    return null
  })
  function getParts(): ChatPart[] {
    return view && !textOpen ? documentParts(view.state.doc) : parts
  }
  function syncTargets(): void {
    if (!targets) {
      hasTargetNodes = false
      return
    }
    const docTargets = documentTargets(view!.state.doc)
    hasTargetNodes = docTargets.length > 0
    targets.onChange?.(docTargets)
  }
  // A new draft starts a new history, so a sent message's attachments aren't kept for undo.
  function load(next: ChatPart[]) {
    staleKeywords()
    view!.updateState(
      EditorState.create({ schema: promptSchema, doc: partsDocument(next, checklist), plugins: view!.state.plugins })
    )
    validation = null
    invalid = null
    syncTargets()
    updateQuery()
  }
  /** Writes the draft. Read back: a bound $state target stores a proxy, and the sync effect compares identity. */
  function commit(next: ChatPart[]) {
    parts = next
    lastParts = parts
  }
  function clear(): void {
    commit([])
    if (view) load([])
  }
  export function focus(insert?: string): void {
    if (textOpen) return editor?.focus(insert)
    if (disabled || !view) return
    view.focus()
    if (insert) view.dispatch(view.state.tr.insertText(insert))
  }
  export function insertPart(part: ChatPart): void {
    if (!view || disabled) return
    if (part.type === 'content')
      part = {
        ...part,
        name: uniqueName(
          part.name,
          getParts().flatMap((held) => (held.type === 'content' ? [held.name] : []))
        )
      }
    if (contentBytes([...getParts(), part]) > CONTENT_LIMIT) {
      notify.error('Attachment too large', CONTENT_LIMIT_MESSAGE)
      return
    }
    if (textOpen) return editor?.insertPart(part)
    const { from, to } = view.state.selection
    if (part.type === 'text') view.dispatch(view.state.tr.insertText(part.text, from, to).scrollIntoView())
    else placeChip(part, from, to)
    view.focus()
  }
  export function insertTarget(id: string, label: string): void {
    if (!view || disabled || textOpen) return
    if (documentTargets(view.state.doc).includes(id)) {
      view.focus()
      return
    }
    const { from, to } = view.state.selection
    placeNode(promptSchema.node('target', { id, label }), from, to)
    view.focus()
  }
  function placeNode(node: Node, from: number, to: number) {
    const tr = view!.state.tr.replaceWith(from, to, node)
    // A chip reads as a word: keep a space after it so the next typed text doesn't run into it.
    if (!/\s/.test(tr.doc.textBetween(from + 1, Math.min(from + 2, tr.doc.content.size - 1))))
      tr.insertText(' ', from + 1)
    view!.dispatch(tr.scrollIntoView())
  }
  function placeChip(part: ChatPart, from: number, to: number) {
    placeNode(promptSchema.node('part', { part }), from, to)
  }
  /** Where the caret's line starts: right after the previous `\n`, or the paragraph's start. */
  function lineStart(doc: Node, caret: number): number {
    return caret <= 1 ? 1 : documentText(doc).lastIndexOf('\n', caret - 2) + 2
  }
  /** Adds a checkbox at the start of the caret's line, or removes the one there. */
  export function toggleChecklist(): void {
    if (!checklist || !view || disabled || textOpen) return
    const { state } = view
    const start = lineStart(state.doc, state.selection.from)
    const tr =
      state.doc.nodeAt(start)?.type.name === 'check'
        ? state.tr.delete(start, start + 1)
        : state.tr.insert(start, promptSchema.node('check'))
    view.dispatch(tr.scrollIntoView())
    view.focus()
  }
  /** A new line that continues a checklist, or ends it on an empty item. */
  function newLine() {
    const { state } = view!
    const start = lineStart(state.doc, state.selection.from)
    if (!checklist || state.doc.nodeAt(start)?.type.name !== 'check')
      return view!.dispatch(state.tr.insertText('\n').scrollIntoView())
    const full = documentText(state.doc)
    const end = full.indexOf('\n', start - 1)
    if (!full.slice(start, end === -1 ? full.length : end).trim())
      return view!.dispatch(state.tr.delete(start, start + 1).scrollIntoView())
    const tr = state.tr.insertText('\n')
    const at = tr.selection.from
    tr.insert(at, promptSchema.node('check'))
    view!.dispatch(tr.setSelection(TextSelection.create(tr.doc, at + 1)).scrollIntoView())
  }
  function openText(position = view?.state.selection.from ?? 1, unfold = false): boolean {
    if (!textView || disabled || !view || textOpen) return false
    // The same serialization the text view shows, so the offset is the caret's place in its text.
    const before = view.state.doc.textBetween(1, position, '', leafText)
    query = null
    pasteHint = null
    textOpen = { caret: before.length, unfold }
    return true
  }
  /** Back to the chat input: the session's edits land as one history step, so one Undo reverts them all. */
  function closeText() {
    if (!textOpen || !view) return
    const caret = editor?.caret() ?? textOpen.caret
    textOpen = null
    const next = partsDocument(parts, checklist)
    const tr = view.state.tr
    if (!next.eq(view.state.doc))
      closeHistory(tr.replaceWith(1, view.state.doc.content.size - 1, next.firstChild!.content))
    tr.setSelection(TextSelection.create(tr.doc, Math.min(documentPosition(next, caret), tr.doc.content.size - 1)))
    view.dispatch(tr.scrollIntoView())
    // Close the step after it too, so text typed right away is its own Undo.
    view.dispatch(closeHistory(view.state.tr))
    // The chat input is hidden until this state change renders.
    void tick().then(() => view?.focus())
  }
  async function submit(followUp = false): Promise<void> {
    if (disabled || paused || submitting) return
    closeText()
    validation = null
    const fail = (message: string, name: string | null, caret: number, link?: ExtensionSettingsTarget) => {
      validation = link ? { message, link } : { message }
      invalid = name
      view!.dispatch(view!.state.tr.setSelection(TextSelection.create(view!.state.doc, caret + 1)))
      view!.focus()
    }
    const settle = async (start: () => Promise<string | null>, end: number) => {
      submitting = true
      const error = await start().finally(() => {
        submitting = false
      })
      if (!view) return
      if (error === null) {
        clear()
        focus()
      } else fail(error, null, end)
    }
    const requirePlain = (name: string, currentParts: ChatPart[], end: number) =>
      currentParts.some((part) => part.type !== 'text')
        ? (fail(`/${name} can't take attachments.`, null, end), false)
        : true
    const requireIdle = (name: string, policy: ChatCommand['policy'], end: number) =>
      running && policy === 'when_idle' ? (fail(`/${name} is available when idle.`, null, end), false) : true
    if (view && line) {
      const { command } = line
      const end = documentText(view.state.doc).length
      if (!requirePlain(command.name, getParts(), end) || !requireIdle(command.name, command.policy, end)) return
      if (line.extra) return fail(`/${command.name} doesn't take "${line.extra.text}".`, null, line.extra.to)
      const result = commandArguments(command, Object.fromEntries(line.args.map((arg) => [arg.name, arg.text])))
      if (result.invalid)
        return fail(
          result.message ?? '',
          result.invalid,
          line.args.find((arg) => arg.name === result.invalid)?.to ?? end
        )
      const run = onCommand
      if (!run) return
      return settle(() => run(command.name, result.args), end)
    } else if (view && mode && onMode) {
      const end = documentText(view.state.doc).length
      if (!requireIdle(mode.name, mode.policy, end)) return
      // The rest of the message, chips included, is what the mode starts with.
      const [first, ...others] = getParts()
      const text = first?.type === 'text' ? first.text.slice(mode.name.length + 1).replace(/^\s+/, '') : ''
      const rest: ChatPart[] = text ? [{ type: 'text', text }, ...others] : others
      const enter = onMode
      const name = mode.name
      return settle(() => enter(name, rest), end)
    } else if (view && registered && onCommand) {
      const { name, policy } = registered
      const end = documentText(view.state.doc).length
      const target = stoppedCommandTarget(extensions, owner.folderPath, registered.origin)
      if (target) return fail(`/${name} is stopped. Retry in Settings.`, null, end, target)
      const args = getParts()
      if (!requirePlain(name, args, end) || !requireIdle(name, policy, end)) return
      const text = partsText(args)
        .slice(name.length + 1)
        .trim()
      const run = onCommand
      return settle(() => run(name, { args: text }), end)
    } else if (!blocked) {
      submitting = true
      try {
        await (running && (followUp || !canSteer) && onFollowUp ? onFollowUp() : onSubmit())
      } finally {
        submitting = false
      }
    }
  }
  /** Accepts the highlighted item; `descend` (Tab) types a folder's path into the mention to list it instead. */
  function choose(index = active, descend = false) {
    const item = items[index]
    if (!item || !query || !view) return
    if (item.stoppedTarget) {
      query = null
      openExtensionSettings(item.stoppedTarget)
      return
    }
    if (item.blocked) {
      validation = { message: `/${item.label} is available when idle.` }
      return
    }
    const { from, to } = query
    if (descend && item.complete !== undefined) {
      view.dispatch(view.state.tr.insertText('@' + item.complete, from, to))
      return focus()
    }
    // Separate the inserted name or value from what follows, unless whitespace already does.
    const space = /\s/.test(view.state.doc.textBetween(to, Math.min(to + 1, view.state.doc.content.size - 1)))
      ? ''
      : ' '
    if (query.kind === 'argument' || item.command) {
      const inserted = query.kind === 'argument' ? item.value! : '/' + item.command!.name
      const onward = !(query.kind === 'argument' && query.arg.last)
      const tr = view.state.tr.insertText(inserted + (onward ? space : ''), from, to)
      // Land on the next argument, stepping over whitespace that was already there.
      if (onward && !space) tr.setSelection(TextSelection.create(tr.doc, tr.selection.from + 1))
      view.dispatch(tr)
    } else if (item.path) {
      placeChip({ type: 'file', path: item.path }, from, to)
    } else if (item.noteId) {
      placeChip({ type: 'file', path: NOTE_SCHEME + item.noteId }, from, to)
    } else if (item.artifactId) {
      placeChip({ type: 'file', path: ARTIFACT_SCHEME + item.artifactId }, from, to)
    } else if (item.targetId) {
      placeNode(promptSchema.node('target', { id: item.targetId, label: item.label }), from, to)
    }
    focus()
  }
  /** Lists the typed mention's folder; a reply lands only if its kind asked nothing newer and the chat kept its folder. */
  async function loadFiles(text: string) {
    const folder = owner.folderPath
    const kind = outsidePrefix.test(text) ? 'outside' : 'paths'
    const pending = listMentions(folder, text)
    if (asked[kind] === pending) return
    asked[kind] = pending
    let next: Listing
    try {
      next = await pending
    } catch {
      notify.error('File list unavailable', 'Could not load project paths.')
      return
    }
    if (asked[kind] === pending && owner.folderPath === folder) listings = { ...listings, ...next }
  }
  // Keyword highlights: axo matches the text; offsets are document positions. Every document
  // change drops them (their positions are stale) and invalidates any match in flight.
  let keywordRanges: { from: number; to: number }[] = []
  let keywordGeneration = 0
  let keywordTimer: ReturnType<typeof setTimeout> | undefined
  /** Clears the highlights before the next state is drawn and queues a debounced match; returns whether any were shown. */
  function staleKeywords(): boolean {
    const shown = keywordRanges.length > 0
    const generation = ++keywordGeneration
    keywordRanges = []
    clearTimeout(keywordTimer)
    keywordTimer = setTimeout(() => void matchKeywords(generation), 150)
    return shown
  }
  async function matchKeywords(generation: number) {
    if (!view) return
    const segments = documentText(view.state.doc).split('\ufffc')
    const names = keywords.map((name) => name.toLowerCase())
    // Only saves round trips: axo decides what matches.
    const candidate =
      !!keywordMatches && segments.some((segment) => names.some((name) => segment.toLowerCase().includes(name)))
    let ranges: { from: number; to: number }[] = []
    if (candidate) {
      try {
        const matches = await keywordMatches!(segments)
        let offset = 0
        segments.forEach((segment, index) => {
          for (const match of matches[index] ?? [])
            ranges.push({ from: offset + 1 + match.start, to: offset + 1 + match.end })
          offset += segment.length + 1
        })
      } catch {
        ranges = [] // Highlighting is advisory; a failed match shows none.
      }
    }
    if (!view || generation !== keywordGeneration || (!ranges.length && !keywordRanges.length)) return
    keywordRanges = ranges
    view.dispatch(view.state.tr.setMeta('keywords', true))
  }
  function updateQuery() {
    if (!view) return
    const { selection, doc } = view.state
    const caret = selection.from - 1
    const full = documentText(doc)
    line = parseCommandLine(full, caret, catalog)
    const previous = query?.text
    if (!selection.empty) {
      // A selected mention path (a file chip opened for editing) keeps the picker on it.
      const picked = mentionAt.exec(full.slice(0, selection.to - 1))
      query =
        picked && picked[1].length === selection.to - selection.from
          ? { kind: 'file', text: picked[1], from: selection.from - 1, to: selection.to }
          : null
    } else {
      const text = full.slice(0, caret)
      const slash = catalog.length ? /^\/(\S*)$/.exec(text) : null
      const artifact = artifacts && !slash ? artifactMentionAt.exec(text) : null
      const mention = !slash && !artifact ? mentionAt.exec(text) : null
      const tag = notes && !slash && !artifact && !mention ? /(?:^|\s)#(\S*)$/.exec(text) : null
      const target = targets && !slash && !artifact && !mention && !tag ? /(?:^|\s)!([^\s!]*)$/.exec(text) : null
      const slot = line?.slot
      const choices = slot && fieldChoices(slot.field, models)
      query =
        `${selection.from}:${text}` === dismissed
          ? null
          : slot && choices && !choices.some((choice) => choice.value === slot.text)
            ? { kind: 'argument', text: slot.text, from: slot.from + 1, to: slot.to + 1, arg: slot }
            : slash
              ? {
                  kind: 'command',
                  text: slash[1],
                  from: 1,
                  to: selection.from + /^\S*/.exec(full.slice(caret))![0].length
                }
              : artifact
                ? {
                    kind: 'artifact',
                    text: artifact[1],
                    from: selection.from - artifact[1].length - 2,
                    to: selection.from
                  }
                : mention
                  ? { kind: 'file', text: mention[1], from: selection.from - mention[1].length - 1, to: selection.from }
                  : tag
                    ? { kind: 'note', text: tag[1], from: selection.from - tag[1].length - 1, to: selection.from }
                    : target
                      ? {
                          kind: 'target',
                          text: target[1],
                          from: selection.from - target[1].length - 1,
                          to: selection.from
                        }
                      : null
    }
    if (query?.text !== previous)
      active = Math.max(
        0,
        items.findIndex((item) => !item.blocked)
      )
    if (query?.kind === 'file') void loadFiles(query.text)
    updatePredict()
  }

  // Inline ghost-text prediction: requests the typed run around the caret (between `\ufffc` chip boundaries).
  let ghost: { pos: number; text: string; before: string; after: string } | null = null
  let ghostDismissedAt: string | null = null
  function typedRunAtCaret(): { pos: number; run: TypedRun } | null {
    if (!predict || !view || disabled || open || line) return null
    const { selection, doc } = view.state
    if (!selection.empty) return null
    const caret = selection.from - 1
    const full = documentText(doc)
    const start = caret > 0 ? full.lastIndexOf('\ufffc', caret - 1) + 1 : 0
    const endIdx = full.indexOf('\ufffc', caret)
    const end = endIdx === -1 ? full.length : endIdx
    return { pos: selection.from, run: { before: full.slice(start, caret), after: full.slice(caret, end) } }
  }
  function redrawGhost() {
    if (view) view.dispatch(view.state.tr.setMeta('ghost', true))
  }
  function clearGhost(redraw = false) {
    const had = ghost !== null
    ghost = null
    predictRequester.clear()
    if (redraw && had) redrawGhost()
  }
  function acceptGhost(): boolean {
    if (!ghost || !view || disabled || !view.state.selection.empty || view.state.selection.from !== ghost.pos) {
      return false
    }
    const text = ghost.text
    ghost = null
    ghostDismissedAt = null
    predictRequester.clear()
    view.dispatch(view.state.tr.insertText(text))
    return true
  }
  const predictRequester = createPredictRequester((run, text) => {
    const current = typedRunAtCaret()
    if (!current || current.run.before !== run.before || current.run.after !== run.after) return
    const key = `${run.before}\0${run.after}`
    if (ghostDismissedAt === key) return
    const next = text ? { pos: current.pos, text, before: run.before, after: run.after } : null
    if (ghost?.pos === next?.pos && ghost?.text === next?.text) return
    ghost = next
    redrawGhost()
  })
  function updatePredict() {
    const current = typedRunAtCaret()
    if (!current || !current.run.before) {
      clearGhost(true)
      return
    }
    const { pos, run } = current
    const key = `${run.before}\0${run.after}`
    if (ghostDismissedAt === key) {
      clearGhost(true)
      return
    }
    ghostDismissedAt = null
    // Trim the active ghost locally when the user types its next character(s) so there is no flicker.
    let changed = false
    if (ghost && ghost.after === run.after && run.before.startsWith(ghost.before)) {
      const typed = run.before.slice(ghost.before.length)
      if (typed.length > 0 && ghost.text.startsWith(typed)) {
        const rest = ghost.text.slice(typed.length)
        ghost = rest ? { pos, text: rest, before: run.before, after: run.after } : null
        changed = true
      } else if (run.before !== ghost.before) {
        ghost = null
        changed = true
      }
    } else if (ghost && (ghost.before !== run.before || ghost.after !== run.after)) {
      ghost = null
      changed = true
    }
    if (changed) redrawGhost()
    predictRequester.request(run)
  }
  function decorations(state: EditorState): DecorationSet {
    const decorations: Decoration[] = []
    // Chips a selection covers light up like selected text; the browser can't paint the
    // selection of a non-editable element itself.
    const { from, to, empty } = state.selection
    if (!empty)
      state.doc.nodesBetween(from, to, (node, pos) => {
        if (node.type.name === 'part' || node.type.name === 'check' || node.type.name === 'target')
          decorations.push(Decoration.node(pos, pos + node.nodeSize, { 'data-selected': '' }))
      })
    // A mode's `/name` reads like a command name, a skill's like the chip it becomes once sent;
    // keywords axo matched read as accent.
    const docParts = documentParts(state.doc)
    const invoked = onMode ? invokedCommand(docParts, commands, 'mode') : null
    if (invoked) decorations.push(Decoration.inline(1, invoked.name.length + 2, { class: 'font-medium text-bright' }))
    const invokedSkill = invokedCommand(docParts, commands, 'skill')
    if (invokedSkill) decorations.push(Decoration.inline(1, invokedSkill.name.length + 2, { class: chipVariants() }))
    for (const range of keywordRanges)
      decorations.push(Decoration.inline(range.from, range.to, { class: 'font-medium text-accent' }))
    if (ghost && empty && from === ghost.pos && ghost.text) {
      const ghostText = ghost.text
      decorations.push(
        Decoration.widget(
          ghost.pos,
          () => {
            const el = document.createElement('span')
            el.className = 'pointer-events-none select-none text-subtle/60'
            el.setAttribute('aria-hidden', 'true')
            el.textContent = ghostText
            return el
          },
          { side: 1, key: `ghost:${ghost.pos}:${ghostText}` }
        )
      )
    }
    // The built-in command being typed is styled: its name, each argument as a pill, the arguments
    // still to come as placeholders, and anything invalid in red. The text itself stays plain.
    const parsed = parseCommandLine(documentText(state.doc), state.selection.from - 1, catalog)
    if (!parsed) return DecorationSet.create(state.doc, decorations)
    const pill = 'rounded-sm px-0.5 box-decoration-clone'
    decorations.push(Decoration.inline(1, parsed.nameEnd + 1, { class: 'font-medium text-bright' }))
    for (const arg of parsed.args) {
      decorations.push(
        Decoration.inline(arg.from + 1, arg.to + 1, {
          class: `${pill} ${arg.name === invalid ? 'bg-danger-bg text-danger-bright' : 'bg-raised text-fg'}`
        })
      )
    }
    if (parsed.extra)
      decorations.push(
        Decoration.inline(parsed.extra.from + 1, parsed.extra.to + 1, {
          class: `${pill} bg-danger-bg text-danger-bright`
        })
      )
    if (parsed.missing.length) {
      const missing = parsed.missing
      decorations.push(
        Decoration.widget(
          state.doc.content.size - 1,
          () => {
            const hint = document.createElement('span')
            hint.className = 'pointer-events-none select-none'
            for (const name of missing) {
              const placeholder = hint.appendChild(document.createElement('span'))
              placeholder.className = `ms-1.5 rounded-sm border px-1 text-sm ${name === invalid ? 'border-danger/40 text-danger' : 'border-edge text-subtle'}`
              placeholder.textContent = name
            }
            return hint
          },
          { side: 1, key: `missing:${missing.join(' ')}:${invalid}` }
        )
      )
    }
    return DecorationSet.create(state.doc, decorations)
  }
  // Chat keymap commands for this input (handlers return false to pass a key on). An open
  // suggestion list takes the navigation commands, so Enter picks rather than sends.
  const listing = () => !disabled && open && items.length > 0
  const scope: KeyScope = {
    text: true,
    commands: {
      send: () => {
        if (disabled || listing()) return false
        void submit(false)
      },
      followUp: () => {
        if (disabled || listing()) return false
        void submit(true)
      },
      newline: () => {
        if (disabled || !view) return false
        newLine()
      },
      activate: () => {
        if (!listing()) return false
        choose(active)
      },
      complete: () => {
        if (listing()) choose(active, true)
        else if (!acceptGhost()) return false
      },
      previous: () => {
        if (listing()) active = (active - 1 + items.length) % items.length
        else if (onLeaveUp && view?.state.selection.empty && view.state.selection.from <= 1) onLeaveUp()
        else return false
      },
      next: () => {
        if (!listing()) return false
        active = (active + 1) % items.length
      },
      leave: () => {
        if (open && view) {
          dismissed = `${view.state.selection.from}:${documentText(view.state.doc).slice(0, view.state.selection.from - 1)}`
          query = null
        } else if (ghost) {
          ghostDismissedAt = `${ghost.before}\0${ghost.after}`
          clearGhost(true)
        } else if (onCancel) onCancel()
        else return false
      },
      stop: () => {
        if (open || !onStop) return false
        onStop()
      },
      textView: () => openText() || false,
      checklist: () => (checklist ? toggleChecklist() : false)
    }
  }
  // Tab on a focused checkbox moves focus instead of completing a suggestion at the text caret.
  const checkScope: KeyScope = { native: ['complete'] }
  const historyKeys = keydownHandler({ 'Mod-z': undo, 'Mod-Shift-z': redo, 'Mod-y': redo })

  /**
   * Opens a chip for editing: a file becomes its `@path` with the path selected, so the picker lists
   * it and typing replaces it; a paste opens in the text view. Other chips have nothing to edit.
   */
  function editChip(pos: number, node: Node): boolean {
    if (disabled || node.type.name !== 'part') return false
    const part = node.attrs.part as ChatPart
    if (part.type === 'paste') return openText(pos, true)
    if (part.type !== 'file' || part.path.startsWith(NOTE_SCHEME) || part.path.startsWith(ARTIFACT_SCHEME)) return false
    const typed = partText(part)
    const start = pos + typed.indexOf(part.path)
    const tr = view!.state.tr.replaceWith(pos, pos + node.nodeSize, promptSchema.text(typed))
    view!.dispatch(tr.setSelection(TextSelection.create(tr.doc, start, start + part.path.length)))
    return true
  }
  /** Steps over, or deletes, the chip beside the caret in one keypress, as with a character. */
  function chipKey(direction: -1 | 1, remove = false): boolean {
    if (!view) return false
    const { selection } = view.state
    if (!selection.empty) return false
    const node = direction < 0 ? selection.$from.nodeBefore : selection.$from.nodeAfter
    if (!node || node.isText) return false
    const from = direction < 0 ? selection.from - node.nodeSize : selection.from
    if (remove && editChip(from, node)) return true
    view.dispatch(
      remove
        ? view.state.tr.delete(from, from + node.nodeSize)
        : view.state.tr.setSelection(TextSelection.create(view.state.doc, selection.from + direction * node.nodeSize))
    )
    return true
  }
  async function receive(data: DataTransfer) {
    const attachments = [...data.files]
    if (attachments.length) {
      if (attachments.reduce((size, file) => size + file.size, contentBytes(getParts())) > CONTENT_LIMIT) {
        notify.error('Attachment too large', CONTENT_LIMIT_MESSAGE)
        return
      }
      for (const file of attachments) {
        const bytes = await blobBase64(file)
        const stamp = new Date().toISOString().replace(/[-:]/g, '').replace('T', '-').slice(0, 15)
        const extension =
          file.type === 'image/jpeg' ? 'jpg' : file.type.startsWith('image/') ? file.type.slice(6) : 'bin'
        insertPart({ type: 'content', name: file.name || `paste-${stamp}.${extension}`, bytes })
      }
      return
    }
    const text = data.getData('text/plain').replace(/\r\n?/g, '\n')
    if (text) {
      const slug = artifacts ? matchShareUrl(text, getShareHosts(hostOf(owner.folderPath))) : null
      if (slug) {
        insertPart({ type: 'file', path: ARTIFACT_SCHEME + slug })
      } else if (isLargePaste(text)) {
        insertPart({ type: 'paste', text })
        if (textView) pasteHint = text.split('\n').length
      } else focus(text)
    }
  }
  onMount(() => {
    view = new EditorView(host, {
      state: EditorState.create({
        schema: promptSchema,
        doc: partsDocument(parts, checklist),
        plugins: [
          history(),
          new Plugin({ props: { decorations } }),
          keymap({
            'Mod-a': selectAll,
            ArrowLeft: () => chipKey(-1),
            ArrowRight: () =>
              (ghost && (ghost.after === '' || ghost.after.startsWith('\n')) && acceptGhost()) || chipKey(1),
            Backspace: (state, dispatch) => chipKey(-1, true) || deleteSelection(state, dispatch),
            Delete: (state, dispatch) => chipKey(1, true) || deleteSelection(state, dispatch)
          })
        ]
      }),
      // Selected text takes the same fill as a selected chip. ProseMirror's separator <img> keeps the
      // caret placeable after a trailing chip; it must not render.
      attributes: {
        role: 'textbox',
        'aria-multiline': 'true',
        'aria-label': placeholder,
        class:
          'min-h-14 max-h-60 overflow-y-auto whitespace-pre-wrap break-words px-4 pt-3 pb-2 text-base leading-relaxed text-fg outline-none selection:bg-selection selection:text-bright max-md:px-3 max-md:text-xl [&_img.ProseMirror-separator]:inline [&_img.ProseMirror-separator]:border-0 [&_img.ProseMirror-separator]:m-0'
      },
      editable: () => !disabled,
      dispatchTransaction(transaction) {
        if (transaction.docChanged) {
          pasteHint = null
          validation = null
          invalid = null
          staleKeywords()
        }
        view!.updateState(view!.state.apply(transaction))
        if (transaction.docChanged) {
          commit(documentParts(view!.state.doc))
          syncTargets()
        }
        if (!transaction.getMeta('ghost') && !transaction.getMeta('keywords')) {
          updateQuery()
        }
      },
      // Chat commands (send, newline, suggestions) reach `scope` through ChatKeys before ProseMirror.
      handleKeyDown: historyKeys,
      handlePaste: (_view, event) => {
        if (!event.clipboardData) return false
        // Text copied from this composer carries its chips; let ProseMirror paste that slice as-is.
        if (event.clipboardData.getData('text/html').includes(chipOrigin)) return false
        void receive(event.clipboardData).catch(() => notify.error('Paste failed', 'Could not read clipboard content.'))
        return true
      },
      clipboardTextSerializer: (slice) => slice.content.textBetween(0, slice.content.size, '\n', leafText),
      // A click on a chip puts the caret on the nearer side of it, as on a character.
      handleClickOn: (view, _pos, node, nodePos, event, direct) => {
        if (!direct || (node.type.name !== 'part' && node.type.name !== 'target')) return false
        if (node.type.name === 'part' && event.button === 0 && editChip(nodePos, node)) return true
        const box = (view.nodeDOM(nodePos) as HTMLElement).getBoundingClientRect()
        const side = event.clientX > box.left + box.width / 2 ? node.nodeSize : 0
        view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, nodePos + side)))
        return true
      },
      handleDrop: (_view, event, _slice, moved) => {
        if (moved || !event.dataTransfer) return false
        if (event.dataTransfer.types.includes(DND_MIME.AXOME_ITEM)) return true // the root's drop target turns Axome items into chips
        const position = view!.posAtCoords({ left: event.clientX, top: event.clientY })
        if (position) view!.dispatch(view!.state.tr.setSelection(TextSelection.create(view!.state.doc, position.pos)))
        void receive(event.dataTransfer).catch(() => notify.error('Drop failed', 'Could not read dropped content.'))
        return true
      },
      nodeViews: {
        part(node) {
          const dom = document.createElement('span')
          dom.contentEditable = 'false'
          // The chip paints its own selected state; the browser's highlight would cover only its text.
          dom.className = 'select-none'
          const component = mount(PartChip, {
            target: dom,
            props: { part: node.attrs.part as ChatPart, owner, interactive: false }
          })
          return {
            dom,
            ignoreMutation: () => true,
            destroy: () => {
              void unmount(component)
            }
          }
        },
        target(node) {
          const dom = document.createElement('span')
          dom.contentEditable = 'false'
          dom.className = 'select-none'
          const chip = document.createElement('span')
          chip.dataset.slot = 'target-chip'
          chip.className = cn(
            chipVariants({ tone: 'accent' }),
            'font-mono in-data-selected:bg-selection in-data-selected:text-bright'
          )
          chip.textContent = node.attrs.label as string
          dom.appendChild(chip)
          return { dom, ignoreMutation: () => true }
        },
        check(node, editor, getPos) {
          const dom = document.createElement('span')
          dom.contentEditable = 'false'
          dom.className = 'me-1.5 inline-flex items-center align-middle select-none'
          const unscope = keys.scope(() => checkScope)(dom)
          const props = $state({
            checked: node.attrs.checked as boolean,
            get disabled() {
              return disabled
            },
            'aria-label': 'Checklist item',
            class: 'cursor-pointer',
            onmousedown(event: MouseEvent) {
              if (editor.hasFocus()) event.preventDefault()
            },
            onkeydown(event: KeyboardEvent) {
              // Keep document undo available without sending the checkbox's other keys to the editor.
              if (!disabled && historyKeys(editor, event)) event.preventDefault()
            },
            onCheckedChange(checked: boolean) {
              if (disabled || !dom.isConnected) return
              const pos = getPos()
              if (pos === undefined || editor.nodeDOM(pos) !== dom) return
              editor.dispatch(editor.state.tr.setNodeAttribute(pos, 'checked', checked))
            }
          })
          const component = mount(Checkbox, { target: dom, props })
          return {
            dom,
            update(next) {
              if (next.type !== node.type) return false
              props.checked = next.attrs.checked as boolean
              return true
            },
            stopEvent: () => true,
            ignoreMutation: () => true,
            destroy: () => {
              unscope()
              void unmount(component)
            }
          }
        }
      }
    })
    lastParts = parts
    return () => {
      clearTimeout(keywordTimer)
      keywordGeneration++
      view?.destroy()
      view = undefined
    }
  })
  // A changed keyword set (toolbox loaded, a keyword toggled, the session created) re-matches the draft.
  const keywordKey = $derived(`${!!keywordMatches}\n${keywords.join('\n')}`)
  $effect(() => {
    void keywordKey
    untrack(() => {
      if (staleKeywords()) view?.dispatch(view.state.tr.setMeta('keywords', true))
    })
  })
  async function dropPayload(payload: DragPayload, x: number, y: number) {
    const position = view?.posAtCoords({ left: x, top: y })
    if (position && view) view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, position.pos)))
    // Paths axo's host can open are referenced; local files dropped on a remote chat are copied in.
    for (const item of payload.items) {
      if (item.kind === 'file') {
        const path = resolveProjectFile(item.folderPath, item.path)
        if (onHost(path, owner.folderPath))
          insertPart({ type: 'file', path: fileReference(path, owner.folderPath, item.isDir) })
        else notify.error("Can't attach from here", "Drop a file from this chat's machine or from your computer.")
      } else if (item.kind === 'os-files') {
        for (const path of item.paths) {
          if (onHost(path, owner.folderPath)) {
            insertPart({ type: 'file', path: fileReference(path, owner.folderPath) })
            continue
          }
          try {
            const bytes = await readAttachment('/', path, CONTENT_LIMIT - contentBytes(getParts()))
            insertPart({ type: 'content', name: path.split('/').pop() || 'attachment', bytes })
          } catch (error) {
            notify.error("Can't attach from here", getErrorMessage(error))
          }
        }
      }
    }
  }
  $effect(() => {
    const next = parts
    if (view && next !== lastParts) {
      lastParts = next
      if (!partsDocument(next, checklist).eq(view.state.doc)) load(next)
      editor?.load(next)
    }
  })
  $effect(() => {
    void disabled
    view?.setProps({ editable: () => !disabled })
    if (view) {
      view.dom.setAttribute('aria-label', placeholder)
      view.dom.setAttribute('aria-autocomplete', 'list')
      if (open) view.dom.setAttribute('aria-controls', `${id}-options`)
      else view.dom.removeAttribute('aria-controls')
      if (open && items[active]) view.dom.setAttribute('aria-activedescendant', `${id}-options-${active}`)
      else view.dom.removeAttribute('aria-activedescendant')
    }
  })
</script>

<!-- Capture before the composer consumes Enter; Alt is transient, never a saved send mode. -->
<svelte:window
  onkeydowncapture={(event) => (altHeld = event.altKey)}
  onkeyupcapture={(event) => (altHeld = event.altKey)}
  onblur={() => (altHeld = false)}
/>

<div
  bind:this={root}
  data-slot="prompt-input-root"
  role="group"
  aria-label="Message composer"
  tabindex="-1"
  class={cn(
    'relative flex flex-col rounded-xl border border-edge bg-surface transition-colors outline-none focus-within:border-accent',
    className
  )}
  {@attach promptInputDropTarget({ id, canAcceptDrop: () => !disabled, onDrop: dropPayload })}
>
  {#if open}
    <PromptSuggestions
      anchor={suggestionsBelow ?? root!}
      side={suggestionsBelow ? 'below' : 'above'}
      id={`${id}-options`}
      label={query?.kind === 'argument'
        ? `${query.arg.name} values`
        : query?.kind === 'file'
          ? 'Project paths'
          : query?.kind === 'note'
            ? 'Notes'
            : query?.kind === 'artifact'
              ? 'Artifacts'
              : query?.kind === 'target'
                ? (targets?.group ?? 'Wake targets')
                : 'Commands'}
      {items}
      {active}
      onPick={(index) => choose(index)}
    />
  {/if}
  {#if cap}{@render cap()}{/if}
  {#if context || alertMessage || pasteHint}
    <div class="flex min-w-0 items-baseline gap-2 border-b border-edge px-4 py-2 text-sm">
      {#if alertMessage}
        <span role="alert" class="truncate text-danger">{alertMessage}</span>
        {#if validation?.link}
          {@const link = validation.link}
          <Button variant="text" size="xs" onclick={() => openExtensionSettings(link)}>Open Extensions</Button>
        {/if}
      {:else if pasteHint}
        <span class="min-w-0 truncate text-muted">{pasteHint} lines pasted as a chip</span>
        <span class="flex shrink-0 items-center gap-1.5 text-muted"
          ><KeyHint keys={chatShortcut('textView')} /> edit as text</span
        >
      {:else if context}
        <span class="shrink-0 font-medium text-bright">{context.title}</span>
        {#if context.note}<span class="shrink-0 text-xs text-subtle">{context.note}</span>{/if}
        <span class="min-w-0 truncate text-muted">{context.text}</span>
      {/if}
    </div>
  {/if}
  {#if textOpen}
    <PromptTextView
      bind:this={editor}
      {parts}
      start={textOpen}
      {owner}
      {disabled}
      {running}
      canFollowUp={!!onFollowUp}
      onParts={(next) => {
        validation = null
        invalid = null
        commit(next)
      }}
      onSend={(followUp) => void submit(followUp)}
      onClose={closeText}
      onFiles={(data) =>
        void receive(data).catch(() => notify.error('Paste failed', 'Could not read clipboard content.'))}
    />
  {/if}
  <div class={cn('relative', textOpen && 'hidden')}>
    <div bind:this={host} {@attach keys.scope(() => scope)}></div>
    {#if !parts.length && !hasTargetNodes}
      <span
        aria-hidden="true"
        class="pointer-events-none absolute top-3 right-4 left-4 flex items-baseline gap-3 truncate text-base text-subtle"
      >
        {placeholder}
        {#if hints}
          <span data-slot="prompt-hints" class="flex min-w-0 gap-3 text-sm">
            {#if catalog.length}<span><span class="font-mono text-muted">/</span> commands</span>{/if}
            <span><span class="font-mono text-muted">@</span> files</span>
            {#if notes}<span><span class="font-mono text-muted">#</span> notes</span>{/if}
            {#if artifacts}<span><span class="font-mono text-muted">@@</span> artifacts</span>{/if}
            {#if targets}<span><span class="font-mono text-muted">!</span> wake</span>{/if}
          </span>
        {/if}
      </span>
    {/if}
  </div>
  {#if start || end || sendButton}
    <div class="flex items-center gap-1.5 px-2.5 pt-1 pb-2.5">
      {#if start}{@render start()}{/if}
      <div class="ms-auto flex min-w-0 items-center gap-1.5">
        {#if end}{@render end()}{/if}
        {#if sendButton}
          {#if showStop}
            <IconButton
              size="md"
              tone="danger"
              tooltip="Stop"
              shortcut={chatShortcut('stop')}
              tooltipSide="top"
              class="shrink-0 bg-danger-bg text-danger hover:bg-danger/20"
              onclick={() => onStop?.()}
            >
              <Icon icon={StopIcon} size={13} />
            </IconButton>
          {:else}
            <IconButton
              size="md"
              tooltip={sendMode === 'send' ? 'Send' : sendMode === 'steer' ? 'Steer' : 'Follow-up'}
              shortcut={chatShortcut(sendMode === 'followUp' ? 'followUp' : textOpen ? 'textSend' : 'send')}
              tooltipSide="top"
              disabled={!canSend}
              class={cn('shrink-0', canSend && 'bg-accent-dim text-on-accent hover:bg-accent hover:text-on-accent')}
              onclick={(event) => void submit(event.altKey)}
            >
              <Icon
                icon={sendMode === 'send' ? ArrowUp02Icon : sendMode === 'steer' ? Navigation03Icon : Queue01Icon}
                size={14}
              />
            </IconButton>
          {/if}
        {/if}
      </div>
    </div>
  {/if}
</div>
