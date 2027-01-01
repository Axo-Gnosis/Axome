<!--
  @component
  LeftSidebar — pinnable navigation drawer that floats on hover when unpinned.
-->

<script lang="ts">
  import { onDestroy } from 'svelte'
  import { Button, IconButton } from '$lib/components/ui/button'
  import { ResizeDivider } from '$lib/components/ui/resize-divider'
  import {
    closeMobileSidebar,
    getLeftSidebarWidth,
    isLeftSidebarPinned,
    isMobileSidebarOpen,
    setLeftSidebarWidth,
    toggleLeftSidebarPinned
  } from '$lib/features/app-shell/leftSidebar.svelte'
  import { getCommandShortcut } from '$lib/features/command-palette/shortcuts/registry.svelte'
  import { formatShortcut } from '$lib/features/command-palette/shortcuts/spec'
  import NotificationsApplet from '$lib/features/app-shell/sidebar/applets/NotificationsApplet.svelte'
  import MachinesApplet from './applets/MachinesApplet.svelte'
  import SharesApplet from './applets/SharesApplet.svelte'
  import SubscriptionsApplet from '$lib/features/app-shell/sidebar/applets/SubscriptionsApplet.svelte'
  import RailButton from '$lib/features/app-shell/sidebar/RailButton.svelte'
  import AppInfo from './AppInfo.svelte'
  import { openSettings } from '$lib/features/app-actions/actions.svelte'
  import { isSettingsOpen } from '$lib/features/settings/dialog/state.svelte'
  import { getSettingsIssueStatus } from '$lib/features/settings/state/diagnostics.svelte'
  import { isNotificationCenterOpen } from '$lib/features/notifications/state.svelte'
  import { openBrowser } from '$lib/features/browser/state.svelte'
  import InboxNavigator from '$lib/features/inbox/InboxNavigator.svelte'
  import { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'
  import { getSelectedItem } from '$lib/features/workbench/openItems.svelte'
  import { getEffectivePaneLayout } from '$lib/features/workbench/rightPane.svelte'
  import { newChat } from '$lib/features/workbench/state.svelte'
  import { getRecoverableSeeds } from '$lib/features/workbench/openItems.svelte'
  import { chooseSeedRecovery } from '$lib/features/workbench/seedRecovery'
  import Icon from '$lib/icons/Icon.svelte'
  import { cn } from '$lib/utils/cn'
  import { registerModal } from '$lib/utils/modalRegistry.svelte'
  import { notifyOverlayGeometryChanged, registerOverlay } from '$lib/utils/overlayRegistry.svelte'
  import { isMobile } from '$lib/utils/viewport.svelte'
  import {
    Cancel01Icon,
    FolderAddIcon,
    HistoryIcon,
    LayoutAlignLeftIcon,
    Settings01Icon
  } from '@hugeicons/core-free-icons'

  let mobile = $derived(isMobile())
  let pinned = $derived(isLeftSidebarPinned())
  let mobileDrawerOpen = $derived(mobile && isMobileSidebarOpen())
  let effectivePinned = $derived(!mobile && pinned)
  const pinShortcut = $derived(formatShortcut(getCommandShortcut('toggle-sidebar')))
  let leftWidth = $derived(getLeftSidebarWidth())
  let resizing = $state(false)
  let resizeStartWidth = 0
  let resizeStartX = 0
  let activeFolderPath = $derived(getActiveFolderPath())
  let selectedNavKey = $derived.by(() => {
    const item = getSelectedItem()
    const folder = item?.folderPath ?? activeFolderPath
    const layout = getEffectivePaneLayout(folder)
    return item ? `${item.folderPath}:${item.sessionId ?? ''}:${layout}` : `${activeFolderPath ?? ''}:${layout}`
  })
  let navigator: InboxNavigator | undefined = $state()
  let headerEl = $state<HTMLDivElement | null>(null)
  let footerEl = $state<HTMLDivElement | null>(null)
  let floatingContainerEl = $state<HTMLDivElement | null>(null)

  let hoverOpen = $state(false)
  let pointerInside = $state(false)
  let appInfoOpen = $state(false)
  let serverOpen = $state(false)
  let sharesOpen = $state(false)
  let subsOpen = $state(false)
  let keepFloatingOpen = $derived(
    resizing ||
      navigator?.isHoldingDrawerOpen() ||
      appInfoOpen ||
      serverOpen ||
      sharesOpen ||
      subsOpen ||
      isNotificationCenterOpen()
  )
  let floatingVisible = $derived(hoverOpen || keepFloatingOpen)
  let drawerVisible = $derived(mobile ? mobileDrawerOpen : pinned || floatingVisible)
  let closeTimer: ReturnType<typeof setTimeout> | null = null

  $effect(() =>
    registerOverlay({
      getElements: () => [floatingContainerEl],
      isActive: () => (mobile ? mobileDrawerOpen : !pinned && floatingVisible)
    })
  )

  $effect(() => {
    if (!mobileDrawerOpen) return
    return registerModal({ isOpen: () => true, close: closeMobileSidebar })
  })

  $effect(() => {
    void mobile
    void mobileDrawerOpen
    void pinned
    void floatingVisible
    void leftWidth
    notifyOverlayGeometryChanged()
  })

  // Close transient mobile drawer if viewport widens back to desktop.
  $effect(() => {
    if (!mobile && isMobileSidebarOpen()) closeMobileSidebar()
  })

  // Auto-close mobile drawer when the user switches to a different project or chat.
  let navKeyAtOpen: string | null = null
  $effect(() => {
    const currentKey = selectedNavKey
    if (!mobileDrawerOpen) {
      navKeyAtOpen = null
      return
    }
    if (navKeyAtOpen === null) {
      navKeyAtOpen = currentKey
      return
    }
    if (currentKey !== navKeyAtOpen) {
      navKeyAtOpen = currentKey
      closeMobileSidebar()
    }
  })

  function hasPortaledOverlayOpen(): boolean {
    if (typeof document === 'undefined') return false
    return Boolean(
      document.querySelector(
        '[data-slot="context-menu-content"][data-state="open"], [data-slot="dropdown-menu-content"][data-state="open"], [data-popover-content][data-state="open"]'
      )
    )
  }

  // When a context menu/dropdown/popover closes while the pointer is outside the
  // floating drawer, schedule a gentle close instead of stranding it open.
  $effect(() => {
    const held = keepFloatingOpen
    if (!held && !pinned && hoverOpen && !pointerInside) {
      scheduleHoverClose()
    }
  })

  function cancelHoverClose() {
    if (closeTimer) {
      clearTimeout(closeTimer)
      closeTimer = null
    }
  }

  function scheduleHoverClose() {
    cancelHoverClose()
    if (keepFloatingOpen) return
    closeTimer = setTimeout(() => {
      closeTimer = null
      if (!pointerInside && !keepFloatingOpen && !hasPortaledOverlayOpen()) {
        hoverOpen = false
      }
    }, 240)
  }

  function handlePointerEnterZone() {
    if (mobile) return
    pointerInside = true
    cancelHoverClose()
    if (!pinned) hoverOpen = true
  }

  function handlePointerLeaveZone() {
    if (mobile) return
    pointerInside = false
    if (!pinned) scheduleHoverClose()
  }

  // Unpinning via either the footer button or a shortcut starts a fresh hover interaction.
  $effect.pre(() => {
    if (pinned) return
    cancelHoverClose()
    pointerInside = false
    hoverOpen = false
  })

  onDestroy(cancelHoverClose)
</script>

<!-- Layout spacer smoothly transitions width when pinning / unpinning -->
<div
  class={cn('shrink-0', !resizing && 'transition-[width] duration-200 ease-drawer motion-reduce:transition-none')}
  style:width="{effectivePinned ? leftWidth : 0}px"
  aria-hidden="true"
></div>

<!-- Left-edge hover trigger when unpinned on desktop -->
{#if !mobile && !pinned}
  <div
    class="fixed inset-y-0 left-0 z-30 w-3"
    role="presentation"
    onpointerenter={handlePointerEnterZone}
    onpointerleave={handlePointerLeaveZone}
  ></div>
{/if}

<!-- Mobile dismiss scrim behind slide-over drawer -->
{#if mobileDrawerOpen}
  <div class="fixed inset-0 z-50 bg-scrim" aria-hidden="true" onclick={closeMobileSidebar}></div>
{/if}

<!-- Persistent sidebar container: docks flush when pinned, slides in/out as floating card when unpinned or mobile drawer -->
<div
  bind:this={floatingContainerEl}
  role="presentation"
  class={cn(
    'fixed inset-y-0 left-0 flex',
    mobile ? 'z-50 p-0' : 'z-40',
    !resizing && 'transition-[transform,padding] duration-200 ease-drawer motion-reduce:transition-none',
    mobile
      ? mobileDrawerOpen
        ? 'pointer-events-auto'
        : 'pointer-events-none'
      : pinned
        ? 'pointer-events-auto p-0'
        : floatingVisible
          ? 'pointer-events-auto py-2 pl-2'
          : 'pointer-events-none py-2 pl-2'
  )}
  style:width={mobile ? 'min(300px, 85vw)' : `${pinned ? leftWidth : leftWidth + 8}px`}
  style:transform={drawerVisible ? 'translate3d(0, 0, 0)' : 'translate3d(calc(-100% - 24px), 0, 0)'}
  inert={!drawerVisible}
  ontransitionend={notifyOverlayGeometryChanged}
  onpointerenter={handlePointerEnterZone}
  onpointerleave={handlePointerLeaveZone}
>
  <aside
    data-slot={effectivePinned ? 'left-sidebar' : 'left-sidebar-floating'}
    aria-label="Projects and chats"
    class={cn(
      'relative flex flex-1 flex-col overflow-hidden bg-surface transition-[border-radius,box-shadow] duration-200 ease-drawer motion-reduce:transition-none',
      mobile
        ? 'rounded-none border-r border-edge pb-[env(safe-area-inset-bottom)] shadow-popover'
        : pinned
          ? 'rounded-none border-r border-edge shadow-none'
          : 'rounded-xl border border-edge shadow-popover'
    )}
  >
    <!-- Header -->
    <div bind:this={headerEl} class="flex h-9 shrink-0 items-center justify-between gap-2 border-b border-edge px-2">
      <div class="flex min-w-0 items-center">
        <AppInfo bind:open={appInfoOpen} side="bottom" anchor={headerEl} />
        <Button
          type="button"
          variant="text"
          size="xs"
          class="h-7 min-w-0 shrink justify-start truncate rounded-md px-1 py-0 text-left text-lg leading-none font-black tracking-wider text-bright uppercase hover:text-accent"
          onclick={() => {
            if (mobile) closeMobileSidebar()
            void newChat()
          }}
          title="New chat in Space"
        >
          AXOME
        </Button>
      </div>

      <div class="flex items-center gap-0.5">
        {#if getRecoverableSeeds().length}
          <IconButton
            size="md"
            tooltip="Recover unsent chat"
            onclick={() => {
              if (mobile) closeMobileSidebar()
              void chooseSeedRecovery()
            }}
          >
            <Icon icon={HistoryIcon} size={15} />
          </IconButton>
        {/if}
        <IconButton
          size="md"
          tooltip="Open project"
          shortcut={formatShortcut(getCommandShortcut('open-folder'))}
          onclick={() => {
            if (mobile) closeMobileSidebar()
            openBrowser()
          }}
        >
          <Icon icon={FolderAddIcon} size={15} />
        </IconButton>
        {#if mobile}
          <IconButton size="md" tooltip="Close sidebar" onclick={closeMobileSidebar}>
            <Icon icon={Cancel01Icon} size={15} />
          </IconButton>
        {/if}
      </div>
    </div>

    <InboxNavigator bind:this={navigator} />

    <!-- Footer -->
    <div bind:this={footerEl} class="flex h-9 shrink-0 items-center justify-between border-t border-edge px-2">
      <div class="flex items-center gap-0.5">
        <RailButton
          tooltipSide="top"
          suppressTooltip={isSettingsOpen()}
          label="Settings"
          status={getSettingsIssueStatus()}
          active={isSettingsOpen()}
          onclick={() => {
            if (mobile) closeMobileSidebar()
            openSettings()
          }}
        >
          <Icon icon={Settings01Icon} size={15} />
        </RailButton>
        <NotificationsApplet side="top" anchor={footerEl} />
        <SubscriptionsApplet bind:open={subsOpen} folderPath={activeFolderPath} side="top" anchor={footerEl} />
        <MachinesApplet bind:open={serverOpen} side="top" anchor={footerEl} />
        <SharesApplet bind:open={sharesOpen} side="top" anchor={footerEl} />
      </div>
      {#if !mobile}
        <IconButton
          size="md"
          tooltip="Float Sidebar"
          shortcut={pinShortcut}
          tooltipSide="top"
          active={!pinned}
          onclick={toggleLeftSidebarPinned}
        >
          <Icon icon={LayoutAlignLeftIcon} size={15} />
        </IconButton>
      {/if}
    </div>
    {#if !mobile}
      <ResizeDivider
        direction="col"
        aria-label="Resize workbench drawer"
        class="absolute inset-y-0 right-0 z-20 bg-transparent"
        onResizeStart={(e) => {
          resizing = true
          resizeStartWidth = leftWidth
          resizeStartX = e.clientX
        }}
        onResize={(e) => {
          setLeftSidebarWidth(resizeStartWidth + (e.clientX - resizeStartX))
        }}
        onResizeEnd={() => {
          resizing = false
        }}
      />
    {/if}
  </aside>
</div>
