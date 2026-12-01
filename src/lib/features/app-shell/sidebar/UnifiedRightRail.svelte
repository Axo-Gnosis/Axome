<!--
  @component
  UnifiedRightRail — single 36px right rail combining project panels (Files, Git,
  Notes), active chat panels, and bottom utility icons (Terminal, Nix, Split).
-->

<script lang="ts">
  import type { ToneStatus } from '$lib/components/ui/status-dot'
  import { getRightPanelView, isRightPanelOpen, toggleRightPanel } from '$lib/features/app-shell/rightPanel.svelte'
  import { toChatPanelView, toRightPanelView, type ProjectPanelView, type RightPanelView } from './panelViews'
  import NixApplet from '$lib/features/app-shell/sidebar/applets/NixApplet.svelte'
  import type { ChatRegistryEntry } from '$lib/features/chat/registry'
  import ChatRailItems from '$lib/features/chat/sidebar/ChatRailItems.svelte'
  import type { ChatPanelView } from '$lib/features/chat/sidebar/panels'
  import { describeOperation } from '$lib/features/git/operation'
  import { getGitSummary, gitChangedCount } from '$lib/features/git/state.svelte'
  import { startDefaultShell } from '$lib/features/shells/service.svelte'
  import { getRightTabs, isSplitOpen, toggleSplit } from '$lib/features/workbench/rightPane.svelte'
  import Icon, { type IconData } from '$lib/icons/Icon.svelte'
  import { FolderOpenIcon, GitBranchIcon, Layout2ColumnIcon, NoteIcon, TerminalIcon } from '@hugeicons/core-free-icons'
  import type { Snippet } from 'svelte'
  import RailButton from './RailButton.svelte'

  const RAIL_WIDTH_CLASS = 'w-9'

  let {
    folderPath,
    chatEntry,
    memoryBank
  }: {
    folderPath: string
    chatEntry: ChatRegistryEntry | null
    memoryBank: string | null | undefined
  } = $props()

  const panelOpen = $derived(isRightPanelOpen())
  const panelView = $derived(getRightPanelView())
  const activeChatView = $derived(panelOpen ? toChatPanelView(panelView) : null)
  const splitOpen = $derived(isSplitOpen())
  const hasRightTabs = $derived(getRightTabs().length > 0)

  const gitSummary = $derived(getGitSummary(folderPath))
  const gitChangeCount = $derived(gitChangedCount(gitSummary))
  const gitBadgeLabel = $derived(gitChangeCount > 99 ? ':D' : String(gitChangeCount))
  const gitStatus = $derived<ToneStatus | null>(
    gitSummary?.operation ? { tone: 'waiting', text: describeOperation(gitSummary.operation).headline } : null
  )

  const projectViews: { id: ProjectPanelView; icon: IconData; label: string }[] = [
    { id: 'files', icon: FolderOpenIcon, label: 'Files' },
    { id: 'git', icon: GitBranchIcon, label: 'Git' },
    { id: 'notes', icon: NoteIcon, label: 'Notes' }
  ]
</script>

{#snippet railItem(view: RightPanelView, label: string, status: ToneStatus | null, glyph: Snippet)}
  {@const active = panelOpen && panelView === view}
  <div class="relative">
    <RailButton tooltipSide="left" {label} {status} {active} onclick={() => toggleRightPanel(view)}>
      {@render glyph()}
    </RailButton>
    {#if active}
      <span class="absolute top-1 right-0 bottom-1 w-0.5 rounded-l bg-accent" aria-hidden="true"></span>
    {/if}
    {#if view === 'git' && gitChangeCount > 0}
      <span
        class="pointer-events-none absolute -top-0.5 -right-0.5 inline-flex h-3.5 min-w-3.5 items-center justify-center rounded-full bg-accent px-1 font-mono text-2xs leading-none font-semibold text-ground"
        aria-label="{gitChangeCount} changed files"
      >
        {gitBadgeLabel}
      </span>
    {/if}
  </div>
{/snippet}

<div
  data-slot="unified-right-rail"
  class="flex {RAIL_WIDTH_CLASS} shrink-0 flex-col items-center gap-0.5 border-l border-edge bg-surface py-2"
>
  {#each projectViews as view (view.id)}
    {#snippet glyph()}<Icon icon={view.icon} size={16} />{/snippet}
    {@render railItem(view.id, view.label, view.id === 'git' ? gitStatus : null, glyph)}
  {/each}

  {#if chatEntry}
    <div class="my-1 h-px w-5 bg-edge" aria-hidden="true"></div>
    <ChatRailItems controller={chatEntry.controller} {memoryBank} activeView={activeChatView}>
      {#snippet renderItem(view: ChatPanelView, label: string, status: ToneStatus | null, glyph: Snippet)}
        {@render railItem(toRightPanelView(view), label, status, glyph)}
      {/snippet}
    </ChatRailItems>
  {/if}

  <div class="mt-auto flex flex-col items-center gap-0.5">
    <RailButton tooltipSide="left" label="New Terminal" onclick={() => void startDefaultShell(folderPath)}>
      <Icon icon={TerminalIcon} size={16} />
    </RailButton>
    <NixApplet {folderPath} side="left" />
    {#if hasRightTabs}
      <RailButton
        tooltipSide="left"
        label={splitOpen ? 'Close split pane' : 'Open split pane'}
        active={splitOpen}
        onclick={() => toggleSplit()}
      >
        <Icon icon={Layout2ColumnIcon} size={16} />
      </RailButton>
    {/if}
  </div>
</div>
