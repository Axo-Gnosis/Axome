<!--
  @component
  NoteEditor. The one note editor, used in place by a card and as the capture card atop the Notes view. The body is the
  chat composer (chips, `@` files, pasted images, checklist lines, Alt+G text view); tags sit in its
  footer and a bar below holds colour, checklist, pin, attach and save.

  Capture (`note` null): Enter saves, Esc discards. Card: Enter is a new line and Esc saves.
  Either way ✓ or a click anywhere outside saves; a card also saves once when it goes away mid-edit.
  While a save runs the controls are disabled; a failed save keeps the draft open for correction.
-->

<script lang="ts">
  import { onDestroy, onMount, untrack } from 'svelte'
  import { IconButton, iconButtonVariants } from '$lib/components/ui/button'
  import * as DropdownMenu from '$lib/components/ui/dropdown-menu'
  import { CheckIcon, CheckListIcon, PaperclipIcon, PinIcon, PlusIcon, XIcon } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import { PromptInput } from '$lib/features/chat/elements/prompt-input'
  import { fileReference } from '$lib/features/chat/elements/prompt-input/attachments'
  import { chatShortcut } from '$lib/features/chat/keymap/bindings.svelte'
  import { hasContent } from '$lib/features/chat/parts/parts'
  import { selectFile } from '$lib/features/browser/state.svelte'
  import { cn } from '$lib/utils/cn'
  import type { ChatPart, Note, NoteColor, NoteInput } from '$lib/types/backend'
  import { deleteNote, noteInput, saveNote, type TagCount } from './state.svelte'
  import { noteCardClass, noteSwatchClass } from './visual'
  import NoteColorSwatches from './NoteColorSwatches.svelte'
  import NoteTagInput from './NoteTagInput.svelte'

  let {
    folderPath,
    note,
    folderTags,
    onDone
  }: {
    folderPath: string
    /** null: the capture card, a new note. */
    note: Note | null
    /** The folder's tags with their counts, offered as suggestions. */
    folderTags: TagCount[]
    /** The edit ended: saved, deleted, unchanged or discarded. */
    onDone: () => void
  } = $props()

  // Fixed at mount: a save on unmount must reach the folder and the editor that were open.
  const seed = untrack(() => note)
  const folder = untrack(() => folderPath)
  const onEnd = untrack(() => onDone)
  const capture = seed === null
  let parts = $state<ChatPart[]>(seed?.parts ?? [])
  let tags = $state<string[]>(seed?.tags ?? [])
  let color = $state<NoteColor | null>(seed?.color ?? null)
  let pinned = $state(seed?.pinned ?? false)
  let addingTag = $state(false)
  let saving = $state(false)
  let failed = $state(false)
  let composer = $state<PromptInput>()
  let root: HTMLDivElement
  // The suggestions hang below the card, over the bar.
  let card = $state<HTMLDivElement>()
  // The attach picker is an app overlay outside the card: clicks in it are not click-away.
  let picking = false
  // The edit ended; nothing may submit again.
  let done = false

  const owner = { folderPath: folder, sessionId: null }

  onMount(() => composer?.focus())
  // A card unmounted mid-edit (another view, another card) saves what was typed, once.
  onDestroy(() => {
    if (!capture) void save(false)
  })

  export function focus(): void {
    composer?.focus()
  }

  function finish() {
    done = true
    onEnd()
  }

  // After an unconfirmed save only an explicit submit (✓, Enter, a card's Esc) tries again: never click-away or unmount.
  async function save(explicit = true) {
    if (done || saving || (failed && !explicit)) return
    const input: NoteInput = { id: seed?.id ?? null, parts: $state.snapshot(parts), tags: [...tags], color, pinned }
    const empty = !hasContent(input.parts) && !input.tags.length
    if ((empty && !seed) || (seed && JSON.stringify(input) === JSON.stringify(noteInput(seed)))) return finish()
    saving = true
    const ok = empty ? await deleteNote(folder, seed!.id) : !!(await saveNote(folder, input))
    saving = false
    failed = !ok
    if (ok) finish()
  }

  function discard() {
    if (!done && !saving) finish()
  }

  // Opens against the button, the same popup the chat's paperclip opens.
  async function attachFile(anchor: HTMLElement) {
    picking = true
    try {
      const picked = await selectFile({ path: folder, anchor })
      if (picked) composer?.insertPart({ type: 'file', path: fileReference(picked.path, folder, picked.folder) })
    } finally {
      picking = false
    }
  }

  $effect(() => {
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Element | null
      if (
        picking ||
        !target ||
        root.contains(target) ||
        target.closest('[role="menu"], [data-slot="prompt-suggestions"]')
      )
        return
      void save(false)
    }
    window.addEventListener('pointerdown', onPointerDown, true)
    return () => window.removeEventListener('pointerdown', onPointerDown, true)
  })
</script>

<div bind:this={root} class="flex flex-col gap-1.5">
  <div bind:this={card} class={noteCardClass(color, 'border-accent')}>
    <PromptInput
      bind:this={composer}
      bind:parts
      {owner}
      commands={[]}
      checklist
      textView
      predict={false}
      sendButton={false}
      suggestionsBelow={card}
      submitOnEnter={capture}
      disabled={saving}
      class="rounded-none border-0 bg-transparent focus-within:border-0"
      placeholder="Jot a note…"
      onSubmit={save}
      onCancel={capture ? discard : () => void save()}
    />
    <div class="flex flex-wrap items-center gap-1 px-3 pb-2">
      {#each tags as tag (tag)}
        <span class="group inline-flex h-6 items-center gap-1 rounded-md bg-raised px-1.5 text-xs text-fg">
          #{tag}
          <button
            type="button"
            aria-label="Remove #{tag}"
            class="text-subtle hover:text-bright disabled:opacity-50"
            disabled={saving}
            onclick={() => (tags = tags.filter((held) => held !== tag))}
          >
            <Icon icon={XIcon} size={10} />
          </button>
        </span>
      {/each}
      {#if addingTag && !saving}
        <NoteTagInput
          {tags}
          used={folderTags}
          onAdd={(tag) => {
            if (!tags.includes(tag)) tags = [...tags, tag]
          }}
          onClose={() => {
            addingTag = false
            composer?.focus()
          }}
        />
      {:else}
        <IconButton tooltip="Add tag" disabled={saving} onclick={() => (addingTag = true)}>
          <Icon icon={PlusIcon} size={12} />
        </IconButton>
      {/if}
    </div>
  </div>
  {#if failed}
    <p class="px-1 text-xs text-danger">Not confirmed as saved. Check the list before trying again.</p>
  {/if}
  <div class="flex items-center gap-1 rounded-lg border border-edge bg-surface px-1.5 py-1">
    <DropdownMenu.Root>
      <DropdownMenu.Trigger aria-label="Colour" disabled={saving} class={cn(iconButtonVariants({ size: 'md' }))}>
        <span class={cn('size-3 rounded-full border border-edge-strong', noteSwatchClass(color))}></span>
      </DropdownMenu.Trigger>
      <DropdownMenu.Content align="start">
        <NoteColorSwatches value={color} onPick={(next) => (color = next)} />
      </DropdownMenu.Content>
    </DropdownMenu.Root>
    <IconButton
      size="md"
      tooltip="Checklist"
      shortcut={chatShortcut('checklist')}
      disabled={saving}
      onclick={() => composer?.toggleChecklist()}
    >
      <Icon icon={CheckListIcon} size={14} />
    </IconButton>
    <IconButton
      size="md"
      tooltip={pinned ? 'Unpin' : 'Pin'}
      active={pinned}
      disabled={saving}
      class={pinned ? 'bg-accent-bg text-accent hover:bg-accent-bg hover:text-accent-bright' : ''}
      onclick={() => (pinned = !pinned)}
    >
      <Icon icon={PinIcon} size={14} />
    </IconButton>
    <IconButton
      size="md"
      tooltip="Attach file"
      disabled={saving}
      onclick={(event) => event.currentTarget instanceof HTMLElement && void attachFile(event.currentTarget)}
    >
      <Icon icon={PaperclipIcon} size={14} />
    </IconButton>
    <IconButton size="md" tooltip="Save" class="ms-auto" disabled={saving} onclick={() => void save()}>
      <Icon icon={CheckIcon} size={14} />
    </IconButton>
  </div>
</div>
