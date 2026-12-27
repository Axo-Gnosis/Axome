<script lang="ts">
  import { untrack } from 'svelte'
  import type { ChatRegistryEntry } from '../registry'
  import FilesPanel from './FilesPanel.svelte'
  import JobsPanel from './JobsPanel.svelte'
  import MemoryPanel from './MemoryPanel.svelte'
  import PlanPanel from './PlanPanel.svelte'
  import AgentBoardPanel from './AgentBoardPanel.svelte'
  import SessionPanel from './SessionPanel.svelte'
  import ToolboxPanel from './ToolboxPanel.svelte'
  import type { ChatPanelView } from './panels'

  let {
    view,
    entry,
    now,
    memoryBank
  }: {
    view: ChatPanelView
    entry: ChatRegistryEntry
    now: number
    memoryBank: string | null | undefined
  } = $props()

  // Keyed by entry in the caller; see ChatSurface for why this is not reactive.
  const { controller, view: viewState } = untrack(() => entry)
  const chat = $derived(controller.state)
  const owner = $derived({ folderPath: controller.folderPath, sessionId: controller.sessionId })
  const rootSessionId = $derived(chat?.rootSessionId ?? owner.sessionId)
</script>

<div class="flex h-full min-h-0 w-full flex-col overflow-hidden bg-ground">
  {#if view === 'jobs'}
    <JobsPanel {controller} {viewState} folderPath={owner.folderPath} sessionId={owner.sessionId} {now} />
  {:else if view === 'agents'}
    <AgentBoardPanel {controller} {viewState} folderPath={owner.folderPath} {rootSessionId} {now} />
  {:else if view === 'toolbox'}
    <ToolboxPanel tools={chat?.sessionTools ?? []} toolbox={chat?.toolbox ?? null} {owner} />
  {:else if view === 'session'}
    <SessionPanel {controller} {owner} />
  {:else if view === 'files'}
    <FilesPanel state={chat} changes={controller.changes} {owner} />
  {:else if view === 'plan'}
    <PlanPanel {controller} {owner} />
  {:else if view === 'memory'}
    <MemoryPanel
      {owner}
      turns={controller.turns}
      bank={memoryBank}
      onJump={(stepId) => (viewState.jump = { stepId })}
    />
  {/if}
</div>
