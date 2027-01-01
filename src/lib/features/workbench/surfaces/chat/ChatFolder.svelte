<!--
  @component
  ChatFolder — where the chat works, in the composer toolbar. Pressing it puts the chat
  somewhere else: it moves a saved chat and places a draft.

  @param gone - the folder no longer exists
  @param draft - the chat has no messages yet, so the folder is chosen rather than moved to
  @param onPick - opens the destination picker against the button; omit when the chat cannot be placed
  @param ref - the button, for opening the picker against it from a shortcut
-->
<script lang="ts">
  import { Button } from '$lib/components/ui/button'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import { chatShortcut } from '$lib/features/chat/keymap/bindings.svelte'
  import { shortLocation } from '$lib/features/machines/state.svelte'
  import { getActivePolarity } from '$lib/features/theme/state.svelte'
  import { cn } from '$lib/utils/cn'
  import { splitLocation } from '$lib/utils/location'
  import { getPathColor } from '$lib/utils/pathColor'

  let {
    folderPath,
    gone = false,
    draft = false,
    onPick,
    ref = $bindable(null)
  }: {
    folderPath: string
    gone?: boolean
    draft?: boolean
    onPick?: (anchor: HTMLElement) => void
    ref?: HTMLElement | null
  } = $props()

  const place = $derived(shortLocation(folderPath))
  const fullPath = $derived(splitLocation(folderPath).path)
  const shortcut = $derived(chatShortcut('moveChat'))
  const label = $derived(`${draft ? 'Choose Folder' : 'Move Chat'}${shortcut ? ` (${shortcut})` : ''}`)
</script>

<Tooltip.Root>
  <Tooltip.Trigger disabled={!onPick}>
    {#snippet child({ props })}
      <Button
        {...props}
        data-slot="chat-folder"
        variant="ghost"
        size="sm"
        aria-label={`${label}: ${fullPath}`}
        disabled={!onPick}
        class={cn('max-w-64 min-w-0 shrink gap-1.5 px-2 font-mono max-md:max-w-28', gone && 'text-danger')}
        onclick={(event) => onPick?.(event.currentTarget)}
        {@attach (node: HTMLElement) => {
          ref = node
          return () => (ref = null)
        }}
      >
        <!-- The leading path gives way first, so the folder's own name stays readable. -->
        <span class={cn('flex min-w-0', gone && 'line-through')}>
          <span class={cn('min-w-0 truncate max-md:hidden', !gone && 'text-subtle')}>{place.prefix}</span>
          <span
            class="max-w-full shrink-0 truncate"
            style:color={gone ? undefined : getPathColor(folderPath, getActivePolarity())}>{place.name}</span
          >
        </span>
      </Button>
    {/snippet}
  </Tooltip.Trigger>
  <Tooltip.Content side="top">
    {gone ? 'This folder is gone. Move the chat to keep working.' : label}
  </Tooltip.Content>
</Tooltip.Root>
