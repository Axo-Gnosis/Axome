<script lang="ts">
  import { Button } from '$lib/components/ui/button'
  import { getTabGroup, retryGroup } from '$lib/features/workbench/groups.svelte'
  import type { Tab } from '$lib/features/workbench/model'
  import ChatSurface from '$lib/features/workbench/surfaces/chat/ChatSurface.svelte'
  import NewTabSurface from '$lib/features/workbench/surfaces/new-tab/NewTabSurface.svelte'
  import TerminalSurface from '$lib/features/workbench/surfaces/terminal/TerminalSurface.svelte'
  import TextSurface from '$lib/features/workbench/surfaces/text/TextSurface.svelte'
  import DiffSurface from '$lib/features/workbench/surfaces/diff/DiffSurface.svelte'

  let { activeTab }: { activeTab: Tab } = $props()
  let group = $derived(getTabGroup(activeTab))
</script>

<!-- Busy/revoked groups own no tabs; only offline and attaching reach here. -->
{#if group && group.state !== 'active'}
  <div class="flex h-full flex-col items-center justify-center gap-3 bg-ground p-6 text-center">
    <p class="text-base text-muted">
      {group.state === 'offline' ? `${group.server} is offline` : `Attaching to ${group.server}…`}
    </p>
    {#if group.state === 'offline'}
      <Button variant="accent" onclick={() => void retryGroup(group.server)}>Retry</Button>
    {/if}
  </div>
{:else if activeTab.kind === 'new-tab'}
  <NewTabSurface folderPath={activeTab.folderPath} />
{:else if activeTab.kind === 'chat'}
  {#key activeTab.id}
    <ChatSurface tab={activeTab} />
  {/key}
{:else if activeTab.kind === 'session' || activeTab.kind === 'shell' || activeTab.kind === 'task'}
  <TerminalSurface tab={activeTab} />
{:else if activeTab.kind === 'text'}
  <TextSurface tab={activeTab} folderPath={activeTab.folderPath} locked={activeTab.locked} />
{:else if activeTab.kind === 'diff'}
  <DiffSurface tab={activeTab} folderPath={activeTab.folderPath} />
{/if}
