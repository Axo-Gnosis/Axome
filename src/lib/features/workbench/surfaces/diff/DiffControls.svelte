<script lang="ts">
  import { Button, IconButton } from '$lib/components/ui/button'
  import { Separator } from '$lib/components/ui/separator'
  import * as Tabs from '$lib/components/ui/tabs'
  import { ChevronsDownUpIcon, UnfoldMoreIcon } from '@hugeicons/core-free-icons'
  import Icon from '$lib/icons/Icon.svelte'

  let {
    sideBySide = $bindable(),
    wrap = $bindable(),
    anyExpanded = false,
    onToggleAll
  }: {
    sideBySide: boolean
    wrap: boolean
    anyExpanded?: boolean
    onToggleAll?: () => void
  } = $props()
</script>

<div class="flex shrink-0 items-center gap-1.5">
  <div class="max-md:hidden">
    <Tabs.Root
      value={sideBySide ? 'split' : 'unified'}
      onValueChange={(v) => {
        sideBySide = v === 'split'
      }}
    >
      <Tabs.List>
        <Tabs.Trigger value="unified">Unified</Tabs.Trigger>
        <Tabs.Trigger value="split">Split</Tabs.Trigger>
      </Tabs.List>
    </Tabs.Root>
  </div>

  <!-- Expand / collapse every file's row body. -->
  {#if onToggleAll}
    <IconButton tooltip={anyExpanded ? 'Collapse all files' : 'Expand all files'} onclick={onToggleAll}>
      {#if anyExpanded}
        <Icon icon={ChevronsDownUpIcon} size={14} />
      {:else}
        <Icon icon={UnfoldMoreIcon} size={14} />
      {/if}
    </IconButton>
  {/if}

  <Separator orientation="vertical" class="mx-0.5 h-4" />

  <Button variant={wrap ? 'accent' : 'ghost'} size="xs" onclick={() => (wrap = !wrap)} aria-pressed={wrap}>Wrap</Button>
</div>
