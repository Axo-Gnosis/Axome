<!--
  @component
  ResizeDivider. 1px drag divider for resizing an adjacent panel. The
  visible line stays thin while a before: pseudo-element extends the
  grab area to a comfortable hit target. `onResizeStart` fires on grab
  so callers can cache layout reads once; `onResize` fires per pointer
  move with the live event and owns the size math. `onResizeEnd` fires
  once on release, cancel or removal.
-->

<script lang="ts" module>
  import { tv, type VariantProps } from 'tailwind-variants'

  export const resizeDividerVariants = tv({
    base: 'relative z-10 shrink-0 touch-none bg-edge transition-colors before:absolute hover:bg-accent/40',
    variants: {
      direction: {
        col: 'w-px cursor-col-resize before:inset-y-0 before:-inset-x-1.5',
        row: 'h-px cursor-row-resize before:inset-x-0 before:-inset-y-1.5'
      }
    },
    defaultVariants: {
      direction: 'col'
    }
  })

  export type ResizeDividerDirection = NonNullable<VariantProps<typeof resizeDividerVariants>['direction']>

  // All dividers in the workbench share the body's cursor and selection styles.
  let dragging = $state(false)

  export function isAnyResizeDragging(): boolean {
    return dragging
  }
</script>

<script lang="ts">
  import { cn } from '$lib/utils/cn'

  let {
    direction = 'col' as ResizeDividerDirection,
    onResizeStart,
    onResize,
    onResizeEnd,
    class: className,
    ...rest
  }: {
    direction?: ResizeDividerDirection
    onResizeStart?: (e: PointerEvent) => void
    onResize: (e: PointerEvent) => void
    onResizeEnd?: () => void
    class?: string
    [key: string]: unknown
  } = $props()

  function dragHandle(element: HTMLElement) {
    let finishDrag: (() => void) | undefined

    // Window listeners + pointer capture keep the drag alive across thin hit areas and iframes.
    function onPointerDown(e: PointerEvent) {
      if (e.button !== 0 || dragging) return
      e.preventDefault()
      dragging = true
      const { pointerId } = e
      try {
        element.setPointerCapture(pointerId)
      } catch {
        // Synthetic pointer events in tests or detached nodes may not be capturable.
      }
      const style = document.body.style
      const cursor = style.getPropertyValue('cursor')
      const cursorPriority = style.getPropertyPriority('cursor')
      const userSelect = style.getPropertyValue('user-select')
      const userSelectPriority = style.getPropertyPriority('user-select')
      style.cursor = direction === 'col' ? 'col-resize' : 'row-resize'
      style.userSelect = 'none'

      function onMove(event: PointerEvent) {
        if (event.pointerId === pointerId) onResize(event)
      }

      function onEnd(event: PointerEvent) {
        if (event.pointerId === pointerId) finishDrag?.()
      }

      function onBlur() {
        finishDrag?.()
      }

      finishDrag = () => {
        finishDrag = undefined
        dragging = false
        try {
          if (element.hasPointerCapture(pointerId)) element.releasePointerCapture(pointerId)
        } catch {
          // Already released or detached.
        }
        window.removeEventListener('pointermove', onMove)
        window.removeEventListener('pointerup', onEnd)
        window.removeEventListener('pointercancel', onEnd)
        window.removeEventListener('blur', onBlur)
        style.setProperty('cursor', cursor, cursorPriority)
        style.setProperty('user-select', userSelect, userSelectPriority)
        onResizeEnd?.()
      }
      window.addEventListener('pointermove', onMove)
      window.addEventListener('pointerup', onEnd)
      window.addEventListener('pointercancel', onEnd)
      window.addEventListener('blur', onBlur)
      onResizeStart?.(e)
    }

    element.addEventListener('pointerdown', onPointerDown)
    return () => {
      element.removeEventListener('pointerdown', onPointerDown)
      finishDrag?.()
    }
  }
</script>

<div
  data-slot="resize-divider"
  class={cn(resizeDividerVariants({ direction }), className)}
  role="separator"
  aria-orientation={direction === 'col' ? 'vertical' : 'horizontal'}
  {@attach dragHandle}
  {...rest}
></div>
