<!--
  @component
  ChatHeader — what the chat is, above the transcript. The icon and title are editable in place.

  @param placeholder - shown muted while the chat has no title of its own
  @param locked - title and icon cannot change (a draft, a read-only or disconnected chat)
-->
<script lang="ts">
  import { IconButton } from '$lib/components/ui/button'
  import { reportFailure, type ChatController } from '$lib/features/chat/controller.svelte'
  import { IconPicker } from '$lib/features/chat/elements/icon-picker'
  import { TitleField } from '$lib/features/chat/elements/title-field'
  import NamedIcon from '$lib/icons/NamedIcon.svelte'
  import { MessagesSquareIcon } from '@hugeicons/core-free-icons'

  let {
    controller,
    placeholder,
    locked
  }: {
    controller: ChatController
    placeholder: string
    locked: boolean
  } = $props()

  const live = $derived(controller.state?.live)
  let pickingIcon = $state(false)
</script>

<header data-slot="chat-header" class="flex h-10 min-w-0 items-center gap-2">
  <IconButton
    size="md"
    tooltip="Change Icon"
    tooltipDisabled={locked}
    disabled={locked}
    class="shrink-0 disabled:opacity-100"
    onclick={() => (pickingIcon = true)}
  >
    <NamedIcon name={live?.icon} fallback={MessagesSquareIcon} size={14} class="text-accent" />
  </IconButton>
  <TitleField
    size="base"
    title={live?.title ?? null}
    {placeholder}
    {locked}
    onCommit={(title) => reportFailure(controller.setTitle(title))}
  />
</header>
{#if !locked}
  <IconPicker
    bind:open={pickingIcon}
    value={live?.icon ?? null}
    onPick={(icon) => reportFailure(controller.setIcon(icon))}
  />
{/if}
