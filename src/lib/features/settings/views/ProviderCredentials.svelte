<!--
  @component
  ProviderCredentials — the shared credential actions (log in, set key, remove or log out) and
  their dialogs for the provider rows its children render.
-->

<script lang="ts" module>
  import type { LoginRequest as Login } from '$lib/features/accounts/providers'
  import type { AxoProvider as Provider } from '$lib/types/backend'

  export interface CredentialsApi {
    /** Starts setting up a provider: logs in when it offers that, else asks for a key. */
    setUp: (provider: Provider) => void
    /** Runs a login that no provider row offers, such as a pi sign-in. */
    login: (request: Login) => void
    /** Disabled, or an action or its dialog is in progress. */
    readonly active: boolean
  }
</script>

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
    children: Snippet<[actions: Snippet<[AxoProvider]>, credentials: CredentialsApi]>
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

  /** The one way a login starts; ignored while another action or dialog is active. */
  function startLogin(request: LoginRequest) {
    if (active) return
    error = null
    loginRequest = request
  }

  function startKey(provider: AxoProvider) {
    if (active) return
    error = null
    keyProvider = provider
  }

  const credentials: CredentialsApi = {
    setUp: (provider) => {
      if (provider.actions.login) startLogin(providerLoginRequest(provider, scopeFolder))
      else if (provider.actions.setKey) startKey(provider)
    },
    login: startLogin,
    get active() {
      return active
    }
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
      onclick={() => startLogin(providerLoginRequest(provider, scopeFolder))}>Log In</Button
    >
  {/if}
  {#if provider.actions.setKey}
    <Button size="xs" disabled={active} onclick={() => startKey(provider)}>
      {provider.source?.kind === 'apiKey' ? 'Update Key' : 'Add Key'}
    </Button>
  {/if}
  {#if provider.actions.logout}
    <Button size="xs" disabled={active} onclick={() => remove(provider)}>{removeLabel(provider)}</Button>
  {/if}
{/snippet}

{@render children(actions, credentials)}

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
