<!--
  @component
  AddProviderDialog — a searchable palette of every way to add a provider: accounts to
  sign in to, each provider and method pi can sign in to (while pi runs), then providers
  that take an API key. Choosing a row starts its sign-in or key dialog.
-->

<script lang="ts">
  import { backend } from '$lib/api/backend'
  import * as Command from '$lib/components/ui/command'
  import { PaletteDialog, PaletteFooter } from '$lib/components/ui/command'
  import { Spinner } from '$lib/components/ui/progress'
  import { accountSubtitle, isAccount, providerLabel, type LoginRequest } from '$lib/features/accounts/providers'
  import Icon from '$lib/icons/Icon.svelte'
  import type { AxoPiCredentials, AxoPiMethod, AxoPiSignInOption, AxoProvider } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { splitTokens } from '$lib/utils/queryTokens'
  import { CheckIcon } from '@hugeicons/core-free-icons'

  let {
    open,
    providers,
    host,
    pi,
    piCredentials,
    piSignedIn,
    onPick,
    onPiChoose,
    onClose
  }: {
    open: boolean
    /** Providers that are not set up. */
    providers: AxoProvider[]
    host: string | null
    /** pi is running, so its providers are listed. */
    pi: boolean
    /** pi's credential mode; a change reloads its options. */
    piCredentials: AxoPiCredentials
    /** pi provider ids (no `pi-` prefix) that already have an account. */
    piSignedIn: ReadonlySet<string>
    onPick: (provider: AxoProvider) => void
    onPiChoose: (request: LoginRequest) => void
    onClose: () => void
  } = $props()

  interface PiRow {
    key: string
    provider: string
    name: string
    method: AxoPiMethod
    label: string
  }

  let search = $state('')
  let piOptions = $state<AxoPiSignInOption[] | null>(null)
  let piError = $state<string | null>(null)

  const accounts = $derived(providers.filter((provider) => isAccount(provider) && provider.actions.login))
  const keyed = $derived(providers.filter((provider) => !accounts.includes(provider) && provider.actions.setKey))
  // One row per provider and method, so every way in is one keystroke away.
  const piRows = $derived<PiRow[]>(
    (pi ? (piOptions ?? []) : []).flatMap((option) =>
      option.methods.map((method) => ({
        key: `pi:${option.provider}:${method.method}`,
        provider: option.provider,
        name: option.name,
        method: method.method,
        label: method.label
      }))
    )
  )

  // pi's sign-in state sits outside the listbox so filtering never hides it.
  const piLoading = $derived(pi && piOptions === null && piError === null)

  // A fresh search per opening; a pi restart or host change while open keeps the query.
  $effect(() => {
    if (open) search = ''
  })

  $effect(() => {
    if (!open || !pi) return
    const owner = host
    void piCredentials
    let live = true
    piOptions = null
    piError = null
    backend.axo.piSignInOptions(owner).then(
      (result) => {
        if (live)
          piOptions = [...result].sort((a, b) => a.name.localeCompare(b.name) || a.provider.localeCompare(b.provider))
      },
      (cause) => {
        if (live) piError = getErrorMessage(cause)
      }
    )
    // Late replies after close, a pi restart, or a host or mode change are dropped.
    return () => {
      live = false
    }
  })

  // Every typed word must appear in the row's name, id, method or key names; rows keep their order.
  function filter(value: string, query: string, keywords: string[] = []): number {
    const haystack = [value, ...keywords].join(' ').toLowerCase()
    return splitTokens(query.toLowerCase()).every((word) => haystack.includes(word)) ? 1 : 0
  }

  function pick(provider: AxoProvider) {
    onClose()
    onPick(provider)
  }

  function choosePi(row: PiRow) {
    const { provider, name, method } = row
    onClose()
    onPiChoose({
      title: `Sign In to ${name} via pi`,
      detail: null,
      start: (target) => backend.axo.piSignInStart(provider, method, target)
    })
  }
</script>

{#snippet row(provider: AxoProvider, right: string)}
  <Command.Item
    value={provider.id}
    keywords={[provider.name, provider.via ?? '', ...(provider.methods.key?.env ?? [])]}
    onSelect={() => pick(provider)}
  >
    <span class="min-w-0 truncate text-fg">{providerLabel(provider)}</span>
    {#if provider.id !== provider.name.toLowerCase()}
      <span class="shrink truncate font-mono text-xs text-subtle">{provider.id}</span>
    {/if}
    {#if provider.blockedBy.length > 0}<span class="shrink-0 text-xs text-warning">hidden</span>{/if}
    <span class="ml-auto shrink-0 text-xs text-muted">{right}</span>
  </Command.Item>
{/snippet}

<PaletteDialog
  {open}
  onOpenChange={(next) => {
    if (!next) onClose()
  }}
  label="Add Provider"
>
  <Command.Root label="Providers to add" {filter} loop class="min-h-0 overflow-visible rounded-none">
    <Command.Input aria-label="Search providers" placeholder="Search providers and pi accounts…" bind:value={search} />
    {#if pi}
      {#if piError !== null}
        <p role="alert" class="px-3 py-1.5 text-xs text-danger">Could not list pi providers: {piError}</p>
      {/if}
      <div role="status" class="text-xs text-muted">
        {#if piLoading}
          <p class="flex items-center gap-2 px-3 py-1.5"><Spinner size={11} /> Loading pi providers…</p>
        {:else if piOptions?.length === 0}
          <p class="px-3 py-1.5">pi offers no providers to sign in to.</p>
        {/if}
      </div>
    {/if}
    <Command.List class="max-h-[50vh]">
      {#if !piLoading}
        <Command.Empty>No provider matches.</Command.Empty>
      {/if}
      {#if accounts.length > 0}
        <Command.Group heading="Sign in to an account">
          {#each accounts as provider (provider.id)}
            {@render row(provider, accountSubtitle(provider.id) ?? 'Log In')}
          {/each}
        </Command.Group>
      {/if}
      {#if piRows.length > 0}
        <Command.Group heading="Sign in with pi">
          {#each piRows as option (option.key)}
            <Command.Item
              value={option.key}
              keywords={[option.name, option.provider, option.label, 'pi']}
              onSelect={() => choosePi(option)}
            >
              <span class="min-w-0 truncate text-fg">{option.name}</span>
              <span class="shrink-0 font-mono text-xs text-subtle">{option.provider}</span>
              <span class="ml-auto flex shrink-0 items-center gap-2 text-xs text-muted">
                {#if piSignedIn.has(option.provider)}
                  <span class="flex items-center gap-1 text-accent"
                    ><Icon icon={CheckIcon} size={12} class="text-accent" />Signed in</span
                  >
                {/if}
                {option.label}
              </span>
            </Command.Item>
          {/each}
        </Command.Group>
      {/if}
      {#if keyed.length > 0}
        <Command.Group heading="Add an API key">
          {#each keyed as provider (provider.id)}
            {@render row(provider, `${provider.models} ${provider.models === 1 ? 'model' : 'models'}`)}
          {/each}
        </Command.Group>
      {/if}
    </Command.List>
  </Command.Root>
  <PaletteFooter hints={[{ keys: ['↵'], label: 'add' }]} />
</PaletteDialog>
