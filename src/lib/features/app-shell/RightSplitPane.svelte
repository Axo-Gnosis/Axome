<!--
  @component
  RightSplitPane — per-project split for files, diffs, terminals, and agent side chats.
-->

<script lang="ts">
  import { IconButton } from '$lib/components/ui/button'
  import { TabButton, TabStrip } from '$lib/components/ui/tab-strip'
  import { openMobileSidebar } from '$lib/features/app-shell/leftSidebar.svelte'
  import { getCommandShortcut } from '$lib/features/command-palette/shortcuts/registry.svelte'
  import { formatShortcut } from '$lib/features/command-palette/shortcuts/spec'
  import { displayLocation } from '$lib/features/machines/state.svelte'
  import {
    getActiveRightTab,
    getEffectivePaneLayout,
    getRightTabs,
    promoteRightTab,
    setActiveRightTab,
    toggleTabsExpanded
  } from '$lib/features/workbench/rightPane.svelte'
  import { closeRightTabWithChecks } from '$lib/features/workbench/actions.svelte'
  import { isChatScopedTab, type RightTab } from '$lib/features/workbench/model'
  import { textTargetName } from '$lib/features/workbench/document'
  import TextSurface from '$lib/features/workbench/surfaces/text/TextSurface.svelte'
  import DiffSurface from '$lib/features/workbench/surfaces/diff/DiffSurface.svelte'
  import TerminalSurface from '$lib/features/workbench/surfaces/terminal/TerminalSurface.svelte'
  import AgentChatSurface from '$lib/features/workbench/surfaces/chat/AgentChatSurface.svelte'
  import BrowserSurface from '$lib/features/workbench/surfaces/browser/BrowserSurface.svelte'
  import { getBrowserTabTitle } from '$lib/features/workbench/surfaces/browser/service.svelte'
  import { getDiffTabTitle } from '$lib/features/workbench/surfaces/diff/service.svelte'
  import { getTextTabTitle } from '$lib/features/workbench/surfaces/text/buffers.svelte'
  import FileIcon from '$lib/icons/FileIcon.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import { cn } from '$lib/utils/cn'
  import { isMobile } from '$lib/utils/viewport.svelte'
  import {
    FileDiffIcon,
    Globe02Icon,
    Menu01Icon,
    MessagesSquareIcon,
    SquareChevronLeftIcon,
    SquareChevronRightIcon,
    TerminalIcon
  } from '@hugeicons/core-free-icons'

  let { folderPath = null, chatOnly = false }: { folderPath?: string | null; chatOnly?: boolean } = $props()

  const mobile = $derived(isMobile())
  const allTabs = $derived(getRightTabs(folderPath))
  let tabs = $derived(chatOnly ? allTabs.filter(isChatScopedTab) : allTabs)
  const rawActiveTab = $derived(getActiveRightTab(folderPath))
  let activeTab = $derived(
    chatOnly ? (rawActiveTab && isChatScopedTab(rawActiveTab) ? rawActiveTab : (tabs[0] ?? null)) : rawActiveTab
  )
  let tabsExpanded = $derived(getEffectivePaneLayout(folderPath) === 'tabs')
  const expandTabsShortcut = $derived(formatShortcut(getCommandShortcut('toggle-expand-tabs')))

  function tabTitle(tab: RightTab): string {
    switch (tab.kind) {
      case 'text':
        return getTextTabTitle(tab)
      case 'diff':
        return getDiffTabTitle(tab)
      case 'terminal':
        return tab.label
      case 'agentChat':
        return tab.label
      case 'browser':
        return getBrowserTabTitle(tab)
    }
  }
</script>

<div data-slot="right-split-pane" class="flex min-h-0 min-w-0 flex-1 flex-col bg-ground">
  <!-- Per-project right-pane tab bar -->
  <div class="flex h-9 shrink-0 items-stretch border-b border-edge bg-surface select-none">
    {#if mobile}
      <div class="flex w-9 shrink-0 items-center justify-center border-r border-edge">
        <IconButton size="md" tooltip="Projects and chats" onclick={openMobileSidebar}>
          <Icon icon={Menu01Icon} size={16} />
        </IconButton>
      </div>
    {/if}
    <div class="flex w-9 shrink-0 items-center justify-center border-r border-edge">
      <IconButton
        size="md"
        tooltip={tabsExpanded ? 'Show chat' : 'Expand tabs'}
        shortcut={expandTabsShortcut}
        onclick={() => toggleTabsExpanded(folderPath)}
      >
        <Icon icon={tabsExpanded ? SquareChevronRightIcon : SquareChevronLeftIcon} size={15} />
      </IconButton>
    </div>
    <TabStrip ariaLabel="Open files, diffs, terminals and agent chats" class="gap-0">
      {#each tabs as tab (tab.id)}
        {@const title = tabTitle(tab)}
        <TabButton
          active={activeTab?.id === tab.id}
          data-tab-id={tab.id}
          title={tab.kind === 'text' && tab.target.kind === 'disk'
            ? displayLocation(tab.target.path)
            : tab.kind === 'browser' && tab.url
              ? `${displayLocation(tab.folderPath)} — ${tab.url}`
              : `${displayLocation(tab.folderPath)} — ${title}`}
          onclick={() => setActiveRightTab(tab.id)}
          ondblclick={() => {
            if (tab.temporary) promoteRightTab(tab.id)
          }}
          onauxclick={(e) => {
            if (e.button === 1) {
              e.preventDefault()
              void closeRightTabWithChecks(tab.id)
            }
          }}
          onClose={() => void closeRightTabWithChecks(tab.id)}
        >
          {#snippet leading()}
            {#if tab.kind === 'diff'}
              <Icon icon={FileDiffIcon} size={13} class="shrink-0 text-accent" />
            {:else if tab.kind === 'terminal'}
              <Icon icon={TerminalIcon} size={13} class="shrink-0 text-muted" />
            {:else if tab.kind === 'agentChat'}
              <Icon icon={MessagesSquareIcon} size={13} class="shrink-0 text-accent" />
            {:else if tab.kind === 'browser'}
              <Icon icon={Globe02Icon} size={13} class="shrink-0 text-accent" />
            {:else}
              <FileIcon filename={textTargetName(tab.target)} size={13} />
            {/if}
          {/snippet}
          <span
            class={cn(
              'max-w-[140px] overflow-hidden [mask-image:linear-gradient(to_right,black_118px,transparent_140px)] whitespace-nowrap',
              tab.temporary && 'italic'
            )}
          >
            {title}
          </span>
        </TabButton>
      {/each}
    </TabStrip>
  </div>

  <div class="relative flex min-h-0 flex-1 flex-col overflow-hidden">
    {#if activeTab?.kind === 'text'}
      <TextSurface tab={activeTab} />
    {:else if activeTab?.kind === 'diff'}
      <DiffSurface tab={activeTab} folderPath={activeTab.folderPath} />
    {:else if activeTab?.kind === 'terminal'}
      {#key activeTab}
        <TerminalSurface tab={activeTab} />
      {/key}
    {:else if activeTab?.kind === 'agentChat'}
      {#key activeTab.id}
        <AgentChatSurface tab={activeTab} />
      {/key}
    {:else if activeTab?.kind === 'browser'}
      {#key activeTab.id}
        <BrowserSurface tab={activeTab} />
      {/key}
    {/if}
  </div>
</div>
