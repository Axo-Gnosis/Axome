<!--
  @component
  NoteCard. One note in the sidebar. At rest: its body, a footer of tags and checklist progress (or
  age), and axo's latest comment with the older ones behind "History". A click on the body edits it
  in place; right-click holds Add to chat, pin, colour, tags, archive and delete.
-->

<script lang="ts">
  import * as ContextMenu from '$lib/components/ui/context-menu'
  import {
    ArchiveIcon,
    Delete02Icon,
    HashtagIcon,
    MessageAdd01Icon,
    PinIcon,
    PinOffIcon,
    PlusIcon
  } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import { checkProgress, toggleCheck } from '$lib/features/chat/parts/checklist'
  import { confirmAsync, promptAsync } from '$lib/features/confirm/service.svelte'
  import { cn } from '$lib/utils/cn'
  import { formatFullDate, timeAgo } from '$lib/utils/date'
  import type { Note, NoteInput } from '$lib/types/backend'
  import { addNoteToChat } from './addToChat'
  import { archiveNote, deleteNote, isNoteWriting, noteInput, saveNote, type TagCount } from './state.svelte'
  import { noteCardClass } from './visual'
  import NoteBody from './NoteBody.svelte'
  import NoteColorSwatches from './NoteColorSwatches.svelte'
  import NoteEditor from './NoteEditor.svelte'

  let {
    folderPath,
    note,
    folderTags,
    editing,
    highlighted = false,
    onEdit,
    onClose,
    onTag
  }: {
    folderPath: string
    note: Note
    /** The folder's tags with their counts, computed once by the sidebar. */
    folderTags: TagCount[]
    editing: boolean
    /** Briefly ringed after a `note://` link revealed it. */
    highlighted?: boolean
    onEdit: () => void
    /** The edit this card opened ended. */
    onClose: () => void
    /** A footer tag was clicked. */
    onTag: (tag: string) => void
  } = $props()

  let historyOpen = $state(false)
  const progress = $derived(checkProgress(note.parts))
  const latest = $derived(note.comments.at(-1) ?? null)
  const older = $derived(note.comments.slice(0, -1).reverse())
  // An earlier save or delete is not yet reflected in `note`: it must not seed another write.
  const writing = $derived(isNoteWriting(folderPath, note.id))

  function update(patch: Partial<NoteInput>) {
    if (writing) return
    void saveNote(folderPath, { ...noteInput(note), ...patch })
  }

  function setTag(tag: string, on: boolean) {
    update({ tags: on ? [...note.tags.filter((held) => held !== tag), tag] : note.tags.filter((held) => held !== tag) })
  }

  async function newTag() {
    const tag = (await promptAsync({ title: 'New tag', placeholder: 'tag', confirmLabel: 'Add' }))?.trim()
    if (tag) setTag(tag.replace(/^#+/, '').toLowerCase(), true)
  }

  async function remove() {
    const ok = await confirmAsync({
      title: 'Delete note?',
      message: `"${note.title}" and its comments are deleted for good.`,
      confirmLabel: 'Delete'
    })
    if (ok && !writing) await deleteNote(folderPath, note.id)
  }

  function onclick(event: MouseEvent) {
    const target = event.target as Element
    if (target.closest('button, a, input, [role="checkbox"], [data-note-comment], [data-slot="part-chip"]')) return
    if (window.getSelection()?.toString() || writing) return
    onEdit()
  }
</script>

{#snippet comment(entry: Note['comments'][number])}
  <div class="flex items-baseline gap-1.5 text-subtle">
    <span class="font-medium text-accent">axo</span>
    <span>{entry.closed ? 'closed' : 'comment'}</span>
    <span class="ms-auto" title={formatFullDate(entry.createdAt)}>{timeAgo(entry.createdAt)}</span>
  </div>
  <p class="break-words whitespace-pre-wrap text-fg">{entry.text}</p>
{/snippet}

{#if editing}
  <NoteEditor {folderPath} {note} {folderTags} onDone={onClose} />
{:else}
  <ContextMenu.Root>
    <ContextMenu.Trigger class="contents">
      <div
        role="button"
        tabindex="0"
        data-note-id={note.id}
        aria-busy={writing}
        class={noteCardClass(
          note.color,
          'cursor-text px-3 py-2 transition-shadow hover:border-edge-strong focus-visible:shadow-focus-ring focus-visible:outline-none',
          note.archived && 'opacity-75',
          highlighted && 'ring-2 ring-accent',
          writing && 'cursor-progress'
        )}
        {onclick}
        onkeydown={(event) => {
          if (event.key === 'Enter' && event.target === event.currentTarget && !writing) {
            event.preventDefault()
            onEdit()
          }
        }}
      >
        <NoteBody
          {folderPath}
          parts={note.parts}
          disabled={writing}
          onToggle={(index) => update({ parts: toggleCheck(note.parts, index) })}
        />
        <div class="mt-1.5 flex items-center gap-1 text-xs">
          {#each note.tags as tag (tag)}
            <button type="button" class="rounded-sm text-muted hover:text-bright" onclick={() => onTag(tag)}
              >#{tag}</button
            >
          {/each}
          <span class="ms-auto flex shrink-0 items-center gap-1.5 text-subtle">
            {#if note.pinned}<Icon icon={PinIcon} size={11} class="text-accent" aria-label="Pinned" />{/if}
            {#if note.closedByAxo}
              <span>closed by axo</span>
            {:else if progress}
              <span>{progress.done}/{progress.total}</span>
            {:else}
              <span title={formatFullDate(note.updatedAt)}>{timeAgo(note.updatedAt)}</span>
            {/if}
          </span>
        </div>
        {#if latest}
          <div
            data-note-comment
            class="mt-2 flex flex-col gap-0.5 rounded-md border border-edge bg-ground/50 px-2 py-1.5 text-xs"
          >
            {@render comment(latest)}
            {#if older.length}
              <button
                type="button"
                class="self-start text-subtle hover:text-bright"
                aria-expanded={historyOpen}
                onclick={() => (historyOpen = !historyOpen)}>History ({older.length})</button
              >
              {#if historyOpen}
                {#each older as entry (entry.id)}
                  <div class="mt-1 border-t border-edge pt-1">{@render comment(entry)}</div>
                {/each}
              {/if}
            {/if}
          </div>
        {/if}
      </div>
    </ContextMenu.Trigger>
    <ContextMenu.Content>
      <ContextMenu.Item onSelect={() => addNoteToChat(folderPath, note.id)}>
        <Icon icon={MessageAdd01Icon} size={14} /><span>Add to chat</span>
      </ContextMenu.Item>
      <ContextMenu.Item disabled={writing} onSelect={() => update({ pinned: !note.pinned })}>
        <Icon icon={note.pinned ? PinOffIcon : PinIcon} size={14} /><span>{note.pinned ? 'Unpin' : 'Pin'}</span>
      </ContextMenu.Item>
      <ContextMenu.Separator />
      <ContextMenu.Group>
        <ContextMenu.GroupHeading>Colour</ContextMenu.GroupHeading>
        <NoteColorSwatches value={note.color} disabled={writing} onPick={(color) => update({ color })} />
      </ContextMenu.Group>
      <ContextMenu.Sub>
        <ContextMenu.SubTrigger disabled={writing}
          ><Icon icon={HashtagIcon} size={14} /><span>Tags</span></ContextMenu.SubTrigger
        >
        <ContextMenu.SubContent>
          {#each folderTags as { tag } (tag)}
            <ContextMenu.CheckboxItem
              checked={note.tags.includes(tag)}
              closeOnSelect={false}
              onCheckedChange={(on) => setTag(tag, on)}>#{tag}</ContextMenu.CheckboxItem
            >
          {/each}
          {#if folderTags.length}<ContextMenu.Separator />{/if}
          <ContextMenu.Item onSelect={() => void newTag()}>
            <Icon icon={PlusIcon} size={14} /><span>New tag…</span>
          </ContextMenu.Item>
        </ContextMenu.SubContent>
      </ContextMenu.Sub>
      <ContextMenu.Separator />
      <ContextMenu.Item onSelect={() => void archiveNote(folderPath, note.id, !note.archived)}>
        <Icon icon={ArchiveIcon} size={14} /><span>{note.archived ? 'Unarchive' : 'Archive'}</span>
      </ContextMenu.Item>
      <ContextMenu.Item destructive disabled={writing} onSelect={() => void remove()}>
        <Icon icon={Delete02Icon} size={14} /><span>Delete</span>
      </ContextMenu.Item>
    </ContextMenu.Content>
  </ContextMenu.Root>
{/if}
