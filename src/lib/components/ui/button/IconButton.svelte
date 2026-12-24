<!--
  @component
  IconButton — icon-only ghost button with optional tooltip.

  Sizes:
    - size="sm" (default) — 20×20, for dense sidebars and rows.
    - size="md" — 28×28, for titlebar, activity bar, window controls.

  `tone="danger"` swaps hover to the danger palette — used for the
  window-close button. Non-danger instances stay on the accent hover.

  `active={true}` pins the hover treatment permanently — used for
  toggle-style buttons (activity bar view selector, toolbar pins, etc.).
  Consumers layer any extra active-marker chrome (e.g. the accent
  rail line) on top as a sibling element.

  `tooltip` is optional. Most icon buttons should have one — when a
  tooltip is supplied it also drives `aria-label`. Omit only when the
  button lives inside another tooltip (CommitTooltip's copy-hash) or
  a11y is covered by a nearby label; in that case pass `ariaLabel`.
-->

<script lang="ts" module>
  import { tv, type VariantProps } from 'tailwind-variants'

  // Shared chrome for any square icon button — whether rendered as a
  // `<button>` via this primitive or composed into a bits-ui trigger
  // slot (DropdownMenu.Trigger, Popover.Trigger, Tooltip.Trigger) that
  // needs the class string rather than a nested element.
  export const iconButtonVariants = tv({
    base: 'inline-flex items-center justify-center rounded-lg bg-transparent border-none text-muted cursor-pointer transition-colors hover:bg-surface hover:text-bright focus-visible:shadow-focus-ring focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50',
    variants: {
      size: {
        sm: 'w-5 h-5 p-0',
        md: 'w-7 h-7 p-0'
      },
      tone: {
        default: '',
        danger: 'hover:bg-danger/15 hover:text-danger-bright'
      },
      active: {
        true: 'bg-surface text-bright hover:bg-surface hover:text-bright',
        false: ''
      }
    },
    defaultVariants: {
      size: 'sm',
      tone: 'default',
      active: false
    }
  })

  export type IconButtonSize = VariantProps<typeof iconButtonVariants>['size']
  export type IconButtonTone = VariantProps<typeof iconButtonVariants>['tone']
</script>

<script lang="ts">
  // Direct imports, not the tooltip barrel: it re-exports InfoTooltip, which imports this file.
  import { Tooltip } from 'bits-ui'
  import TooltipContent from '../tooltip/TooltipContent.svelte'
  import { cn } from '$lib/utils/cn'
  import type { Snippet } from 'svelte'
  import type { HTMLButtonAttributes } from 'svelte/elements'

  let {
    tooltip,
    disabledTooltip,
    tooltipDisabled = false,
    ariaLabel,
    shortcut,
    tooltipSide = 'bottom' as const,
    size = 'sm' as IconButtonSize,
    tone = 'default' as IconButtonTone,
    active,
    class: className,
    children,
    onclick,
    disabled = false,
    ...rest
  }: Pick<HTMLButtonAttributes, 'aria-expanded' | 'aria-haspopup' | 'aria-controls'> & {
    [key: `data-${string}`]: string | undefined
    tooltip?: string
    disabledTooltip?: string
    tooltipDisabled?: boolean
    ariaLabel?: string
    shortcut?: string
    tooltipSide?: 'top' | 'right' | 'bottom' | 'left'
    size?: IconButtonSize
    tone?: IconButtonTone
    active?: boolean
    class?: string
    children?: Snippet
    onclick?: (e: MouseEvent) => void
    disabled?: boolean
  } = $props()

  const classes = $derived(cn(iconButtonVariants({ size, tone, active }), className))
  // Omit missing labels and toggle state; explicit active=false remains announced.
  const label = $derived(ariaLabel ?? tooltip)
</script>

{#if disabled && disabledTooltip}
  <Tooltip.Root disabled={tooltipDisabled}>
    <Tooltip.Trigger>
      {#snippet child({ props })}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex: focusable so keyboard users can open the tooltip -->
        <span {...props} tabindex="0" aria-label={label} class="inline-flex shrink-0 cursor-not-allowed">
          <button type="button" class={classes} aria-label={label} aria-pressed={active} {onclick} {disabled} {...rest}>
            {#if children}{@render children()}{/if}
          </button>
        </span>
      {/snippet}
    </Tooltip.Trigger>
    <TooltipContent side={tooltipSide}>
      <span>{disabledTooltip}</span>
    </TooltipContent>
  </Tooltip.Root>
{:else if tooltip}
  <Tooltip.Root disabled={tooltipDisabled}>
    <Tooltip.Trigger class={classes} aria-label={label} aria-pressed={active} {onclick} {disabled} {...rest}>
      {#if children}{@render children()}{/if}
    </Tooltip.Trigger>
    <TooltipContent side={tooltipSide}>
      <span>{tooltip}</span>
      {#if shortcut}
        <kbd class="ml-2 font-mono text-xs text-subtle">{shortcut}</kbd>
      {/if}
    </TooltipContent>
  </Tooltip.Root>
{:else}
  <button type="button" class={classes} aria-label={label} aria-pressed={active} {onclick} {disabled} {...rest}>
    {#if children}{@render children()}{/if}
  </button>
{/if}
