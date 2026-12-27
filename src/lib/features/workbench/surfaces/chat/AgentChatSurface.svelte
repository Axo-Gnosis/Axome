<!--
  @component
  AgentChatSurface — mounts an agent's child session inside a RightSplitPane tab.
-->

<script lang="ts">
  import { useChatClock } from '$lib/features/chat/clock.svelte'
  import * as chats from '$lib/features/chat/registry'
  import { agentChatEntryKey, type AgentChatTab } from '$lib/features/workbench/model'
  import ChatSurface from './ChatSurface.svelte'

  let { tab }: { tab: AgentChatTab } = $props()

  // Registry entries are created in rightPane.svelte.ts outside any component effect so
  // ChatController's $derived fields are never bound to this surface's mount lifetime.
  const entry = $derived(chats.getEntry(agentChatEntryKey(tab.folderPath, tab.sessionId)) ?? null)
  const chatNow = useChatClock(() => entry?.controller.state ?? null)
</script>

{#if entry}
  {#key entry}
    <ChatSurface {entry} now={chatNow()} compact />
  {/key}
{/if}
