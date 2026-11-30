<!--
  @component
  NotificationToasts — transient floating toast stack for active notifications
  while the Notifications applet popover is closed.
-->

<script lang="ts">
  import { flip } from 'svelte/animate'
  import { fly } from 'svelte/transition'
  import NotificationItem from './NotificationItem.svelte'
  import { getActiveNotifications, isNotificationCenterOpen } from './state.svelte'

  const MAX_VISIBLE_ACTIVE_NOTIFICATIONS = 3

  let expanded = $derived(isNotificationCenterOpen())
  let visibleNotifications = $derived(expanded ? [] : getActiveNotifications().slice(-MAX_VISIBLE_ACTIVE_NOTIFICATIONS))
</script>

{#if visibleNotifications.length > 0}
  <div class="pointer-events-none fixed right-12 bottom-3 z-40 w-80" aria-live="polite" aria-atomic="false">
    <div class="flex flex-col gap-1.5">
      {#each visibleNotifications as notification (notification.id)}
        <div
          class="pointer-events-auto"
          animate:flip
          in:fly={{ y: 16, duration: 200 }}
          out:fly={{ y: 16, duration: 150 }}
        >
          <NotificationItem {notification} />
        </div>
      {/each}
    </div>
  </div>
{/if}
