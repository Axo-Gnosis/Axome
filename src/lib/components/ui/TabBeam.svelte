<!--
  TabBeam: accent or custom-color glow for an active row or loading track.
  @param position - which edge to pin the beam to: 'top' (default) or 'left'.
-->
<script lang="ts" module>
  type BeamPosition = 'top' | 'left'

  const POSITION_CLASS: Record<BeamPosition, string> = {
    top: 'inset-x-0 top-0 h-[2px]',
    left: 'inset-y-0 left-0 w-[2px]'
  }
</script>

<script lang="ts">
  import { cn } from '$lib/utils/cn'

  let {
    position = 'top',
    color,
    class: className
  }: {
    position?: BeamPosition
    color?: string
    class?: string
  } = $props()

  const vertical = $derived(position === 'left')
</script>

<span
  class={cn('pointer-events-none absolute overflow-hidden', POSITION_CLASS[position], className)}
  aria-hidden="true"
>
  <span
    class="tab-beam-gradient"
    data-variant={color ? 'custom' : 'accent'}
    data-orientation={vertical ? 'vertical' : 'horizontal'}
    style={color ? `--beam-color: ${color};` : undefined}
  ></span>
</span>

<style>
  .tab-beam-gradient {
    position: absolute;
    inset: 0;
    background: var(--beam-base);
  }

  .tab-beam-gradient::after {
    content: '';
    position: absolute;
    top: 0;
    left: 0;
    width: 200%;
    height: 100%;
    background: linear-gradient(
      90deg,
      transparent 0%,
      var(--beam-dim) 20%,
      var(--beam-bright) 40%,
      var(--beam-peak) 50%,
      var(--beam-bright) 60%,
      var(--beam-dim) 80%,
      transparent 100%
    );
    animation: beam-sweep-x 3s ease-in-out infinite;
  }

  .tab-beam-gradient[data-orientation='vertical']::after {
    width: 100%;
    height: 200%;
    background: linear-gradient(
      180deg,
      transparent 0%,
      var(--beam-dim) 20%,
      var(--beam-bright) 40%,
      var(--beam-peak) 50%,
      var(--beam-bright) 60%,
      var(--beam-dim) 80%,
      transparent 100%
    );
    animation: beam-sweep-y 3s ease-in-out infinite;
  }

  /* -- Accent -- */
  .tab-beam-gradient[data-variant='accent'] {
    --beam-base: var(--color-accent);
    --beam-dim: var(--color-accent-dim);
    --beam-bright: var(--color-accent-bright);
    --beam-peak: var(--color-bright);
  }

  /* -- Custom color (e.g. project path color) -- */
  .tab-beam-gradient[data-variant='custom'] {
    --beam-base: var(--beam-color);
    --beam-dim: color-mix(in srgb, var(--beam-color) 60%, transparent);
    --beam-bright: color-mix(in srgb, var(--beam-color) 70%, var(--color-bright));
    --beam-peak: var(--color-bright);
  }

  @keyframes beam-sweep-x {
    0% {
      transform: translateX(-50%);
    }
    100% {
      transform: translateX(0%);
    }
  }

  @keyframes beam-sweep-y {
    0% {
      transform: translateY(-50%);
    }
    100% {
      transform: translateY(0%);
    }
  }
</style>
