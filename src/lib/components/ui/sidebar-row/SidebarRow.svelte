<!--
  @component
  Sidebar rows separate behavior, density and tone. The exported recipe also
  supports composed native controls. `on` chooses the backing surface; hover
  steps up one level only for interactive rows.
  Disclosure state stays caller-owned. `content` associates an expanded region
  with its trigger, while `actions` always renders sibling controls.
-->
<script lang="ts" module>
  import { cubicOut } from 'svelte/easing'
  import { slide, type TransitionConfig } from 'svelte/transition'
  import { tv, type VariantProps } from 'tailwind-variants'

  export const sidebarRowVariants = tv({
    base: 'flex w-full items-center gap-1.5 px-2.5 text-left text-sm',
    variants: {
      behavior: {
        display: '',
        action: 'focus-visible:shadow-focus-ring focus-visible:outline-none',
        disclosure: 'focus-visible:shadow-focus-ring focus-visible:outline-none'
      },
      density: {
        compact: 'h-6',
        normal: 'h-7'
      },
      tone: {
        default: '',
        muted: 'text-muted'
      },
      on: {
        ground: '',
        surface: ''
      },
      divider: {
        true: 'border-t border-edge/30',
        false: ''
      },
      pressed: {
        true: 'bg-fg/10',
        false: ''
      }
    },
    compoundVariants: [
      { behavior: ['action', 'disclosure'], on: 'ground', class: 'hover:bg-surface' },
      { behavior: ['action', 'disclosure'], on: 'surface', class: 'hover:bg-fg/8' },
      { behavior: ['action', 'disclosure'], tone: 'muted', class: 'hover:text-bright' }
    ],
    defaultVariants: {
      behavior: 'action',
      density: 'normal',
      tone: 'default',
      on: 'ground',
      divider: true,
      pressed: false
    }
  })

  // During Tab handoff neither button is focus-visible. display:none would drop the focus target.
  const rowActions = tv({
    slots: {
      wrapper: 'group/sidebar-row relative',
      controls:
        'pointer-events-none absolute flex shrink-0 items-center gap-0.5 opacity-0 group-hover/sidebar-row:pointer-events-auto group-hover/sidebar-row:opacity-100 group-has-[:focus-visible]/sidebar-row:pointer-events-auto group-has-[:focus-visible]/sidebar-row:opacity-100 touch:pointer-events-auto touch:opacity-100'
    },
    variants: {
      placement: {
        inline: {
          wrapper: 'pr-1',
          controls: 'end-1 group-hover/sidebar-row:static group-has-[:focus-visible]/sidebar-row:static touch:static'
        },
        'top-end': { controls: 'top-1 end-1.5' }
      }
    },
    defaultVariants: { placement: 'inline' }
  })

  export type SidebarRowActionPlacement = NonNullable<VariantProps<typeof rowActions>['placement']>

  /** The disclosure motion, shared so a row that grows with its region moves as one. */
  export function sidebarSlide(node: Element): TransitionConfig {
    const reduced = window.matchMedia('(prefers-reduced-motion: reduce)').matches
    return slide(node, { duration: reduced ? 0 : 160, easing: cubicOut })
  }

  export type SidebarRowBehavior = NonNullable<VariantProps<typeof sidebarRowVariants>['behavior']>
  export type SidebarRowDensity = NonNullable<VariantProps<typeof sidebarRowVariants>['density']>
  export type SidebarRowTone = NonNullable<VariantProps<typeof sidebarRowVariants>['tone']>
  export type SidebarRowOn = NonNullable<VariantProps<typeof sidebarRowVariants>['on']>
</script>

<script lang="ts">
  import { cn } from '$lib/utils/cn'
  import { treeIndent } from '$lib/components/ui/tree-indent'
  import type { Snippet } from 'svelte'
  import type { HTMLAttributes, HTMLButtonAttributes } from 'svelte/elements'

  const uid = $props.id()
  let {
    behavior = 'action',
    density = 'normal',
    tone = 'default',
    on = 'ground',
    expanded = false,
    pressed = false,
    divider = true,
    depth = 0,
    ref = $bindable<HTMLElement | null>(null),
    id,
    style: customStyle,
    class: className,
    children,
    actions,
    actionPlacement,
    content,
    ...rest
  }: HTMLAttributes<HTMLElement> &
    Pick<HTMLButtonAttributes, 'disabled'> & {
      behavior?: SidebarRowBehavior
      density?: SidebarRowDensity
      tone?: SidebarRowTone
      on?: SidebarRowOn
      expanded?: boolean
      pressed?: boolean
      divider?: boolean
      depth?: number
      ref?: HTMLElement | null
      children?: Snippet
      actions?: Snippet
      actionPlacement?: SidebarRowActionPlacement
      content?: Snippet
    } = $props()

  const interactive = $derived(behavior !== 'display')
  const associated = $derived(behavior === 'disclosure' && !!content)
  const triggerId = $derived(id ?? (associated ? `${uid}-trigger` : undefined))
  const style = $derived(`${depth > 0 ? `padding-left: ${treeIndent(depth)};` : ''}${customStyle ?? ''}`)
</script>

{#snippet rowBody()}
  {#if children}{@render children()}{/if}
{/snippet}

{#if actions}
  {@const placement = rowActions({ placement: actionPlacement })}
  <div
    bind:this={ref}
    data-slot="sidebar-row"
    class={cn(sidebarRowVariants({ behavior, density, tone, on, pressed, divider }), placement.wrapper(), className)}
    {style}
  >
    {#if interactive}
      <button
        type="button"
        id={triggerId}
        aria-expanded={behavior === 'disclosure' ? expanded : undefined}
        aria-controls={associated ? `${uid}-content` : undefined}
        class="flex h-full min-w-0 flex-1 cursor-pointer items-center gap-1.5 text-left focus-visible:shadow-focus-ring focus-visible:outline-none"
        {...rest}
      >
        {@render rowBody()}
      </button>
    {:else}
      <div {id} class="flex min-w-0 flex-1 items-center gap-1.5" {...rest}>
        {@render rowBody()}
      </div>
    {/if}
    <div class={placement.controls()}>
      {@render actions()}
    </div>
  </div>
{:else if interactive}
  <button
    bind:this={ref}
    type="button"
    id={triggerId}
    data-slot="sidebar-row"
    aria-expanded={behavior === 'disclosure' ? expanded : undefined}
    aria-controls={associated ? `${uid}-content` : undefined}
    class={cn(sidebarRowVariants({ behavior, density, tone, on, pressed, divider }), className)}
    {style}
    {...rest}
  >
    {@render rowBody()}
  </button>
{:else}
  <div
    bind:this={ref}
    {id}
    data-slot="sidebar-row"
    class={cn(sidebarRowVariants({ behavior, density, tone, on, pressed, divider }), className)}
    {style}
    {...rest}
  >
    {@render rowBody()}
  </div>
{/if}

{#if behavior === 'disclosure' && content && expanded}
  <div id={`${uid}-content`} role="region" aria-labelledby={triggerId} transition:sidebarSlide>
    {@render content()}
  </div>
{/if}
