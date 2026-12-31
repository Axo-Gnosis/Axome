<script lang="ts">
  import { DropdownMenu as DropdownMenuPrimitive } from 'bits-ui'
  import { cn } from '$lib/utils/cn'
  import { registerMenu } from '$lib/utils/menuRegistry.svelte'
  import { menuContentVariants } from '../menu-recipe'

  let {
    ref = $bindable(null),
    sideOffset = 4,
    class: className,
    ...rest
  }: DropdownMenuPrimitive.ContentProps = $props()

  $effect(() => {
    if (!ref) return
    return registerMenu(ref)
  })
</script>

<DropdownMenuPrimitive.Portal>
  <DropdownMenuPrimitive.Content
    bind:ref
    data-slot="dropdown-menu-content"
    {sideOffset}
    class={cn(menuContentVariants({ source: 'dropdown' }), className)}
    {...rest}
  />
</DropdownMenuPrimitive.Portal>
