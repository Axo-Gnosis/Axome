<!--
  @component
  WorkbenchView — layout shell:
  [LeftSidebar] | [ChatSurface] | [RightSplitPane] | [UnifiedRightRail] | [Active Right Panel]
  ChatSurface can be hidden while tabs are open so RightSplitPane takes the full width.
-->

<script lang="ts">
  import { onMount, untrack } from 'svelte'
  import { activateNixFolder } from '$lib/features/settings/state/nix.svelte'
  import { disposeOsDrop, initOsDrop } from '$lib/features/dnd/os-drop'
  import { platform } from '$lib/platform'
  import { activateSidebar } from '$lib/features/folders/sidebar'
  import { Button } from '$lib/components/ui/button'
  import ChatBackground from '$lib/features/backgrounds/ChatBackground.svelte'
  import type { ChatBackgroundState } from '$lib/features/backgrounds/sandbox'
  import ChatSurface from '$lib/features/workbench/surfaces/chat/ChatSurface.svelte'
  import TerminalPreview from '$lib/features/workbench/surfaces/terminal/TerminalPreview.svelte'
  import { getTerminalPreview } from '$lib/features/workbench/surfaces/terminal/preview.svelte'
  import LeftSidebar from '$lib/features/app-shell/sidebar/LeftSidebar.svelte'
  import UnifiedRightRail from '$lib/features/app-shell/sidebar/UnifiedRightRail.svelte'
  import RightSplitPane from '$lib/features/app-shell/RightSplitPane.svelte'
  import { useChatClock } from '$lib/features/chat/clock.svelte'
  import GitSidebar from '$lib/features/git/GitSidebar.svelte'
  import FilesSidebar from '$lib/features/files/FilesSidebar.svelte'
  import NotesSidebar from '$lib/features/notes/NotesSidebar.svelte'
  import ChatPanel from '$lib/features/chat/sidebar/ChatPanel.svelte'
  import { useFolderMemoryBank } from '$lib/features/chat/sidebar/memoryBank.svelte'
  import { ResizeDivider } from '$lib/components/ui/resize-divider'
  import {
    getRightPanelView,
    getRightPanelWidth,
    isRightPanelOpen,
    setRightPanelWidth
  } from '$lib/features/app-shell/rightPanel.svelte'
  import { toChatPanelView } from '$lib/features/app-shell/sidebar/panelViews'
  import { cn } from '$lib/utils/cn'
  import { getSelectedItem } from '$lib/features/workbench/openItems.svelte'
  import { getSelectedChatEntry, newChat } from '$lib/features/workbench/state.svelte'
  import { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'
  import { isChatScopedTab } from '$lib/features/workbench/model'
  import { getPaneLayout, getRightTabs } from '$lib/features/workbench/rightPane.svelte'

  let focusedFolderPath = $derived(getActiveFolderPath())
  let selectedItem = $derived(getSelectedItem())
  const chatEntry = $derived(getSelectedChatEntry())
  // Folder-scoped panels need a live folder; chat-scoped panels and tabs remain usable when the folder is gone.
  let surfaceFolderPath = $derived(
    selectedItem && chatEntry?.controller.blocked?.kind !== 'folderMissing' ? selectedItem.folderPath : null
  )
  let paneFolderPath = $derived(surfaceFolderPath ?? selectedItem?.folderPath ?? null)
  let showRightRail = $derived(chatEntry !== null || surfaceFolderPath !== null)
  let paneLayout = $derived.by(() => {
    if (surfaceFolderPath) return getPaneLayout(surfaceFolderPath)
    if (selectedItem && getRightTabs(selectedItem.folderPath).some(isChatScopedTab)) {
      return getPaneLayout(selectedItem.folderPath)
    }
    return 'chat'
  })
  let showSplitPane = $derived(paneLayout !== 'chat')
  let chatHidden = $derived(paneLayout === 'tabs')
  const visibleChatEntry = $derived(chatHidden ? null : chatEntry)

  let rightPanelWidth = $derived(getRightPanelWidth())
  let rightPanelOpen = $derived(isRightPanelOpen())
  let rightPanelView = $derived(getRightPanelView())
  const preview = $derived(getTerminalPreview())
  const chatNow = useChatClock(() => chatEntry?.controller.state ?? null)
  const memoryBank = useFolderMemoryBank(() => chatEntry?.controller.folderPath ?? null)

  const chatPanelView = $derived(toChatPanelView(rightPanelView))
  const activeChatPanelView = $derived(rightPanelOpen && visibleChatEntry ? chatPanelView : null)
  const activeProjectPanelFolder = $derived(rightPanelOpen && !chatPanelView ? surfaceFolderPath : null)
  let hasRightPanel = $derived(activeProjectPanelFolder !== null || activeChatPanelView !== null)

  let rightPanelEl = $state<HTMLDivElement | null>(null)
  let rightPanelAnchor = 0
  let resizingRightPanel = $state(false)

  // Split ratio (percentage of workspace allocated to RightSplitPane).
  let customSplitRatio = $state<number | null>(null)
  let workspaceEl = $state<HTMLDivElement | null>(null)
  let splitStartWidth = 0
  let splitStartX = 0
  let splitWorkspaceWidth = 1

  let effectiveRightRatio = $derived(customSplitRatio ?? 52)
  let chatBackground = $state.raw<ChatBackgroundState | null>(null)
  let chatPaneEl = $state<HTMLDivElement | null>(null)

  $effect.pre(() => {
    const path = focusedFolderPath
    if (path) return untrack(() => activateSidebar(path))
  })

  $effect(() => {
    const path = focusedFolderPath
    if (path) untrack(() => void activateNixFolder(path))
  })

  onMount(() => {
    const native = platform.native
    if (!native) return
    void initOsDrop()
    return disposeOsDrop
  })
</script>

<div class="flex min-h-0 flex-1 overflow-hidden bg-ground">
  <LeftSidebar />

  <!-- Main workspace: chat with optional split, or tabs at full width when chat is hidden -->
  <div bind:this={workspaceEl} class="flex min-h-0 min-w-0 flex-1 overflow-hidden">
    {#if !chatHidden}
      <!-- isolate scopes ChatBackground's negative z-index so it paints above bg-ground but under ChatSurface,
           while staying mounted across chat switches so iframes and WebGL canvases don't reload. -->
      <div
        bind:this={chatPaneEl}
        class="relative isolate flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-ground"
        role="region"
        aria-label="Workbench surface"
      >
        {#if chatEntry && chatBackground}
          <ChatBackground
            background={chatBackground.background}
            active={chatBackground.active}
            working={chatBackground.working}
            phase={chatBackground.phase}
            turnCount={chatBackground.turnCount}
            scrolled={chatBackground.scrolled}
            mode={chatBackground.mode}
            layout={chatBackground.layout}
            pointerTarget={chatPaneEl}
          />
        {/if}
        {#if chatEntry}
          {#key chatEntry}
            <ChatSurface entry={chatEntry} now={chatNow()} onBackgroundState={(state) => (chatBackground = state)} />
          {/key}
        {:else}
          <div class="flex flex-1 flex-col items-center justify-center gap-3 text-muted">
            <p>No chat selected.</p>
            <Button onclick={() => void newChat()}>New chat</Button>
          </div>
        {/if}
      </div>
    {/if}

    {#if showSplitPane}
      {#if !chatHidden}
        <ResizeDivider
          direction="col"
          aria-label="Resize split pane"
          onResizeStart={(e) => {
            const rect = workspaceEl?.getBoundingClientRect()
            splitWorkspaceWidth = Math.max(1, rect?.width ?? 1)
            splitStartWidth = (effectiveRightRatio / 100) * splitWorkspaceWidth
            splitStartX = e.clientX
          }}
          onResize={(e) => {
            const delta = splitStartX - e.clientX
            const nextPct = ((splitStartWidth + delta) / splitWorkspaceWidth) * 100
            customSplitRatio = Math.max(25, Math.min(78, nextPct))
          }}
        />
      {/if}
      <div
        class={cn('flex min-h-0 flex-col overflow-hidden', chatHidden ? 'min-w-0 flex-1' : 'shrink-0')}
        style:width={chatHidden ? undefined : `${effectiveRightRatio}%`}
      >
        <RightSplitPane folderPath={paneFolderPath} chatOnly={!surfaceFolderPath} />
      </div>
    {/if}
  </div>

  <!-- Resize divider to the left of the right rail whenever any right panel is open -->
  {#if hasRightPanel}
    <ResizeDivider
      direction="col"
      aria-label="Resize right panel"
      onResizeStart={(e) => {
        resizingRightPanel = true
        rightPanelAnchor = (rightPanelEl?.getBoundingClientRect().width ?? rightPanelWidth) + e.clientX
      }}
      onResize={(e) => {
        setRightPanelWidth(rightPanelAnchor - e.clientX)
      }}
      onResizeEnd={() => {
        resizingRightPanel = false
      }}
    />
  {/if}

  <!-- Unified Right Rail -->
  {#if showRightRail}
    <UnifiedRightRail folderPath={surfaceFolderPath} chatEntry={visibleChatEntry} memoryBank={memoryBank()} />
  {/if}

  <!-- Active Right Panel (smoothly glides open/closed to the right of the rail) -->
  {#if showRightRail}
    <div
      class={cn(
        'flex shrink-0 overflow-hidden bg-ground',
        !resizingRightPanel && 'transition-[width] duration-200 ease-drawer motion-reduce:transition-none',
        hasRightPanel ? 'border-l border-edge' : 'pointer-events-none'
      )}
      style:width="{hasRightPanel ? rightPanelWidth : 0}px"
      inert={!hasRightPanel}
      bind:this={rightPanelEl}
    >
      {#if hasRightPanel}
        <div class="flex h-full shrink-0 flex-col overflow-hidden" style:width="{rightPanelWidth}px">
          {#if activeProjectPanelFolder}
            {#key activeProjectPanelFolder}
              {#if rightPanelView === 'git'}
                <GitSidebar folderPath={activeProjectPanelFolder} />
              {:else if rightPanelView === 'notes'}
                <NotesSidebar folderPath={activeProjectPanelFolder} />
              {:else if rightPanelView === 'files'}
                <FilesSidebar folderPath={activeProjectPanelFolder} />
              {/if}
            {/key}
          {:else if activeChatPanelView && visibleChatEntry}
            {#key visibleChatEntry}
              <ChatPanel
                view={activeChatPanelView}
                entry={visibleChatEntry}
                now={chatNow()}
                memoryBank={memoryBank()}
              />
            {/key}
          {/if}
        </div>
      {/if}
    </div>
  {/if}
</div>

{#if preview}
  <TerminalPreview terminal={preview} />
{/if}
