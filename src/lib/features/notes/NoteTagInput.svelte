<!--
  @component
  NoteTagInput. Types a tag for a note: suggests tags already in use (most used first, filtered by
  what is typed) plus a "new" row for an unseen name. Enter adds; a leading `#` is ignored.
-->

<script lang="ts">
  import { Input } from '$lib/components/ui/input'
  import { cn } from '$lib/utils/cn'

  let {
    tags,
    used,
    onAdd,
    onClose
  }: {
    /** Tags the note already has; not offered again. */
    tags: string[]
    used: { tag: string; count: number }[]
    onAdd: (tag: string) => void
    onClose: () => void
  } = $props()

  let value = $state('')
  let active = $state(0)
  const typed = $derived(value.trim().replace(/^#+/, '').toLowerCase())
  const rows = $derived.by(() => {
    const offered = used.filter(({ tag }) => !tags.includes(tag) && tag.includes(typed))
    const fresh = typed && !used.some(({ tag }) => tag === typed) && !tags.includes(typed)
    return [...(fresh ? [{ tag: typed, count: null }] : []), ...offered]
  })

  function add(tag: string) {
    if (tag) onAdd(tag)
    value = ''
    active = 0
  }

  function onkeydown(event: KeyboardEvent) {
    if (event.key === 'Enter') add(rows[active]?.tag ?? typed)
    else if (event.key === 'ArrowDown' && rows.length) active = (active + 1) % rows.length
    else if (event.key === 'ArrowUp' && rows.length) active = (active - 1 + rows.length) % rows.length
    else if (event.key === 'Escape' || (event.key === 'Backspace' && !value)) onClose()
    else return
    event.preventDefault()
    event.stopPropagation()
  }
</script>

<span class="relative inline-block">
  <Input
    bind:value
    {onkeydown}
    oninput={() => (active = 0)}
    onblur={onClose}
    placeholder="#tag"
    aria-label="Add tag"
    class="h-6 w-24 rounded-md px-1.5 py-0 text-xs"
    {@attach (input: HTMLInputElement) => input.focus()}
  />
  {#if rows.length}
    <div
      role="listbox"
      aria-label="Tags"
      class="absolute top-full left-0 z-20 mt-1 min-w-40 rounded-lg border border-edge bg-raised py-1 shadow-popover"
    >
      {#each rows as row, index (row.tag)}
        <div
          role="option"
          tabindex="-1"
          aria-selected={index === active}
          class={cn(
            'flex cursor-pointer items-center gap-2 px-2 py-1 text-xs text-fg',
            index === active && 'bg-overlay text-bright'
          )}
          onpointerdown={(event) => {
            event.preventDefault()
            add(row.tag)
          }}
          onpointerenter={() => (active = index)}
        >
          <span class="min-w-0 flex-1 truncate">#{row.tag}</span>
          <span class="text-subtle">{row.count ?? 'new'}</span>
        </div>
      {/each}
    </div>
  {/if}
</span>
