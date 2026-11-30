<!--
  @component
  LeftSidebar — pinnable navigation drawer that floats on hover when unpinned.
-->

<script lang="ts">
  import { onDestroy, onMount } from 'svelte'
  import { Button, IconButton } from '$lib/components/ui/button'
  import { ResizeDivider } from '$lib/components/ui/resize-divider'
  import {
    bindProjectSessionsReveal,
    getLeftSidebarWidth,
    isLeftSidebarPinned,
    setLeftSidebarWidth,
    toggleLeftSidebarPinned
  } from '$lib/features/app-shell/leftSidebar.svelte'
  import { getCommandShortcut } from '$lib/features/command-palette/shortcuts/registry.svelte'
  import { formatShortcut } from '$lib/features/command-palette/shortcuts/spec'
  import NotificationsApplet from '$lib/features/app-shell/sidebar/applets/NotificationsApplet.svelte'
  import RemotesApplet from '$lib/features/app-shell/sidebar/applets/RemotesApplet.svelte'
  import ServerApplet from '$lib/features/app-shell/sidebar/applets/ServerApplet.svelte'
  import SubscriptionsApplet from '$lib/features/app-shell/sidebar/applets/SubscriptionsApplet.svelte'
  import RailButton from '$lib/features/app-shell/sidebar/RailButton.svelte'
  import AppInfo from './AppInfo.svelte'
  import { openSettings } from '$lib/features/app-actions/actions.svelte'
  import { isSettingsOpen } from '$lib/features/settings/dialog/state.svelte'
  import { getSettingsIssueStatus } from '$lib/features/settings/state/diagnostics.svelte'
  import { platform } from '$lib/platform'
  import { isNotificationCenterOpen } from '$lib/features/notifications/state.svelte'
  import { getSavedProjects } from '$lib/features/projects/state.svelte'
  import SessionsNavigator from '$lib/features/sessions/SessionsNavigator.svelte'
  import { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'
  import { selectOpenItem } from '$lib/features/workbench/openItems.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import { cn } from '$lib/utils/cn'
  import { PanelLeftOpenIcon, Settings01Icon } from '@hugeicons/core-free-icons'

  let pinned = $derived(isLeftSidebarPinned())
  const pinShortcut = $derived(formatShortcut(getCommandShortcut('toggle-sidebar')))
  let leftWidth = $derived(getLeftSidebarWidth())
  let resizing = $state(false)
  let resizeStartWidth = 0
  let resizeStartX = 0
  let savedProjects = $derived(getSavedProjects())
  let activeFolderPath = $derived(getActiveFolderPath())
  let navigator: SessionsNavigator | undefined = $state()
  let footerEl = $state<HTMLDivElement | null>(null)

  let hoverOpen = $state(false)
  let pointerInside = $state(false)
  let appInfoOpen = $state(false)
  let serverOpen = $state(false)
  let subsOpen = $state(false)
  let keepFloatingOpen = $derived(
    resizing || navigator?.isHoldingDrawerOpen() || appInfoOpen || serverOpen || subsOpen || isNotificationCenterOpen()
  )
  let floatingVisible = $derived(hoverOpen || keepFloatingOpen)
  let closeTimer: ReturnType<typeof setTimeout> | null = null

  function handleContextMenuOpen() {
    cancelHoverClose()
    if (!pinned) hoverOpen = true
  }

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
    pointerInside = true
    cancelHoverClose()
    if (!pinned) hoverOpen = true
  }

  function handlePointerLeaveZone() {
    pointerInside = false
    if (!pinned) scheduleHoverClose()
  }

  // Unpinning via either the header or a shortcut starts a fresh hover interaction.
  $effect.pre(() => {
    if (pinned) return
    cancelHoverClose()
    pointerInside = false
    hoverOpen = false
  })

  onMount(() => bindProjectSessionsReveal((folder) => void navigator?.revealProject(folder)))
  onDestroy(cancelHoverClose)
</script>

<!-- Layout spacer smoothly transitions width when pinning / unpinning -->
<div
  class={cn('shrink-0', !resizing && 'transition-[width] duration-200 ease-drawer motion-reduce:transition-none')}
  style:width="{pinned ? leftWidth : 0}px"
  aria-hidden="true"
></div>

<!-- Left-edge hover trigger when unpinned -->
{#if !pinned}
  <div
    class="fixed inset-y-0 left-0 z-30 w-3"
    role="presentation"
    onpointerenter={handlePointerEnterZone}
    onpointerleave={handlePointerLeaveZone}
  ></div>
{/if}

<!-- Persistent sidebar container: docks flush when pinned, slides in/out as floating card when unpinned -->
<div
  role="presentation"
  class={cn(
    'fixed inset-y-0 left-0 z-40 flex',
    !resizing && 'transition-[transform,padding] duration-200 ease-drawer motion-reduce:transition-none',
    pinned
      ? 'pointer-events-auto p-0'
      : floatingVisible
        ? 'pointer-events-auto py-2 pl-2'
        : 'pointer-events-none py-2 pl-2'
  )}
  style:width="{pinned ? leftWidth : leftWidth + 8}px"
  style:transform={pinned || floatingVisible ? 'translate3d(0, 0, 0)' : 'translate3d(calc(-100% - 24px), 0, 0)'}
  inert={!pinned && !floatingVisible}
  onpointerenter={handlePointerEnterZone}
  onpointerleave={handlePointerLeaveZone}
>
  <aside
    data-slot={pinned ? 'left-sidebar' : 'left-sidebar-floating'}
    aria-label="Projects and active work"
    class={cn(
      'relative flex flex-1 flex-col overflow-hidden bg-surface transition-[border-radius,box-shadow] duration-200 ease-drawer motion-reduce:transition-none',
      pinned ? 'rounded-none border-r border-edge shadow-none' : 'rounded-xl border border-edge shadow-popover'
    )}
  >
    <!-- Header -->
    <div class="flex h-9 shrink-0 items-center justify-between gap-2 border-b border-edge px-2">
      <div class="flex min-w-0 items-center gap-1">
        <AppInfo bind:open={appInfoOpen} />
        <Button
          type="button"
          variant="text"
          size="xs"
          class="h-7 min-w-0 shrink justify-start truncate rounded-md px-1 py-0 text-left text-lg leading-none font-black tracking-wider text-bright uppercase hover:text-max"
          onclick={() => {
            if (savedProjects.length > 0) selectOpenItem('pick-project')
          }}
          title={savedProjects.length > 0 ? 'Pick a project' : 'Axome'}
        >
          AXOME
        </Button>
      </div>

      <IconButton
        size="md"
        tooltip={pinned ? 'Hide sidebar' : 'Pin sidebar'}
        shortcut={pinShortcut}
        tooltipSide="bottom"
        active={pinned}
        onclick={toggleLeftSidebarPinned}
      >
        <Icon icon={PanelLeftOpenIcon} size={15} />
      </IconButton>
    </div>

    <SessionsNavigator bind:this={navigator} onContextMenuOpen={handleContextMenuOpen} />

    <!-- Footer -->
    <div bind:this={footerEl} class="flex h-9 shrink-0 items-center justify-between border-t border-edge px-2">
      <div class="flex items-center gap-0.5">
        <NotificationsApplet side="top" anchor={footerEl} />
        {#if platform.native}
          <RemotesApplet bind:open={serverOpen} folderPath={activeFolderPath} side="top" anchor={footerEl} />
        {:else}
          <ServerApplet bind:open={serverOpen} side="top" anchor={footerEl} />
        {/if}
        <SubscriptionsApplet bind:open={subsOpen} folderPath={activeFolderPath} side="top" anchor={footerEl} />
      </div>
      <RailButton
        tooltipSide="top"
        suppressTooltip={isSettingsOpen()}
        label="Settings"
        status={getSettingsIssueStatus()}
        active={isSettingsOpen()}
        onclick={openSettings}
      >
        <Icon icon={Settings01Icon} size={15} />
      </RailButton>
    </div>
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
  </aside>
</div>
