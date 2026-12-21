<!--
  @component
  TitleField — a chat's title as text that turns into an input when clicked.

  @param title - the chat's own title; null shows `placeholder` muted
  @param locked - shows the title without offering to rename it
  @param onCommit - Enter commits the trimmed text, or null when it was cleared; Escape and blur cancel
-->
<script lang="ts" module>
  import { tv, type VariantProps } from 'tailwind-variants'

  export const titleFieldVariants = tv({
    slots: {
      input: '-ms-1.5 min-w-0 flex-1 px-1.5 py-0',
      text: 'h-auto max-w-full min-w-0 justify-start p-0'
    },
    variants: {
      size: {
        sm: { input: 'h-5.5 text-sm', text: 'text-sm font-normal' },
        base: { input: 'h-7 text-base font-semibold', text: 'text-base font-semibold' }
      }
    },
    defaultVariants: { size: 'sm' }
  })

  export type TitleFieldSize = VariantProps<typeof titleFieldVariants>['size']
</script>

<script lang="ts">
  import { Button } from '$lib/components/ui/button'
  import { Input } from '$lib/components/ui/input'
  import { cn } from '$lib/utils/cn'

  let {
    title,
    placeholder,
    locked = false,
    size,
    class: className,
    onCommit
  }: {
    title: string | null
    placeholder: string
    locked?: boolean
    size?: TitleFieldSize
    class?: string
    onCommit: (title: string | null) => void
  } = $props()

  const styles = $derived(titleFieldVariants({ size }))
  // The text being edited; null while the title shows as text.
  let editing = $state<string | null>(null)

  function commit() {
    if (editing === null) return
    const next = editing.trim() || null
    editing = null
    if (next !== title) onCommit(next)
  }
</script>

<div data-slot="title-field" class={cn('flex min-w-0 flex-1 items-center', className)}>
  {#if editing !== null}
    <!-- svelte-ignore a11y_autofocus — the input replaces the title the user just clicked -->
    <Input
      bind:value={editing}
      aria-label="Chat title"
      placeholder="Clear to use the first message"
      class={styles.input()}
      autofocus
      onkeydown={(event) => {
        if (event.key === 'Enter') commit()
        else if (event.key === 'Escape') {
          // Escape here only leaves the field; it must not also stop the run.
          event.stopPropagation()
          editing = null
        }
      }}
      onblur={() => (editing = null)}
    />
  {:else}
    <Button
      variant="text"
      disabled={locked}
      class={cn(styles.text(), title ? 'text-fg' : 'text-muted', locked && 'disabled:opacity-100')}
      title={locked ? undefined : 'Rename'}
      onclick={() => (editing = title ?? '')}
    >
      <span class="truncate">{title ?? placeholder}</span>
    </Button>
  {/if}
</div>
