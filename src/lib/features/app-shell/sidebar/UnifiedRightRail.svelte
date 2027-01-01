<!--
  @component
  UnifiedRightRail — single 36px right rail combining project panels (Files, Git,
  Notes), active chat panels, and the Nix environment indicator.
-->

<script lang="ts">
  import type { ToneStatus } from '$lib/components/ui/status-dot'
  import { getRightPanelView, isRightPanelOpen, toggleRightPanel } from '$lib/features/app-shell/rightPanel.svelte'
  import { toChatPanelView, toRightPanelView, type ProjectPanelView, type RightPanelView } from './panelViews'
  import NixApplet from '$lib/features/app-shell/sidebar/applets/NixApplet.svelte'
  import type { ChatRegistryEntry } from '$lib/features/chat/registry'
  import ChatRailItems, { type RailBadge } from '$lib/features/chat/sidebar/ChatRailItems.svelte'
  import type { ChatPanelView } from '$lib/features/chat/sidebar/panels'
  import { describeOperation } from '$lib/features/git/operation'
  import { getGitSummary, gitChangedCount } from '$lib/features/git/state.svelte'
  import Icon, { type IconData } from '$lib/icons/Icon.svelte'
  import { FolderOpenIcon, GitBranchIcon, NoteIcon } from '@hugeicons/core-free-icons'
  import type { Snippet } from 'svelte'
  import RailButton from './RailButton.svelte'

  const RAIL_WIDTH_CLASS = 'w-9'

  let {
    folderPath,
    chatEntry,
    memoryBank
  }: {
    folderPath: string | null
    chatEntry: ChatRegistryEntry | null
    memoryBank: string | null | undefined
  } = $props()

  const panelOpen = $derived(isRightPanelOpen())
  const panelView = $derived(getRightPanelView())
  const activeChatView = $derived(panelOpen ? toChatPanelView(panelView) : null)

  const gitSummary = $derived(folderPath ? getGitSummary(folderPath) : null)
  const gitChangeCount = $derived(gitChangedCount(gitSummary))
  const gitBadge = $derived<RailBadge | null>(
    gitChangeCount > 0
      ? { text: gitChangeCount > 99 ? ':D' : String(gitChangeCount), label: `${gitChangeCount} changed files` }
      : null
  )
  const gitStatus = $derived<ToneStatus | null>(
    gitSummary?.operation ? { tone: 'waiting', text: describeOperation(gitSummary.operation).headline } : null
  )

  const projectViews: { id: ProjectPanelView; icon: IconData; label: string }[] = [
    { id: 'files', icon: FolderOpenIcon, label: 'Files' },
    { id: 'git', icon: GitBranchIcon, label: 'Git' },
    { id: 'notes', icon: NoteIcon, label: 'Notes' }
  ]
</script>

{#snippet railItem(
  view: RightPanelView,
  label: string,
  status: ToneStatus | null,
  glyph: Snippet,
  badge: RailBadge | null = null
)}
  {@const active = panelOpen && panelView === view}
  <div class="relative">
    <RailButton tooltipSide="left" {label} {status} {active} onclick={() => toggleRightPanel(view)}>
      {@render glyph()}
    </RailButton>
    {#if active}
      <span class="absolute top-1 right-0 bottom-1 w-0.5 rounded-l bg-accent" aria-hidden="true"></span>
    {/if}
    {#if badge}
      <span
        class="pointer-events-none absolute -top-0.5 -right-0.5 inline-flex h-3.5 min-w-3.5 items-center justify-center rounded-full bg-accent px-1 font-mono text-2xs leading-none font-semibold text-on-accent"
        aria-label={badge.label}
      >
        {badge.text}
      </span>
    {/if}
  </div>
{/snippet}

<div
  data-slot="unified-right-rail"
  class="flex {RAIL_WIDTH_CLASS} shrink-0 flex-col items-center gap-0.5 border-l border-edge bg-surface py-2 max-md:relative max-md:z-40 max-md:pb-[calc(0.5rem+env(safe-area-inset-bottom))]"
>
  {#if folderPath}
    {#each projectViews as view (view.id)}
      {#snippet glyph()}<Icon icon={view.icon} size={16} />{/snippet}
      {@render railItem(
        view.id,
        view.label,
        view.id === 'git' ? gitStatus : null,
        glyph,
        view.id === 'git' ? gitBadge : null
      )}
    {/each}
  {/if}

  {#if chatEntry}
    {#if folderPath}
      <div class="my-1 h-px w-5 bg-edge" aria-hidden="true"></div>
    {/if}
    <ChatRailItems controller={chatEntry.controller} {memoryBank} activeView={activeChatView}>
      {#snippet renderItem(
        view: ChatPanelView,
        label: string,
        status: ToneStatus | null,
        glyph: Snippet,
        badge: RailBadge | null
      )}
        {@render railItem(toRightPanelView(view), label, status, glyph, badge)}
      {/snippet}
    </ChatRailItems>
  {/if}

  {#if folderPath}
    <div class="mt-auto flex flex-col items-center gap-0.5">
      <NixApplet {folderPath} side="left" />
    </div>
  {/if}
</div>
