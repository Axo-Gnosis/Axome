<!--
  @component
  RailApplet — a panel applet docked at the foot of a rail or sidebar: a
  RailButton that previews on hover and pins on click until clicked out. Only
  one applet is open at a time, and the panel itself replaces the tooltip.

  Every rail-foot applet follows one contract:
  - It renders nothing when it has nothing to offer.
  - It exposes its state as one `ToneStatus`. The optional corner dot (unless idle),
    the aria name and the panel's status line all derive from it, so state is
    never shown by colour alone.
  - It stays cheap while closed: work it owns runs only while `open`.
    Per-folder activation belongs to WorkbenchView, not the applet.
  - Panel rows use `appletRowClass`; section labels use `appletHeadingClass`.

  @param label - applet name: aria name, panel title
  @param status - the applet's current state
  @param icon - 16px icon snippet; rendered in the rail button and again in the panel header tile
  @param children - panel body
  @param actions - footer buttons, right-aligned
  @param open - bindable; applets use it to do work only while shown
-->

<script lang="ts" module>
  import { cn } from '$lib/utils/cn'
  import { menuGroupHeadingClass } from '$lib/components/ui/menu-recipe'

  // A row highlights like a menu item (raised to surface); no hover transition, it is a swept list.
  export const appletRowClass =
    'flex h-7 w-full cursor-pointer items-center gap-2 rounded-sm px-2 text-left text-sm text-fg outline-none hover:bg-surface focus-visible:shadow-focus-ring disabled:cursor-default disabled:opacity-50'

  export const appletHeadingClass = cn(menuGroupHeadingClass, 'px-2')

  export type AppletSide = 'top' | 'bottom' | 'left' | 'right'

  interface AppletController {
    id: number
    close: () => void
  }

  let nextAppletId = 1
  let activeApplet: AppletController | null = null
  let pinnedAppletId = $state<number | null>(null)
</script>

<script lang="ts">
  import { onDestroy, untrack } from 'svelte'
  import * as Popover from '$lib/components/ui/popover'
  import { statusToneText, type StatusTone, type ToneStatus } from '$lib/components/ui/status-dot'
  import RailButton from '../RailButton.svelte'
  import type { Snippet } from 'svelte'

  const HOVER_CLOSE_DELAY_MS = 160

  let {
    label,
    status,
    showStatusDot = true,
    dotTone = null,
    icon,
    children,
    actions,
    side,
    anchor = null,
    open = $bindable(false)
  }: {
    label: string
    status: ToneStatus
    showStatusDot?: boolean
    dotTone?: StatusTone | null
    icon: Snippet
    children?: Snippet
    actions?: Snippet
    side: AppletSide
    /** Optional full-width anchor (e.g. sidebar footer) to center the popover above it with thin side padding. */
    anchor?: HTMLElement | null
    open?: boolean
  } = $props()

  const id = nextAppletId++
  const anchored = $derived(anchor !== null)
  const pinned = $derived(pinnedAppletId === id)

  let leaveTimer: ReturnType<typeof setTimeout> | null = null

  function clearLeaveTimer(): void {
    if (leaveTimer !== null) {
      clearTimeout(leaveTimer)
      leaveTimer = null
    }
  }

  function closeSelf(): void {
    clearLeaveTimer()
    open = false
    if (activeApplet?.id === id) activeApplet = null
    if (pinnedAppletId === id) pinnedAppletId = null
  }

  const controller: AppletController = { id, close: closeSelf }

  function claimActive(): void {
    if (activeApplet && activeApplet.id !== id) {
      activeApplet.close()
    }
    activeApplet = controller
  }

  function handleTriggerEnter(): void {
    clearLeaveTimer()
    if (pinnedAppletId !== null && pinnedAppletId !== id) return
    claimActive()
    open = true
  }

  function handleContentEnter(): void {
    clearLeaveTimer()
  }

  function handlePointerLeave(): void {
    if (pinned) return
    clearLeaveTimer()
    leaveTimer = setTimeout(() => {
      leaveTimer = null
      if (!pinned) closeSelf()
    }, HOVER_CLOSE_DELAY_MS)
  }

  function handleTriggerClick(event: MouseEvent): void {
    event.preventDefault()
    clearLeaveTimer()
    if (open && pinned) {
      closeSelf()
      return
    }
    claimActive()
    pinnedAppletId = id
    open = true
  }

  function handleOpenChange(next: boolean): void {
    if (!next) {
      closeSelf()
    }
  }

  // If opened externally (e.g. command palette toggling Notifications), treat it
  // as pinned and close any other open applet so only one is ever visible.
  $effect(() => {
    const isOpen = open
    untrack(() => {
      if (isOpen && activeApplet?.id !== id) {
        clearLeaveTimer()
        claimActive()
        pinnedAppletId = id
      } else if (!isOpen && activeApplet?.id === id) {
        closeSelf()
      }
    })
  })

  onDestroy(() => {
    clearLeaveTimer()
    if (activeApplet?.id === id) activeApplet = null
    if (pinnedAppletId === id) pinnedAppletId = null
  })
</script>

<Popover.Root bind:open onOpenChange={handleOpenChange}>
  <Popover.Trigger>
    {#snippet child({ props })}
      {@const { onclick: _triggerClick, onkeydown: _triggerKeydown, ...triggerProps } = props}
      <RailButton
        {...triggerProps}
        {label}
        {status}
        {showStatusDot}
        {dotTone}
        suppressTooltip
        active={open}
        onclick={handleTriggerClick}
        onpointerenter={handleTriggerEnter}
        onpointerleave={handlePointerLeave}
      >
        {@render icon()}
      </RailButton>
    {/snippet}
  </Popover.Trigger>

  <Popover.Content
    {side}
    align={anchored ? 'center' : 'end'}
    sideOffset={anchored ? 8 : 10}
    customAnchor={anchor}
    style={anchored ? 'width: calc(var(--bits-popover-anchor-width) - 16px);' : undefined}
    onOpenAutoFocus={(event) => event.preventDefault()}
    onCloseAutoFocus={(event) => event.preventDefault()}
    onpointerenter={handleContentEnter}
    onpointerleave={handlePointerLeave}
    class={anchored ? 'overflow-hidden rounded-xl p-0' : 'w-72 max-w-[calc(100vw-3rem)] overflow-hidden p-0'}
  >
    <div class="flex items-center gap-2.5 border-b border-edge bg-surface/60 px-3 py-2.5">
      <div class="flex size-8 shrink-0 items-center justify-center rounded-lg border border-edge bg-ground text-fg">
        {@render icon()}
      </div>
      <div class="min-w-0 flex-1">
        <div class="truncate text-md text-bright">{label}</div>
        <div class="truncate text-xs {statusToneText[status.tone]}">{status.text}</div>
      </div>
    </div>

    {#if children}
      <div class="p-2">{@render children()}</div>
    {/if}

    {#if actions}
      <div class="flex items-center justify-end gap-1.5 border-t border-edge px-3 py-2">
        {@render actions()}
      </div>
    {/if}
  </Popover.Content>
</Popover.Root>
