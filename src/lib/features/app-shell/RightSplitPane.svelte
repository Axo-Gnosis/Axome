<!--
  @component
  RightSplitPane — per-project split pane showing open TextTab and DiffTab surfaces.
-->

<script lang="ts">
  import { TabButton, TabStrip } from '$lib/components/ui/tab-strip'
  import {
    getActiveRightTab,
    getRightTabs,
    promoteRightTab,
    setActiveRightTab
  } from '$lib/features/workbench/rightPane.svelte'
  import { closeRightTabWithChecks } from '$lib/features/workbench/actions.svelte'
  import type { RightTab } from '$lib/features/workbench/model'
  import TextSurface from '$lib/features/workbench/surfaces/text/TextSurface.svelte'
  import DiffSurface from '$lib/features/workbench/surfaces/diff/DiffSurface.svelte'
  import { getDiffTabTitle } from '$lib/features/workbench/surfaces/diff/service.svelte'
  import { getTextTabTitle } from '$lib/features/workbench/surfaces/text/buffers.svelte'
  import FileIcon from '$lib/icons/FileIcon.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import { cn } from '$lib/utils/cn'
  import { FileDiffIcon } from '@hugeicons/core-free-icons'

  let tabs = $derived(getRightTabs())
  let activeTab = $derived(getActiveRightTab())

  function tabTitle(tab: RightTab): string {
    return tab.kind === 'text' ? getTextTabTitle(tab) : getDiffTabTitle(tab)
  }
</script>

<div data-slot="right-split-pane" class="flex min-h-0 min-w-0 flex-1 flex-col bg-ground">
  <!-- Per-project right-pane tab bar -->
  <div class="flex h-8 shrink-0 items-stretch border-b border-edge bg-surface select-none">
    <TabStrip ariaLabel="Open files and diffs" class="gap-0">
      {#each tabs as tab (tab.id)}
        {@const title = tabTitle(tab)}
        <TabButton
          active={activeTab?.id === tab.id}
          data-tab-id={tab.id}
          title="{tab.folderPath} — {title}"
          onclick={() => setActiveRightTab(tab.id)}
          ondblclick={() => {
            if (tab.temporary) promoteRightTab(tab.id)
          }}
          onauxclick={(e) => {
            if (e.button === 1) {
              e.preventDefault()
              void closeRightTabWithChecks(tab.id)
            }
          }}
          onClose={() => void closeRightTabWithChecks(tab.id)}
        >
          {#snippet leading()}
            {#if tab.kind === 'diff'}
              <Icon icon={FileDiffIcon} size={13} class="shrink-0 text-accent" />
            {:else}
              <FileIcon filename={tab.filePath ?? tab.fileName} size={13} />
            {/if}
          {/snippet}
          <span
            class={cn(
              'max-w-[140px] overflow-hidden [mask-image:linear-gradient(to_right,black_118px,transparent_140px)] whitespace-nowrap',
              tab.temporary && 'italic'
            )}
          >
            {title}
          </span>
        </TabButton>
      {/each}
    </TabStrip>
  </div>

  <!-- Active right-pane surface -->
  <div class="relative flex min-h-0 flex-1 flex-col overflow-hidden">
    {#if activeTab?.kind === 'text'}
      <TextSurface tab={activeTab} folderPath={activeTab.folderPath} />
    {:else if activeTab?.kind === 'diff'}
      <DiffSurface tab={activeTab} folderPath={activeTab.folderPath} />
    {/if}
  </div>
</div>
