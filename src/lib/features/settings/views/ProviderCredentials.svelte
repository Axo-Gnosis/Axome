<!--
  @component
  ProviderCredentials — the shared credential actions (log in, set key, remove or log out) and
  their dialogs for the provider rows its children render.
-->

<script lang="ts">
  import type { Snippet } from 'svelte'
  import { backend } from '$lib/api/backend'
  import { Button } from '$lib/components/ui/button'
  import {
    isReady,
    providerLabel,
    providerLoginRequest,
    removeLabel,
    type LoginRequest
  } from '$lib/features/accounts/providers'
  import { notify } from '$lib/features/notifications/state.svelte'
  import type { AxoProvider } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import ApiKeyDialog from './ApiKeyDialog.svelte'
  import ProviderLoginDialog from './ProviderLoginDialog.svelte'

  let {
    host,
    scopeFolder,
    disabled,
    onChanged,
    children
  }: {
    host: string | null
    scopeFolder: string | null
    disabled: boolean
    onChanged: () => void
    children: Snippet<[actions: Snippet<[AxoProvider]>]>
  } = $props()

  let keyProvider = $state<AxoProvider | null>(null)
  let loginRequest = $state<LoginRequest | null>(null)
  let key = $state('')
  let busy = $state(false)
  let error = $state<string | null>(null)
  const active = $derived(disabled || busy || keyProvider !== null || loginRequest !== null)

  function closeKey() {
    if (busy) return
    keyProvider = null
    key = ''
    error = null
  }

  async function saveKey() {
    if (disabled || !keyProvider || !key.trim() || busy) return
    busy = true
    error = null
    try {
      await backend.axo.setProviderKey(keyProvider.id, key, scopeFolder, host)
      onChanged()
    } catch (cause) {
      error = getErrorMessage(cause)
      return
    } finally {
      busy = false
    }
    closeKey()
  }

  async function remove(provider: AxoProvider) {
    if (active) return
    busy = true
    try {
      await backend.axo.removeProvider(provider.id, scopeFolder, host)
    } catch (cause) {
      notify.error(`Could not sign out of ${providerLabel(provider)}`, getErrorMessage(cause))
    } finally {
      busy = false
      // Removal can fail after clearing stored credentials, so the row reloads either way.
      onChanged()
    }
  }
</script>

{#snippet actions(provider: AxoProvider)}
  {#if provider.actions.login}
    <Button
      size="xs"
      variant={isReady(provider) ? 'default' : 'accent'}
      disabled={active}
      onclick={() => {
        error = null
        loginRequest = providerLoginRequest(provider, scopeFolder)
      }}>Log In</Button
    >
  {/if}
  {#if provider.actions.setKey}
    <Button
      size="xs"
      disabled={active}
      onclick={() => {
        error = null
        keyProvider = provider
      }}
    >
      {provider.source?.kind === 'apiKey' ? 'Update Key' : 'Add Key'}
    </Button>
  {/if}
  {#if provider.actions.logout}
    <Button size="xs" disabled={active} onclick={() => remove(provider)}>{removeLabel(provider)}</Button>
  {/if}
{/snippet}

{@render children(actions)}

<ApiKeyDialog
  open={keyProvider !== null}
  title={keyProvider ? `Set Key · ${providerLabel(keyProvider)}` : 'Set Key'}
  bind:key
  {busy}
  {disabled}
  {error}
  onSave={saveKey}
  onClose={closeKey}
/>
<ProviderLoginDialog bind:request={loginRequest} {host} {disabled} onDone={onChanged} />
