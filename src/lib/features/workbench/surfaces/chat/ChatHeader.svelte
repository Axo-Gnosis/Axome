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
  import { openMobileSidebar } from '$lib/features/app-shell/leftSidebar.svelte'
  import { toggleCommandPalette } from '$lib/features/command-palette/state.svelte'
  import { getCommandShortcut } from '$lib/features/command-palette/shortcuts/registry.svelte'
  import { formatShortcut } from '$lib/features/command-palette/shortcuts/spec'
  import { isChatScopedTab } from '$lib/features/workbench/model'
  import { getEffectivePaneLayout, getRightTabs, toggleChatExpanded } from '$lib/features/workbench/rightPane.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import NamedIcon from '$lib/icons/NamedIcon.svelte'
  import { isMobile } from '$lib/utils/viewport.svelte'
  import {
    Menu01Icon,
    MessagesSquareIcon,
    Search01Icon,
    SquareChevronLeftIcon,
    SquareChevronRightIcon
  } from '@hugeicons/core-free-icons'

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
  const hasTabs = $derived.by(() => {
    const tabs = getRightTabs(controller.folderPath)
    return controller.blocked?.kind === 'folderMissing' ? tabs.some(isChatScopedTab) : tabs.length > 0
  })
  const mobile = $derived(isMobile())
  const splitOpen = $derived(getEffectivePaneLayout(controller.folderPath) === 'split')
  const expandChatShortcut = $derived(formatShortcut(getCommandShortcut('toggle-expand-chat')))
  let pickingIcon = $state(false)
</script>

<header data-slot="chat-header" class="flex h-9 min-w-0 items-center gap-2 max-md:gap-1">
  {#if mobile}
    <IconButton size="md" tooltip="Projects and chats" class="shrink-0" onclick={openMobileSidebar}>
      <Icon icon={Menu01Icon} size={16} />
    </IconButton>
  {/if}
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
  {#if hasTabs}
    <IconButton
      size="md"
      tooltip={splitOpen ? 'Expand chat' : 'Show tabs'}
      shortcut={expandChatShortcut}
      class="shrink-0"
      onclick={() => toggleChatExpanded(controller.folderPath)}
    >
      <Icon icon={splitOpen ? SquareChevronRightIcon : SquareChevronLeftIcon} size={15} />
    </IconButton>
  {/if}
  {#if mobile}
    <IconButton size="md" tooltip="Command palette" class="shrink-0" onclick={toggleCommandPalette}>
      <Icon icon={Search01Icon} size={15} />
    </IconButton>
  {/if}
</header>
{#if !locked}
  <IconPicker
    bind:open={pickingIcon}
    value={live?.icon ?? null}
    onPick={(icon) => reportFailure(controller.setIcon(icon))}
  />
{/if}
