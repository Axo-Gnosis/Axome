<script lang="ts">
  import { File01Icon, Layers01Icon, NoteIcon } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'
  import FileIcon from '$lib/icons/FileIcon.svelte'
  import { Button } from '$lib/components/ui/button'
  import { cn } from '$lib/utils/cn'
  import { chipVariants } from '$lib/components/ui/chip'
  import type { ChatPart } from '$lib/types/backend'
  import type { AssetHandle } from '$lib/platform'
  import { displayLocation } from '$lib/features/machines/state.svelte'
  import { loadPartAsset } from '$lib/features/workbench/links/sessionAsset'
  import { imageMime, isImagePart } from './image'
  import { openPart } from './open'
  import { artifactRef, noteRef, partLabel, partRef } from './parts'
  import { ensureNotes, getNote, hasNotesList } from '$lib/features/notes/state.svelte'
  import { ensureRemoteShares, findSharedArtifact } from '$lib/features/sharing/state.svelte'
  import { hostOf } from '$lib/utils/location'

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
  const machineHost = $derived(hostOf(owner.folderPath))
  const note = $derived(noteRef(part))
  const artifact = $derived(artifactRef(part))
  const label = $derived(
    note !== null
      ? (getNote(owner.folderPath, note)?.title ?? (hasNotesList(owner.folderPath) ? 'Deleted note' : 'Note'))
      : artifact !== null
        ? (findSharedArtifact(artifact, undefined, machineHost)?.title ?? artifact)
        : displayLocation(partLabel(part))
  )
  // A note's or artifact's title is a sentence: cut it short in the text flow; the tooltip keeps all of it.
  const CHIP_LABEL_MAX = 28
  const text = $derived(
    (note !== null || artifact !== null) && label.length > CHIP_LABEL_MAX
      ? label.slice(0, CHIP_LABEL_MAX).trimEnd() + '…'
      : label
  )
  // Every part that names a file takes the file tree's icon; a paste keeps the generic one.
  const fileName = $derived(note === null && artifact === null ? partRef(part) : null)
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
    if (artifact !== null && machineHost !== null) ensureRemoteShares(machineHost)
  })

  $effect(() => {
    const url = savedImage
    const { folderPath, sessionId } = owner
    thumbnail = null
    imageError = false
    if (!url) return
    const controller = new AbortController()
    let handle: AssetHandle | null = null
    void (async () => {
      const loaded = await loadPartAsset(folderPath, sessionId, url, controller.signal)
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
  {:else if artifact !== null}
    <Icon icon={Layers01Icon} size={12} class="me-1 inline-block align-middle" />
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
    class={cn(chipClass, 'h-auto gap-0 py-0 font-normal hover:bg-fg/15 hover:text-bright')}>{@render content()}</Button
  >
{:else}
  <span data-slot="part-chip" class={chipClass} title={label}>{@render content()}</span>
{/if}<!-- No whitespace here: it would render as a stray space after the chip.
-->{#if interactive && expanded && part.type === 'paste'}
  <span class="my-1 block rounded border border-edge bg-surface p-2 font-mono text-sm whitespace-pre-wrap"
    >{part.text}</span
  >
{/if}
