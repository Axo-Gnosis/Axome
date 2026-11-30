<script lang="ts">
  import type { ChatRegistryEntry } from '$lib/features/chat/registry'
  import PickProjectView from '$lib/features/projects/PickProjectView.svelte'
  import FreshInstallView from './onboarding/FreshInstallView.svelte'
  import ChatSurface from '$lib/features/workbench/surfaces/chat/ChatSurface.svelte'
  import TerminalSurface from '$lib/features/workbench/surfaces/terminal/TerminalSurface.svelte'
  import { getMainSurface } from '$lib/features/workbench/openItems.svelte'

  let { chatEntry, now }: { chatEntry: ChatRegistryEntry | null; now: number } = $props()

  const surface = $derived(getMainSurface())
</script>

{#if surface.kind === 'fresh-install'}
  <FreshInstallView />
{:else if surface.kind === 'pick-project'}
  <PickProjectView />
{:else if surface.kind === 'chat'}
  {#if chatEntry}
    {#key surface.key}
      <ChatSurface entry={chatEntry} {now} />
    {/key}
  {/if}
{:else}
  {#key surface.key}
    <TerminalSurface item={surface} />
  {/key}
{/if}
