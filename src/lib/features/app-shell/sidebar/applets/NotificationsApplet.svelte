<!--
  @component
  NotificationsApplet — sidebar footer applet for notifications; opens inside
  the sidebar above the footer when anchored, with a dot marking pending items.
-->

<script lang="ts">
  import RailApplet, { type AppletSide } from './RailApplet.svelte'
  import { Button } from '$lib/components/ui/button'
  import type { ToneStatus } from '$lib/components/ui/status-dot'
  import NotificationItem from '$lib/features/notifications/NotificationItem.svelte'
  import {
    clearAllNotifications,
    getNotifications,
    isNotificationCenterOpen,
    setNotificationCenterOpen
  } from '$lib/features/notifications/state.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import { BellIcon } from '@hugeicons/core-free-icons'

  let {
    side,
    anchor = null
  }: {
    side: AppletSide
    anchor?: HTMLElement | null
  } = $props()

  let notifications = $derived(getNotifications())
  let count = $derived(notifications.length)
  let status = $derived<ToneStatus>(
    count > 0
      ? { tone: 'working', text: `${count} notification${count === 1 ? '' : 's'}` }
      : { tone: 'idle', text: 'All caught up' }
  )
</script>

<RailApplet
  bind:open={() => isNotificationCenterOpen(), (next) => setNotificationCenterOpen(next)}
  label="Notifications"
  {status}
  {side}
  {anchor}
>
  {#snippet icon()}
    <Icon icon={BellIcon} size={16} />
  {/snippet}

  <div class="flex max-h-80 flex-col gap-1.5 overflow-y-auto">
    {#if count === 0}
      <div class="px-2 py-4 text-center text-xs text-subtle">No notifications.</div>
    {:else}
      {#each notifications as notification (notification.id)}
        <NotificationItem {notification} />
      {/each}
    {/if}
  </div>

  {#snippet actions()}
    {#if count > 0}
      <Button variant="ghost" size="xs" onclick={clearAllNotifications}>Clear all</Button>
    {/if}
  {/snippet}
</RailApplet>
