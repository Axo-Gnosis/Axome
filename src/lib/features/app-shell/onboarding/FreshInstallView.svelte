<!--
  @component
  FreshInstallView — onboarding entry state shown when no saved projects exist.
-->
<script lang="ts">
  import { onMount } from 'svelte'
  import { backend } from '$lib/api/backend'
  import { Button } from '$lib/components/ui/button'
  import { Kbd, KbdGroup } from '$lib/components/ui/kbd'
  import { StatusDot } from '$lib/components/ui/status-dot'
  import { openBrowser } from '$lib/features/browser/state.svelte'
  import { getCommandShortcut } from '$lib/features/command-palette/shortcuts/registry.svelte'
  import { formatShortcutPart, splitShortcutSequence } from '$lib/features/command-palette/shortcuts/spec'
  import { openRemoteManager } from '$lib/features/remotes/actions'
  import { openSettingsPage } from '$lib/features/settings/dialog/actions'
  import appIconUrl from '$lib/assets/axome.svg?url'

  let hasReadyProvider = $state(false)
  const sidebarShortcut = $derived(splitShortcutSequence(getCommandShortcut('toggle-sidebar')))

  onMount(() => {
    let active = true
    void backend.axo
      .providers(null)
      .then((payload) => {
        if (!active) return
        hasReadyProvider = payload.providers.some((provider) => provider.status.kind === 'ready')
      })
      .catch(() => {})
    return () => {
      active = false
    }
  })
</script>

<div class="h-full overflow-y-auto bg-ground">
  <div class="mx-auto flex min-h-full max-w-xl flex-col justify-center gap-6 px-6 py-12">
    <header class="flex flex-col gap-3">
      <img src={appIconUrl} alt="" class="size-7.5 shrink-0" />
      <div class="flex flex-col gap-1.5">
        <h1 class="m-0 text-4xl font-medium tracking-tight text-bright">Axome</h1>
        <p class="m-0 text-base text-muted">
          Two things before axo can work: an account for it to think with, and a folder for it to work in.
        </p>
      </div>
    </header>

    <ol class="m-0 flex list-none flex-col gap-3 p-0">
      <li class="flex items-start gap-4 rounded-lg border border-edge bg-surface p-4">
        <span
          class={hasReadyProvider ? 'pt-0.5 font-mono text-sm text-success' : 'pt-0.5 font-mono text-sm text-accent'}
        >
          1
        </span>
        <div class="min-w-0 flex-1">
          <h2 class="m-0 text-md font-semibold text-bright">Sign in to a provider</h2>
          <p class="m-0 mt-1 text-sm text-muted">
            Use a Claude or ChatGPT subscription, or an API key. Usage limits show up in the sidebar once you are signed
            in.
          </p>
        </div>
        <div class="flex shrink-0 flex-col items-end gap-1.5">
          {#if hasReadyProvider}
            <div class="flex items-center gap-1.5 text-xs text-muted">
              <StatusDot tone="success" size="sm" />
              <span>Signed in</span>
            </div>
            <Button variant="default" size="sm" onclick={() => openSettingsPage('accounts')}>Manage</Button>
          {:else}
            <Button variant="accent" size="sm" onclick={() => openSettingsPage('accounts')}>Sign In</Button>
          {/if}
        </div>
      </li>

      <li class="flex items-start gap-4 rounded-lg border border-edge bg-surface p-4">
        <span class="pt-0.5 font-mono text-sm text-muted">2</span>
        <div class="min-w-0 flex-1">
          <h2 class="m-0 text-md font-semibold text-bright">Open a folder</h2>
          <p class="m-0 mt-1 text-sm text-muted">
            A local git repository becomes a project. Its chats, terminals, files and changes live with it.
          </p>
        </div>
        <div class="flex shrink-0 flex-col items-center gap-1.5">
          <Button variant="default" size="sm" onclick={() => openBrowser()}>Open Folder...</Button>
          <Button variant="text" size="xs" onclick={() => openRemoteManager()}>Pair a Server</Button>
        </div>
      </li>

      <li class="flex items-start gap-4 rounded-lg border border-dashed border-edge/70 bg-transparent p-4 text-muted">
        <span class="pt-0.5 font-mono text-sm text-muted">3</span>
        <div class="min-w-0 flex-1">
          <h2 class="m-0 text-md font-semibold text-fg">Start a chat</h2>
          <p class="m-0 mt-1 text-sm text-muted">Opens here once a folder is open.</p>
        </div>
      </li>
    </ol>

    <footer class="flex flex-wrap items-center gap-5 pt-1 text-sm text-muted">
      {#if sidebarShortcut.length > 0}
        <span class="inline-flex items-center gap-2">
          {#each sidebarShortcut as stroke, i (i)}
            {#if i > 0}<span class="text-2xs text-subtle">then</span>{/if}
            <KbdGroup>
              {#each stroke as key}
                <Kbd>{formatShortcutPart(key)}</Kbd>
              {/each}
            </KbdGroup>
          {/each}
          <span>Sidebar</span>
        </span>
      {/if}
      <span class="inline-flex items-center gap-2">
        <KbdGroup>
          <Kbd>Ctrl</Kbd>
          <Kbd>K</Kbd>
        </KbdGroup>
        <span>Command Palette</span>
      </span>
    </footer>
  </div>
</div>
