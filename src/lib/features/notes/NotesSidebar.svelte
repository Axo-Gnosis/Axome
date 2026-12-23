<!--
  @component
  NotesSidebar. The folder's notes: search (text or `#tag`), tag chips with their open-note counts,
  open notes (pinned first, then newest edit), and a collapsed Archived section. At most one card
  edits at a time. A `note://` link reveals its card here.
-->

<script lang="ts">
  import { onDestroy, tick, untrack } from 'svelte'
  import SidebarPanel from '$lib/components/layout/SidebarPanel.svelte'
  import { InfoTooltip } from '$lib/components/ui/tooltip'
  import * as ContextMenu from '$lib/components/ui/context-menu'
  import { SearchInput } from '$lib/components/ui/input'
  import { ToggleChip } from '$lib/components/ui/toggle-chip'
  import * as Alert from '$lib/components/ui/alert'
  import * as Resizable from '$lib/components/ui/resizable'
  import { DisclosureChevron } from '$lib/components/ui/disclosure-chevron'
  import { Button } from '$lib/components/ui/button'
  import { cn } from '$lib/utils/cn'
  import { Delete02Icon, Edit02Icon, PlusIcon, Search01Icon } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import { ChatKeys, setChatKeys } from '$lib/features/chat/keymap/router.svelte'
  import { promptAsync } from '$lib/features/confirm/service.svelte'
  import { hasToken, toggleToken } from '$lib/utils/queryTokens'
  import type { Note } from '$lib/types/backend'
  import {
    ensureNotes,
    getNote,
    getNotes,
    getNotesError,
    isNotesPreview,
    refreshNotesForFolder,
    removeTag,
    renameTag,
    searchNotes,
    tagCounts
  } from './state.svelte'
  import { consumeNotesCommand, getNotesCommand, startNewNote, type NotesCommand } from './navigation.svelte'
  import NoteCard from './NoteCard.svelte'
  import NoteEditor from './NoteEditor.svelte'
  import { noteCardClass } from './visual'
  import { getCommandShortcut } from '$lib/features/command-palette/shortcuts/registry.svelte'
  import { formatShortcut } from '$lib/features/command-palette/shortcuts/spec'

  // Mounted once per folder (the workbench keys it), so all state here is this folder's.
  let { folderPath }: { folderPath: string } = $props()

  // Card editors are chat composers, which need the chat key router.
  const keys = setChatKeys(new ChatKeys())

  let search = $state('')
  // Archived notes sit in a pane under the list, folded to its header until opened.
  let archivedCollapsed = $state(true)
  let highlighted = $state<{ id: string; sequence: number } | null>(null)
  let root: HTMLDivElement
  let list: HTMLDivElement
  let mounted = true
  onDestroy(() => (mounted = false))

  $effect(() => {
    const folder = folderPath
    untrack(() => void ensureNotes(folder))
  })

  const error = $derived(getNotesError(folderPath))
  const preview = $derived(isNotesPreview(folderPath))
  const newNoteShortcut = $derived(formatShortcut(getCommandShortcut('new-note')))
  const tags = $derived(tagCounts(getNotes(folderPath)))
  const matches = $derived(searchNotes(folderPath, search))
  const byRecency = (a: Note, b: Note) => b.updatedAt.localeCompare(a.updatedAt)
  const open = $derived(
    matches.filter((note) => !note.archived).toSorted((a, b) => Number(b.pinned) - Number(a.pinned) || byRecency(a, b))
  )
  const archived = $derived(matches.filter((note) => note.archived).toSorted(byRecency))
  // Kept by the whole folder, not the search, so typing never adds or removes the pane.
  const hasArchived = $derived(getNotes(folderPath).some((note) => note.archived))

  // The one open editor: a card (`id`) or the capture card (`id: null`). Each opening is a new
  // instance, so a late end of an earlier one never closes a newer one.
  let editor = $state<{ id: string | null; instance: number } | null>(null)
  let instances = 0
  let captureEditor = $state<NoteEditor>()
  const capturing = $derived(editor?.id === null)

  function edit(id: string | null) {
    editor = { id, instance: ++instances }
  }

  function ender(instance: number | undefined): () => void {
    return () => {
      if (editor?.instance === instance) editor = null
    }
  }

  // Commands from anywhere (the New Note command, `note://` links): each handled once, by the
  // latest; deferred work of an older one stops.
  let handled = 0
  const live = (command: NotesCommand) => mounted && handled === command.sequence
  const command = $derived(getNotesCommand(folderPath))
  $effect(() => {
    const target = command
    if (!target) return
    untrack(() => {
      consumeNotesCommand(folderPath, target)
      handled = target.sequence
      if (target.kind === 'capture') void capture(target)
      else void reveal(target)
    })
  })

  // Opening capture ends any card edit (that card saves as it goes); a repeat refocuses the draft.
  async function capture(target: NotesCommand) {
    if (!capturing) edit(null)
    await tick()
    if (!live(target)) return
    list?.scrollTo({ top: 0 })
    captureEditor?.focus()
  }

  // Clear the search, open the section holding the note, scroll to it and ring it briefly. Leaves
  // any open editor, capture included, as it is.
  async function reveal(target: NotesCommand & { kind: 'reveal' }) {
    search = ''
    highlighted = target
    const found = (await ensureNotes(folderPath)) && live(target) ? getNote(folderPath, target.id) : null
    if (found?.archived) archivedCollapsed = false
    await tick()
    if (found && live(target)) {
      root?.querySelector(`[data-note-id="${CSS.escape(target.id)}"]`)?.scrollIntoView({ block: 'nearest' })
    }
    setTimeout(
      () => {
        if (highlighted?.sequence === target.sequence) highlighted = null
      },
      found ? 1500 : 0
    )
  }

  async function rename(tag: string) {
    const to = (await promptAsync({ title: `Rename #${tag}`, value: tag, confirmLabel: 'Rename' }))
      ?.trim()
      .replace(/^#+/, '')
      .toLowerCase()
    if (to && to !== tag) await renameTag(folderPath, tag, to)
  }
</script>

{#snippet card(note: Note)}
  <NoteCard
    {folderPath}
    {note}
    folderTags={tags}
    editing={editor?.id === note.id}
    highlighted={highlighted?.id === note.id}
    onEdit={() => edit(note.id)}
    onClose={ender(editor?.instance)}
    onTag={(tag) => (search = toggleToken(search, '#' + tag))}
  />
{/snippet}

<SidebarPanel title="Notes">
  {#snippet headerActions()}
    <InfoTooltip ariaLabel="About notes" contentClass="w-72">
      <div class="space-y-2">
        <p class="font-medium text-bright">Notes are for the little things</p>
        <p>
          A bug you spotted, a step before release, an idea for later. Jot it here instead of holding it in your head or
          breaking your flow. Notes stay with this folder.
        </p>
        <p>
          When you're ready, hand one to Axo: right-click it and pick <span class="text-bright">Add to chat</span>, or
          type <span class="font-mono text-bright">#</span> in a chat. Axo reads the note, gets to work, and leaves a comment
          on it, closing it once it's done.
        </p>
        <p class="text-muted">
          Tags and checklists keep things sorted.{#if newNoteShortcut}
            <span class="font-mono">{newNoteShortcut}</span> starts a note from anywhere.{/if}
        </p>
      </div>
    </InfoTooltip>
  {/snippet}
  <div bind:this={root} class="flex h-full flex-col" inert={preview} {@attach keys.listen}>
    <div class="flex flex-col gap-2 border-b border-edge p-2">
      <SearchInput bind:value={search} placeholder="Search notes or #tags" aria-label="Search notes" />
      {#if tags.length}
        <div class="flex flex-wrap gap-1">
          {#each tags as { tag, count } (tag)}
            <ContextMenu.Root>
              <ContextMenu.Trigger class="contents">
                <ToggleChip
                  pressed={hasToken(search, '#' + tag)}
                  onclick={() => (search = toggleToken(search, '#' + tag))}
                >
                  #{tag}<span class="ms-1 opacity-70">{count}</span>
                </ToggleChip>
              </ContextMenu.Trigger>
              <ContextMenu.Content>
                <ContextMenu.Item onSelect={() => (search = '#' + tag)}>
                  <Icon icon={Search01Icon} size={14} /><span>Show only #{tag}</span>
                </ContextMenu.Item>
                <ContextMenu.Item onSelect={() => void rename(tag)}>
                  <Icon icon={Edit02Icon} size={14} /><span>Rename…</span>
                </ContextMenu.Item>
                <ContextMenu.Separator />
                <ContextMenu.Item destructive onSelect={() => void removeTag(folderPath, tag)}>
                  <Icon icon={Delete02Icon} size={14} /><span>Remove from all notes</span>
                </ContextMenu.Item>
              </ContextMenu.Content>
            </ContextMenu.Root>
          {/each}
        </div>
      {/if}
    </div>
    <Resizable.PaneGroup direction="vertical" class="min-h-0 flex-1">
      <Resizable.Pane id="notes-open" order={1} defaultSize={70} minSize={20}>
        <div bind:this={list} class="flex h-full flex-col gap-2 overflow-y-auto p-2">
          {#if error}
            <Alert.Root variant="danger">
              <Alert.Description>{error}</Alert.Description>
              <Button size="xs" class="mt-1 self-start" onclick={() => void refreshNotesForFolder(folderPath)}
                >Reload</Button
              >
            </Alert.Root>
          {/if}
          {#if capturing}
            <NoteEditor
              bind:this={captureEditor}
              {folderPath}
              note={null}
              folderTags={tags}
              onDone={ender(editor?.instance)}
            />
          {:else}
            <button
              type="button"
              class={noteCardClass(
                null,
                'flex items-center gap-2 border-dashed bg-transparent px-3 py-2 text-left text-sm text-subtle transition-colors hover:border-edge-strong hover:text-muted focus-visible:shadow-focus-ring focus-visible:outline-none'
              )}
              onclick={() => startNewNote(folderPath)}
            >
              <Icon icon={PlusIcon} size={12} />Jot a note…
            </button>
          {/if}
          {#each open as note (note.id)}
            {@render card(note)}
          {:else}
            {#if search.trim()}
              <p class="px-1 py-4 text-center text-sm text-subtle">No open notes match.</p>
            {/if}
          {/each}
        </div>
      </Resizable.Pane>
      {#if hasArchived}
        <Resizable.Handle />
        <Resizable.Pane
          id="notes-archived"
          order={2}
          defaultSize={30}
          minSize={15}
          collapsible
          bind:collapsed={archivedCollapsed}
        >
          {#snippet header({ collapsed, toggle })}
            <button
              type="button"
              class={cn(
                'flex h-8 shrink-0 items-center gap-1.5 bg-ground px-2.5 text-xs font-semibold tracking-wide text-muted uppercase hover:text-bright focus-visible:shadow-focus-ring focus-visible:outline-none',
                !collapsed && 'border-b border-edge'
              )}
              aria-expanded={!collapsed}
              onclick={toggle}
            >
              <DisclosureChevron open={!collapsed} size={11} />Archived<span class="font-normal text-subtle"
                >{archived.length}</span
              >
            </button>
          {/snippet}
          <div class="flex h-full flex-col gap-2 overflow-y-auto p-2">
            {#each archived as note (note.id)}
              {@render card(note)}
            {:else}
              <p class="px-1 py-4 text-center text-sm text-subtle">No archived notes match.</p>
            {/each}
          </div>
        </Resizable.Pane>
      {/if}
    </Resizable.PaneGroup>
  </div>
</SidebarPanel>
