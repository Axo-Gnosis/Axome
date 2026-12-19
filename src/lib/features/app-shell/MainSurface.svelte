<script lang="ts">
  import { Button } from '$lib/components/ui/button'
  import { newChat } from '$lib/features/workbench/actions.svelte'
  import type { ChatRegistryEntry } from '$lib/features/chat/registry'
  import ChatSurface from '$lib/features/workbench/surfaces/chat/ChatSurface.svelte'

  let { chatEntry, now }: { chatEntry: ChatRegistryEntry | null; now: number } = $props()
</script>

{#if chatEntry}
  {#key chatEntry}
    <ChatSurface entry={chatEntry} {now} />
  {/key}
{:else}
  <div class="flex flex-1 flex-col items-center justify-center gap-3 text-muted">
    <p>No chat selected.</p>
    <Button onclick={() => void newChat()}>New chat</Button>
  </div>
{/if}
