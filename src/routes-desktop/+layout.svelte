<script lang="ts">
  import '../app.css'
  import { installPlatform } from '$lib/platform'
  import { desktopPlatform } from '$lib/platform/desktop'
  import { registerHostTransport } from '$lib/api/transport'
  import { desktopHostTransport } from '$lib/api/transport.desktop'
  import AppShell from '$lib/features/app-shell/AppShell.svelte'
  import ServiceGate from '$lib/features/app-shell/ServiceGate.svelte'
  import type { Snippet } from 'svelte'

  installPlatform(desktopPlatform)
  registerHostTransport(desktopHostTransport)

  let { children }: { children: Snippet } = $props()
</script>

<ServiceGate>
  <AppShell>{@render children()}</AppShell>
</ServiceGate>
