<!--
  @component
  AxomeLogo — live theme-adaptive 3D isometric Axome beetle (H3A).
  Colors follow `--logo-*` CSS variables derived in OKLCH by `src/lib/features/theme/derive.ts`,
  with Default Dark brand hex fallbacks for pre-hydration frames.
-->

<script lang="ts">
  import { cn } from '$lib/utils/cn'

  let {
    class: className,
    label
  }: {
    class?: string
    label?: string
  } = $props()
</script>

<svg
  xmlns="http://www.w3.org/2000/svg"
  viewBox="20 25 216 206"
  class={cn('inline-block shrink-0', className)}
  role={label ? 'img' : undefined}
  aria-label={label}
  aria-hidden={label ? undefined : 'true'}
>
  <path d="M190.71 130.5L209.14 141.14L209.14 177.67L190.71 167.03Z" fill="var(--logo-leg-front, #544a47)" />
  <path d="M209.14 141.14L234 126.79L234 163.32L209.14 177.67Z" fill="var(--logo-body-right, #2f2623)" />
  <path d="M146.57 155.98L165.01 166.62L165.01 203.15L146.57 192.51Z" fill="var(--logo-leg-front, #544a47)" />
  <path d="M165.01 166.62L189.87 152.27L189.87 188.8L165.01 203.15Z" fill="var(--logo-body-right, #2f2623)" />
  <path d="M102.44 181.46L120.88 192.1L120.88 228.63L102.44 217.98Z" fill="var(--logo-leg-front, #544a47)" />
  <path d="M120.88 192.1L145.74 177.75L145.74 214.28L120.88 228.63Z" fill="var(--logo-body-right, #2f2623)" />
  <path d="M28.7 115.42L141.83 50.11L234 103.33L120.88 168.64Z" fill="var(--logo-lower-top, #b38679)" />
  <path d="M28.7 115.42L120.88 168.64L120.88 192.83L28.7 139.61Z" fill="var(--logo-lower-front, #d1a699)" />
  <path d="M120.88 168.64L234 103.33L234 127.52L120.88 192.83Z" fill="var(--logo-lower-right, #ae7f72)" />
  <path d="M35.83 106.71L141.83 45.51L226.88 94.62L120.88 155.82Z" fill="var(--logo-body-trench, #221a18)" />
  <path d="M35.83 106.71L120.88 155.82L120.88 164.91L35.83 115.81Z" fill="var(--logo-body-front, #463c39)" />
  <path d="M120.88 155.82L226.88 94.62L226.88 103.71L120.88 164.91Z" fill="var(--logo-body-right, #2f2623)" />
  <path d="M28.7 92.68L141.83 27.37L181.21 50.11L68.09 115.42Z" fill="var(--logo-wing-top, #ffb59f)" />
  <path d="M28.7 92.68L68.09 115.42L68.09 129.94L28.7 107.2Z" fill="var(--logo-wing-front, #ffcabb)" />
  <path d="M68.09 115.42L181.21 50.11L181.21 64.62L68.09 129.94Z" fill="var(--logo-wing-inner, #cd8670)" />
  <path d="M81.49 123.16L194.62 57.85L234 80.59L120.88 145.9Z" fill="var(--logo-wing-top, #ffb59f)" />
  <path d="M81.49 123.16L120.88 145.9L120.88 160.41L81.49 137.68Z" fill="var(--logo-wing-front, #ffcabb)" />
  <path d="M120.88 145.9L234 80.59L234 95.1L120.88 160.41Z" fill="var(--logo-wing-right, #e79a84)" />
  <path d="M22 133.32L46.3 119.29L103.28 152.19L78.98 166.22Z" fill="var(--logo-head-top, #4c423f)" />
  <path d="M22 133.32L78.98 166.22L78.98 216.53L22 183.64Z" fill="var(--logo-head-front, #655a57)" />
  <path d="M78.98 166.22L103.28 152.19L103.28 202.5L78.98 216.53Z" fill="var(--logo-head-right, #362d2a)" />
</svg>
