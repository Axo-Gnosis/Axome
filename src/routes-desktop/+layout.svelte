<script lang="ts">
  import '../app.css'
  import { installPlatform } from '$lib/platform'
  import { desktopPlatform } from '$lib/platform/desktop'
  import { registerHostTransport } from '$lib/api/transport'
  import { onDestroy } from 'svelte'
  import { desktopCarrier } from '$lib/api/carrier.desktop'
  import { createHostClient } from '$lib/api/client'
  import { createHostRecovery } from '$lib/features/app-shell/recovery'
  import AppShell from '$lib/features/app-shell/AppShell.svelte'
  import ServiceGate from '$lib/features/app-shell/ServiceGate.svelte'
  import type { Snippet } from 'svelte'

  installPlatform(desktopPlatform)
  const recovery = createHostRecovery()
  const client = createHostClient(desktopCarrier, recovery)
  registerHostTransport(client)
  onDestroy(() => {
    recovery.dispose()
    client.dispose()
  })

  let { children }: { children: Snippet } = $props()
</script>

<ServiceGate ready={client.ready}>
  <AppShell>{@render children()}</AppShell>
</ServiceGate>
