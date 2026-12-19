<script lang="ts">
  import { File01Icon, NoteIcon } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import FileIcon from '$lib/icons/FileIcon.svelte'
  import { Button } from '$lib/components/ui/button'
  import { cn } from '$lib/utils/cn'
  import { chipVariants } from '$lib/components/ui/chip'
  import type { ChatPart } from '$lib/types/backend'
  import { backend } from '$lib/api/backend'
  import { platform, type AssetHandle } from '$lib/platform'
  import { diskLocation } from '$lib/features/workbench/document'
  import { hostOf } from '$lib/utils/location'
  import { displayLocation, resolveLaunchPath } from '$lib/features/machines/state.svelte'
  import { resolveFileLocationPath } from '$lib/features/workbench/links/openLink'
  import { imageMime, isImagePart } from './image'
  import { openPart } from './open'
  import { NOTE_SCHEME, noteRef, parseNoteUrl, partLabel, partRef } from './parts'
  import { ensureNotes, getNote, hasNotesList } from '$lib/features/notes/state.svelte'

  let {
    part,
    owner,
    interactive = false,
    expanded = $bindable(false)
  }: {
    part: ChatPart
    owner: { folderPath: string; sessionId: string | null }
    interactive?: boolean
    /** Whether an interactive paste shows its text; bind it to keep the choice past this chip. */
    expanded?: boolean
  } = $props()
  let thumbnail = $state<string | null>(null)
  let imageError = $state(false)
  const note = $derived(noteRef(part))
  const label = $derived(
    note === null
      ? displayLocation(partLabel(part))
      : (getNote(owner.folderPath, note)?.title ?? (hasNotesList(owner.folderPath) ? 'Deleted note' : 'Note'))
  )
  // A note's title is a sentence: cut it short in the text flow; the tooltip keeps all of it.
  const NOTE_LABEL_MAX = 28
  const text = $derived(
    note !== null && label.length > NOTE_LABEL_MAX ? label.slice(0, NOTE_LABEL_MAX).trimEnd() + '…' : label
  )
  // Every part that names a file takes the file tree's icon; a paste keeps the generic one.
  const fileName = $derived(note === null ? partRef(part) : null)
  const lines = $derived(part.type === 'paste' ? part.text.split('\n').length : 0)
  const chipClass = cn(chipVariants(), 'in-data-selected:bg-selection in-data-selected:text-bright')
  const inlineThumbnail = $derived(
    part.type === 'content' && isImagePart(part) ? `data:${imageMime(part)};base64,${part.bytes}` : null
  )
  const savedImage = $derived(part.type === 'saved' && part.image ? part.url : null)
  const shown = $derived(inlineThumbnail ?? thumbnail)

  $effect(() => {
    if (note !== null) void ensureNotes(owner.folderPath)
  })

  $effect(() => {
    const url = savedImage
    const { folderPath, sessionId } = owner
    thumbnail = null
    imageError = false
    // A note's files live in the folder, not a session: they resolve without one.
    const stored = url?.startsWith(NOTE_SCHEME) ? parseNoteUrl(url) : null
    const remote = hostOf(url)
    if (!url || (!sessionId && !stored && !remote)) return
    const controller = new AbortController()
    let handle: AssetHandle | null = null
    void (async () => {
      let path: string
      if (remote) {
        path = await resolveLaunchPath(url)
      } else if (stored) {
        if (stored.name === null) return
        const relative = await backend.notes.resolveAttachment(folderPath, stored.id, stored.name)
        path = `${folderPath.replace(/\/+$/, '')}/${relative}`
      } else {
        const target = await backend.chat.resolveLink(folderPath, sessionId!, url)
        if (target.kind !== 'file') return
        path = await resolveFileLocationPath(target.path, folderPath)
      }
      if (controller.signal.aborted) return
      const location = diskLocation(path)
      const loaded = await platform.assets.load(location.folderPath, location.filePath, controller.signal)
      if (controller.signal.aborted) return loaded.dispose()
      handle = loaded
      thumbnail = loaded.url
    })().catch(() => {
      if (!controller.signal.aborted) imageError = true
    })
    return () => {
      controller.abort()
      handle?.dispose()
    }
  })

  function activate() {
    if (part.type === 'paste') expanded = !expanded
    else openPart(part, owner)
  }
</script>

<!-- Sits in the text flow like one wide character: inline, baseline-aligned, never taller than the
     line, wrapping as a unit. `in-data-selected` lights it up while a text selection covers it. -->
{#snippet content()}
  {#if shown && !imageError}
    <img
      src={shown}
      alt=""
      class="me-1 inline-block size-4 rounded-sm object-cover align-text-bottom"
      onerror={() => (imageError = true)}
    />
  {:else if note !== null}
    <Icon icon={NoteIcon} size={12} class="me-1 inline-block align-middle" />
  {:else if fileName !== null}
    <FileIcon
      filename={fileName}
      folder={part.type === 'file' && part.path.endsWith('/')}
      size={12}
      class="me-1 inline-block align-middle"
    />
  {:else}
    <Icon icon={File01Icon} size={12} class="me-1 inline-block align-middle" />
  {/if}{text}{#if lines}<span class="ms-1 text-subtle">· {lines} lines</span>{/if}
{/snippet}

{#if interactive}
  <Button
    data-slot="part-chip"
    variant="ghost"
    title={label}
    onclick={activate}
    aria-expanded={part.type === 'paste' ? expanded : undefined}
    class={cn(chipClass, 'h-auto gap-0 py-0 font-normal hover:bg-overlay hover:text-bright')}
    >{@render content()}</Button
  >
{:else}
  <span data-slot="part-chip" class={chipClass} title={label}>{@render content()}</span>
{/if}<!-- No whitespace here: it would render as a stray space after the chip.
-->{#if interactive && expanded && part.type === 'paste'}
  <span class="my-1 block rounded border border-edge bg-surface p-2 font-mono text-sm whitespace-pre-wrap"
    >{part.text}</span
  >
{/if}
