<!--
  @component
  ResizablePane. paneforge's Pane, optionally with a `header` row above its body. A `collapsible`
  pane folds down to just that header: by its toggle, by dragging it under half its `minSize`, or by
  setting `collapsed`. Expanding returns it to its last open size (`defaultSize` at first).
-->

<script lang="ts">
  import { untrack, type Snippet } from 'svelte'
  import { Pane, type PaneProps } from 'paneforge'
  import { cn } from '$lib/utils/cn'

  let {
    collapsible = false,
    collapsed = $bindable(false),
    defaultSize,
    header,
    class: className,
    children,
    ...rest
  }: Omit<PaneProps, 'collapsible' | 'collapsedSize' | 'onCollapse' | 'onExpand' | 'onResize' | 'children'> & {
    collapsible?: boolean
    /** A collapsible pane showing only its header; starting true opens it collapsed. */
    collapsed?: boolean
    /** Stays visible when collapsed; `toggle` folds and unfolds the pane. */
    header?: Snippet<[{ collapsed: boolean; toggle: () => void }]>
    class?: string
    children?: Snippet
  } = $props()

  let pane = $state<ReturnType<typeof Pane>>()
  // Where expanding returns to.
  let openSize = untrack(() => defaultSize)

  function toggle() {
    collapsed = !collapsed
  }

  $effect(() => {
    // Before the group's first layout the pane has no size; `defaultSize` already starts it folded.
    if (!pane || !collapsible || typeof pane.getSize() !== 'number' || collapsed === pane.isCollapsed()) return
    if (collapsed) pane.collapse()
    else pane.resize(openSize ?? pane.getSize())
  })
</script>

<Pane
  bind:this={pane}
  {...rest}
  {collapsible}
  collapsedSize={0}
  defaultSize={collapsible && collapsed ? 0 : defaultSize}
  onCollapse={() => (collapsed = true)}
  onExpand={() => (collapsed = false)}
  onResize={(size) => {
    if (size > 0) openSize = size
  }}
  class={cn(
    header && 'flex flex-col',
    // Collapsed, the pane is as tall (or wide) as the header left in it.
    'in-data-[direction=horizontal]:data-collapsed:min-w-min in-data-[direction=vertical]:data-collapsed:min-h-min',
    className
  )}
>
  {#if header}
    {@render header({ collapsed: collapsible && collapsed, toggle })}
    {#if !(collapsible && collapsed)}
      <div class="min-h-0 flex-1">{@render children?.()}</div>
    {/if}
  {:else}
    {@render children?.()}
  {/if}
</Pane>
