<!--
  @component
  IconPicker — choose a chat's icon from a grid, or type any Hugeicons name.

  @param open - bindable
  @param value - the chat's current icon: a slug, or the generated list of candidates
  @param onPick - the chosen slug; null goes back to the generated icon
-->
<script lang="ts">
  import { Button, IconButton } from '$lib/components/ui/button'
  import * as Dialog from '$lib/components/ui/dialog'
  import { SearchInput } from '$lib/components/ui/input'
  import NamedIcon, { resolveIconKey } from '$lib/icons/NamedIcon.svelte'
  import { MessagesSquareIcon } from '@hugeicons/core-free-icons'
  import { CHAT_ICONS } from './icons'

  let {
    open = $bindable(false),
    value,
    onPick
  }: { open?: boolean; value: string | null; onPick: (icon: string | null) => void } = $props()

  let query = $state('')
  const term = $derived(query.trim().toLowerCase())
  const current = $derived(resolveIconKey(value))
  const shown = $derived.by(() => {
    const matches = CHAT_ICONS.filter((slug) => slug.includes(term))
    // A name outside the set still works when Hugeicons has it.
    return term && !matches.includes(term) && resolveIconKey(term) ? [term, ...matches] : matches
  })

  function close() {
    open = false
    query = ''
  }

  function pick(icon: string | null) {
    close()
    onPick(icon)
  }
</script>

<Dialog.Root
  bind:open
  onOpenChange={(next) => {
    if (!next) query = ''
  }}
>
  <Dialog.Content class="max-w-[420px]" onModalClose={close}>
    <Dialog.Header>
      <Dialog.Title>Chat Icon</Dialog.Title>
    </Dialog.Header>
    <SearchInput
      bind:value={query}
      aria-label="Search icons"
      placeholder="Search or type a Hugeicons name…"
      spellcheck={false}
      autocomplete="off"
      onkeydown={(event) => {
        if (event.key !== 'Enter' || !shown.length) return
        // Closing returns focus to the trigger; an unhandled Enter would press it and reopen.
        event.preventDefault()
        pick(shown[0])
      }}
    />
    <div data-slot="icon-picker-grid" class="mt-2.5 grid max-h-72 grid-cols-10 gap-1 overflow-y-auto">
      {#each shown as slug (slug)}
        <IconButton size="md" tooltip={slug} active={resolveIconKey(slug) === current} onclick={() => pick(slug)}>
          <NamedIcon name={slug} fallback={MessagesSquareIcon} size={16} />
        </IconButton>
      {:else}
        <p class="col-span-full px-1 py-6 text-center text-sm text-muted">No icon with that name.</p>
      {/each}
    </div>
    <Dialog.Footer>
      <Button variant="ghost" onclick={() => pick(null)}>Use Generated</Button>
      <Button variant="ghost" onclick={close}>Cancel</Button>
    </Dialog.Footer>
  </Dialog.Content>
</Dialog.Root>
