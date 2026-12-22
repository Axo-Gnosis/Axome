<script lang="ts">
  import { onMount } from 'svelte'
  import { backend } from '$lib/api/backend'
  import { Badge } from '$lib/components/ui/badge'
  import { Button } from '$lib/components/ui/button'
  import ApiKeyDialog from './ApiKeyDialog.svelte'
  import { Input } from '$lib/components/ui/input'
  import { Select } from '$lib/components/ui/select'
  import { StatusDot } from '$lib/components/ui/status-dot'
  import { credentialSourceLabel } from '$lib/features/accounts/providers'
  import { SelectorPicker } from '$lib/features/chat/elements/model-picker'
  import { formatCount } from '$lib/features/chat/format'
  import { notify } from '$lib/features/notifications/state.svelte'
  import { axoModels, settingsRoles } from '$lib/features/settings/state/axo.svelte'
  import type { AxoSearchProviderStatus, AxoWebToolsStatusPayload } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import SettingGroup from '../dialog/SettingGroup.svelte'
  import SettingList from '../dialog/SettingList.svelte'
  import SettingListRow from '../dialog/SettingListRow.svelte'
  import SettingRow from '../dialog/SettingRow.svelte'
  import SettingsSection from '../dialog/SettingsSection.svelte'
  import AxoNumberRow from './AxoNumberRow.svelte'
  import AxoTextRow from './AxoTextRow.svelte'
  import AxoToggleRow from './AxoToggleRow.svelte'
  import AxoChoiceRow from './AxoChoiceRow.svelte'
  import { createAxoFields } from './axoFields.svelte'

  const fields = createAxoFields()
  let settings = $derived(fields.settings)
  const available = axoModels(fields.host)
  let roles = $derived(settingsRoles(settings?.modelRoles, settings?.defaultModel))
  let agentName = $state('')
  let agentSelector = $state('')

  let webStatus = $state<AxoWebToolsStatusPayload | null>(null)
  let webBusy = $state(false)
  let keyTarget = $state<AxoSearchProviderStatus | null>(null)
  let keyValue = $state('')

  async function refreshWebStatus() {
    try {
      webStatus = await backend.axo.webToolsStatus(fields.host)
    } catch (error) {
      notify.error('Load web tools status failed', getErrorMessage(error))
    }
  }

  onMount(() => {
    void refreshWebStatus()
  })

  async function runWebAction(action: () => Promise<void>) {
    webBusy = true
    try {
      await action()
      await refreshWebStatus()
    } catch (error) {
      notify.error('Web tools action failed', getErrorMessage(error))
    } finally {
      webBusy = false
    }
  }

  function saveSearchKey() {
    if (!keyTarget || !keyValue.trim()) return
    const id = keyTarget.id
    const key = keyValue.trim()
    void runWebAction(async () => {
      await backend.axo.setSearchKey(id, key, fields.host)
      keyTarget = null
      keyValue = ''
    })
  }

  function removeSearchKey(id: string) {
    void runWebAction(() => backend.axo.removeSearchKey(id, fields.host))
  }

  function refreshDocs(source: string | null) {
    void runWebAction(() => backend.axo.refreshDocs(source, fields.host))
  }

  function removeDocs(source: string | null) {
    void runWebAction(() => backend.axo.removeDocs(source, fields.host))
  }

  function searchSourceLabel(provider: AxoSearchProviderStatus): string {
    const { source } = provider
    if (source === null) return provider.requiresKey || !provider.configured ? 'Not configured' : 'Keyless default'
    if (source.kind === 'config') return 'Configured'
    if (source.kind === 'env') return `Env: ${source.name}`
    return credentialSourceLabel(source)
  }

  function formatBytes(bytes: number): string {
    if (bytes < 1024) return `${bytes} B`
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`
  }

  // LISTS //

  // In-progress text in each list's add input, keyed by serialized setting path.
  let newItems = $state<Record<string, string>>({})

  function addItem(path: string[], saved: string[] | undefined) {
    const key = JSON.stringify(path)
    const item = (newItems[key] ?? '').trim()
    const current = fields.draft(path, saved ?? [])
    if (!item || current.includes(item)) return
    const next = [...current, item]
    fields.save(path, next, next)
    newItems[key] = ''
  }

  // SEARCH ORDER //

  const SEARCH_ORDER = ['webSearch', 'providers']
  let addEngine = $state('')
  let searchOrder = $derived(fields.draft(SEARCH_ORDER, settings?.webSearch.providers ?? []))
  let unordered = $derived(
    (webStatus?.searchEngines ?? [])
      .filter((engine) => !searchOrder.includes(engine.id))
      .map((engine) => ({ value: engine.id, label: engine.label }))
  )

  function engineLabel(id: string): string {
    return webStatus?.searchEngines.find((engine) => engine.id === id)?.label ?? id
  }

  function moveEngine(index: number, delta: -1 | 1) {
    const next = [...searchOrder]
    const [engine] = next.splice(index, 1)
    next.splice(index + delta, 0, engine)
    fields.save(SEARCH_ORDER, next, next)
  }

  function addModel() {
    const name = agentName.trim()
    const selector = agentSelector.trim()
    if (!name || !selector || Object.hasOwn(settings?.subagents.models ?? {}, name)) return
    fields.save(['subagents', 'models', name], selector)
    agentName = ''
    agentSelector = ''
  }
</script>

<!-- The paired controls edit the model, effort and tier in one selector. -->
{#snippet selectorPicker(path: string[], saved: string, label: string, none?: string)}
  <SelectorPicker
    class="flex-1"
    value={String(fields.value(path, saved))}
    models={available.models}
    {roles}
    {none}
    modelLabel={label}
    disabled={!settings}
    onSelect={(joined) => fields.save(path, joined || null, joined)}
  />
{/snippet}

<!-- A list of plain strings: one row each, added through the last line. -->
{#snippet stringList(path: string[], saved: string[] | undefined, label: string, placeholder: string)}
  {@const key = JSON.stringify(path)}
  {@const items = fields.draft(path, saved ?? [])}
  <SettingList>
    {#each items as item, index}
      <SettingListRow>
        <span class="min-w-0 flex-1 font-mono text-sm break-all text-fg">{item}</span>
        <Button
          size="sm"
          variant="ghost"
          disabled={!settings}
          onclick={() => {
            const next = items.filter((_, at) => at !== index)
            fields.save(path, next, next)
          }}>Remove</Button
        >
      </SettingListRow>
    {/each}
    {#snippet add()}
      <Input
        class="min-w-0 flex-1"
        aria-label={label}
        {placeholder}
        value={newItems[key] ?? ''}
        disabled={!settings}
        oninput={(event) => (newItems[key] = event.currentTarget.value)}
        onkeydown={(event) => {
          if (event.key !== 'Enter' || event.isComposing) return
          event.preventDefault()
          addItem(path, saved)
        }}
      />
      <Button size="sm" disabled={!settings || !(newItems[key] ?? '').trim()} onclick={() => addItem(path, saved)}
        >Add</Button
      >
    {/snippet}
  </SettingList>
{/snippet}

<SettingsSection title="Read">
  <AxoNumberRow
    {fields}
    path={['read', 'outlineMinBytes']}
    label="Outline code files from"
    description="0 turns outlines off."
    unit="bytes"
    value={settings?.read.outlineMinBytes ?? null}
  />
</SettingsSection>

<SettingsSection title="Bash">
  <AxoChoiceRow
    {fields}
    path={['bash', 'devShell']}
    label="Development shell"
    value={settings?.bash.devShell ?? 'off'}
    choices={[
      { value: 'off', label: 'Off' },
      { value: 'direnv', label: 'direnv' },
      { value: 'nix', label: 'Nix' }
    ]}
  />
  <SettingGroup disabled={(settings?.bash.devShell ?? 'off') === 'off'}>
    <AxoTextRow
      {fields}
      path={['bash', 'devShellRef']}
      label="Shell reference"
      value={settings?.bash.devShellRef ?? null}
      placeholder=".#default"
    />
    <SettingRow label="Watch files" stacked as="div">
      {@render stringList(['bash', 'devShellWatch'], settings?.bash.devShellWatch, 'Watch file', 'flake.lock')}
    </SettingRow>
    <AxoNumberRow
      {fields}
      path={['bash', 'devShellTimeoutMs']}
      label="Shell timeout"
      unit="ms"
      value={settings?.bash.devShellTimeoutMs ?? null}
    />
  </SettingGroup>
  <AxoToggleRow {fields} path={['bash', 'ci']} label="CI environment" checked={settings?.bash.ci ?? false} />
  <AxoNumberRow
    {fields}
    path={['bash', 'promoteAfterMs']}
    label="Background after"
    unit="ms"
    value={settings?.bash.promoteAfterMs ?? null}
  />
  <AxoToggleRow
    {fields}
    path={['bash', 'blockToolViews']}
    label="Block tool-equivalent views"
    description="Refuse a bash command that only views or searches files; the error names the read or grep call to use."
    checked={settings?.bash.blockToolViews ?? false}
  />
</SettingsSection>

<SettingsSection
  title="Codemode"
  description="Run multi-step tool scripts in an isolated QuickJS sandbox. Configured at the user level only."
>
  <AxoToggleRow
    {fields}
    path={['codemode', 'enabled']}
    label="Enable codemode"
    description="Offer the codemode JavaScript tool to sessions and subagents."
    checked={settings?.codemode.enabled ?? true}
  />
  <SettingGroup disabled={!(settings?.codemode.enabled ?? true)}>
    <AxoNumberRow
      {fields}
      path={['codemode', 'promoteAfterMs']}
      label="Background after"
      description="0 turns it off."
      unit="ms"
      value={settings?.codemode.promoteAfterMs ?? null}
    />
    <AxoNumberRow
      {fields}
      path={['codemode', 'cpuMs']}
      label="CPU budget"
      unit="ms"
      value={settings?.codemode.cpuMs ?? null}
    />
    <AxoNumberRow
      {fields}
      path={['codemode', 'memoryMb']}
      label="Memory limit"
      unit="MiB"
      value={settings?.codemode.memoryMb ?? null}
    />
    <AxoNumberRow
      {fields}
      path={['codemode', 'maxCalls']}
      label="Max tool calls"
      value={settings?.codemode.maxCalls ?? null}
    />
    <AxoNumberRow
      {fields}
      path={['codemode', 'maxInFlight']}
      label="Max concurrent calls"
      value={settings?.codemode.maxInFlight ?? null}
    />
    <AxoNumberRow
      {fields}
      path={['codemode', 'maxOutputTokens']}
      label="Max inline output"
      unit="tokens"
      value={settings?.codemode.maxOutputTokens ?? null}
    />
  </SettingGroup>
</SettingsSection>

<SettingsSection title="Subagents">
  <AxoNumberRow
    {fields}
    path={['subagents', 'maxDepth']}
    label="Maximum depth"
    value={settings?.subagents.maxDepth ?? null}
  />
  <AxoNumberRow
    {fields}
    path={['subagents', 'maxConcurrent']}
    label="Maximum concurrent"
    value={settings?.subagents.maxConcurrent ?? null}
  />
  <AxoNumberRow
    {fields}
    path={['subagents', 'maxTurns']}
    label="Maximum turns"
    value={settings?.subagents.maxTurns ?? null}
  />
  <SettingRow label="Default model" stacked as="div">
    {@render selectorPicker(
      ['subagents', 'defaultModel'],
      settings?.subagents.defaultModel ?? '',
      'Subagent default model',
      'Not set (uses @default)'
    )}
  </SettingRow>
  <SettingRow label="Subagent tier" description="Used when a subagent model selector has no tier suffix.">
    <Select
      aria-label="Subagent tier"
      value={settings?.subagents.serviceTier ?? 'standard'}
      disabled={!settings}
      items={[
        { value: 'standard', label: 'Standard' },
        { value: 'inherit', label: "Inherit parent's tier" }
      ]}
      onValueChange={(next) => fields.save(['subagents', 'serviceTier'], next)}
    />
  </SettingRow>
  <SettingRow
    label="Context files"
    description={settings && typeof settings.subagents.contextFiles === 'object'
      ? 'A file-specific map is configured. Choosing an option replaces it.'
      : undefined}
  >
    <Select
      aria-label="Subagent context files"
      value={settings?.subagents.contextFiles === false
        ? 'off'
        : (settings?.subagents.contextFiles ?? 'nested') === 'nested'
          ? 'nested'
          : 'on'}
      disabled={!settings}
      onValueChange={(next) => fields.save(['subagents', 'contextFiles'], next === 'nested' ? 'nested' : next === 'on')}
      items={[
        { value: 'off', label: 'Off' },
        { value: 'nested', label: 'Nested only' },
        { value: 'on', label: 'Same as parent' }
      ]}
    />
  </SettingRow>
  <SettingRow label="Agent models" stacked as="div">
    <SettingList>
      {#each Object.entries(settings?.subagents.models ?? {}) as [name, selector] (name)}
        <SettingListRow>
          <span class="w-40 shrink-0 truncate font-mono text-sm text-fg" title={name}>{name}</span>
          {@render selectorPicker(['subagents', 'models', name], selector, `Model for ${name}`)}
          <Button size="sm" variant="ghost" onclick={() => fields.save(['subagents', 'models', name], null, '')}
            >Remove</Button
          >
        </SettingListRow>
      {/each}
      {#snippet add()}
        <Input class="w-40 shrink-0" aria-label="Agent name" placeholder="Agent name" bind:value={agentName} />
        <SelectorPicker
          class="flex-1"
          value={agentSelector}
          models={available.models}
          {roles}
          modelLabel="Agent model"
          onSelect={(joined) => (agentSelector = joined)}
        />
        <Button
          size="sm"
          disabled={!settings ||
            !agentName.trim() ||
            !agentSelector.trim() ||
            Object.hasOwn(settings.subagents.models, agentName.trim())}
          onclick={addModel}>Add Model</Button
        >
      {/snippet}
    </SettingList>
  </SettingRow>
</SettingsSection>

<SettingsSection title="Web Search">
  <AxoToggleRow
    {fields}
    path={['webSearch', 'enabled']}
    label="Enable web search and fetch"
    checked={settings?.webSearch.enabled ?? true}
  />
  <SettingGroup disabled={!(settings?.webSearch.enabled ?? true)}>
    <SettingRow
      label="Search order"
      description="Engines are tried from the top. With no order set, the default applies: keyed engines, then parallel, then a grounded model."
      stacked
      as="div"
    >
      <SettingList>
        {#each searchOrder as id, index}
          <SettingListRow>
            <span class="w-4 shrink-0 font-mono text-xs text-subtle">{index + 1}</span>
            <span class="min-w-0 flex-1 truncate text-sm text-fg">{engineLabel(id)}</span>
            <Button size="xs" disabled={!settings || index === 0} onclick={() => moveEngine(index, -1)}>Earlier</Button>
            <Button
              size="xs"
              disabled={!settings || index === searchOrder.length - 1}
              onclick={() => moveEngine(index, 1)}>Later</Button
            >
            <Button
              size="sm"
              variant="ghost"
              disabled={!settings}
              onclick={() => {
                const next = searchOrder.filter((_, at) => at !== index)
                fields.save(SEARCH_ORDER, next, next)
              }}>Remove</Button
            >
          </SettingListRow>
        {:else}
          <SettingListRow><span class="text-sm text-muted">Default order</span></SettingListRow>
        {/each}
        {#snippet add()}
          <Select
            class="w-56"
            aria-label="Add an engine to the search order"
            placeholder="Add an engine…"
            bind:value={addEngine}
            disabled={!settings || unordered.length === 0}
            items={unordered}
            onValueChange={(id) => {
              if (!id) return
              const next = [...searchOrder, id]
              fields.save(SEARCH_ORDER, next, next)
              addEngine = ''
            }}
          />
          {#if searchOrder.length > 0}
            <Button
              class="ml-auto"
              size="sm"
              variant="ghost"
              disabled={!settings}
              onclick={() => fields.save(SEARCH_ORDER, [], [])}>Use Default Order</Button
            >
          {/if}
        {/snippet}
      </SettingList>
    </SettingRow>
    <AxoTextRow
      {fields}
      path={['webSearch', 'searxngUrl']}
      label="SearXNG URL"
      value={settings?.webSearch.searxngUrl ?? null}
      placeholder="https://search.example.com"
    />
    <SettingRow label="Grounded fallback model" stacked as="div">
      {@render selectorPicker(
        ['webSearch', 'groundedModel'],
        settings?.webSearch.groundedModel ?? '',
        'Grounded search model',
        'Auto (session provider first)'
      )}
    </SettingRow>
  </SettingGroup>
  {#if webStatus && webStatus.searchProviders.length > 0}
    <SettingRow label="Engines" stacked as="div">
      <SettingList>
        {#each webStatus.searchProviders as provider (provider.id)}
          <SettingListRow>
            <span class="min-w-0 flex-1 truncate text-sm text-fg">{provider.label}</span>
            <span class="inline-flex shrink-0 items-center gap-1.5 text-sm text-muted">
              <StatusDot tone={provider.configured ? 'success' : 'idle'} />
              {searchSourceLabel(provider)}
            </span>
            {#if !provider.requiresKey}
              <Badge variant={provider.configured ? 'success' : 'default'}
                >{provider.configured ? 'Active' : 'Unset'}</Badge
              >
            {:else}
              {#if provider.source?.kind === 'apiKey'}
                <Button size="sm" variant="ghost" disabled={webBusy} onclick={() => removeSearchKey(provider.id)}
                  >Remove</Button
                >
              {/if}
              <Button
                size="sm"
                variant="outline"
                disabled={webBusy}
                onclick={() => {
                  keyTarget = provider
                  keyValue = ''
                }}>{provider.source?.kind === 'apiKey' ? 'Update key' : 'Set key'}</Button
              >
            {/if}
          </SettingListRow>
        {/each}
      </SettingList>
    </SettingRow>
  {/if}
</SettingsSection>

<SettingsSection title="Docs Cache">
  <AxoToggleRow
    {fields}
    path={['docs', 'enabled']}
    label="Enable search_docs"
    checked={settings?.docs.enabled ?? true}
  />
  <SettingGroup disabled={!(settings?.docs.enabled ?? true)}>
    <AxoNumberRow
      {fields}
      path={['docs', 'ttlHours']}
      label="URL refresh TTL"
      unit="hours"
      value={settings?.docs.ttlHours ?? null}
    />
    <AxoNumberRow
      {fields}
      path={['docs', 'retentionDays']}
      label="Retention"
      unit="days"
      value={settings?.docs.retentionDays ?? null}
    />
    <SettingRow label="Pre-configured sources" description="A URL, an llms.txt, or a path." stacked as="div">
      {@render stringList(['docs', 'sources'], settings?.docs.sources, 'Docs source', 'https://example.com/llms.txt')}
    </SettingRow>
  </SettingGroup>
  <SettingRow
    label="Cached index"
    description={webStatus
      ? `${formatCount(webStatus.docsSources.length, 'source')} · ${formatBytes(webStatus.cacheBytes)}`
      : 'Loading…'}
  >
    <div class="flex items-center gap-2">
      <Button
        size="sm"
        variant="outline"
        disabled={webBusy || !webStatus?.docsSources.length}
        onclick={() => refreshDocs(null)}>Refresh all</Button
      >
      <Button
        size="sm"
        variant="ghost"
        disabled={webBusy || !webStatus?.docsSources.length}
        onclick={() => removeDocs(null)}>Clear cache</Button
      >
    </div>
  </SettingRow>
  {#if webStatus && webStatus.docsSources.length > 0}
    <SettingList>
      {#each webStatus.docsSources as src (src.key)}
        <SettingListRow>
          <span class="min-w-0 flex-1 truncate font-mono text-sm text-fg" title={src.key}>{src.key}</span>
          <span class="shrink-0 text-sm text-muted"
            >{formatCount(src.sections, 'section')} · {src.kind}{src.stale ? ' · stale' : ''}</span
          >
          <Button size="sm" variant="ghost" disabled={webBusy} onclick={() => refreshDocs(src.key)}>Refresh</Button>
          <Button size="sm" variant="ghost" disabled={webBusy} onclick={() => removeDocs(src.key)}>Remove</Button>
        </SettingListRow>
      {/each}
    </SettingList>
  {/if}
</SettingsSection>

<SettingsSection
  title="Browser"
  description="Playwright browser automation for Axo. Auto-detects your installed Chromium-based browser (Helium, Chrome, Chromium, Brave, etc.)."
>
  <AxoToggleRow
    {fields}
    path={['browser', 'enabled']}
    label="Enable browser tool"
    description="Register the deferred browser tool in Axo sessions."
    checked={settings?.browser.enabled ?? true}
  />
  <SettingGroup disabled={!(settings?.browser.enabled ?? true)}>
    <AxoToggleRow
      {fields}
      path={['browser', 'headless']}
      label="Headless by default"
      description="Run without a visible browser window unless a tool call passes headed: true."
      checked={settings?.browser.headless ?? true}
    />
    <AxoTextRow
      {fields}
      path={['browser', 'executablePath']}
      label="Browser executable"
      description="Optional command name or path (e.g. helium, chromium, /usr/bin/brave). Leave blank to auto-detect."
      placeholder="Auto-detect (helium, chrome, chromium, brave…)"
      value={settings?.browser.executablePath ?? null}
    />
    <AxoTextRow
      {fields}
      path={['browser', 'cdpUrl']}
      label="CDP endpoint URL"
      description="Optional default remote debugging URL (e.g. http://127.0.0.1:9222) to attach to instead of launching a browser."
      placeholder="http://127.0.0.1:9222"
      value={settings?.browser.cdpUrl ?? null}
    />
    <AxoNumberRow
      {fields}
      path={['browser', 'idleCloseSecs']}
      label="Idle tab timeout"
      unit="seconds"
      value={settings?.browser.idleCloseSecs ?? null}
    />
  </SettingGroup>
</SettingsSection>

<ApiKeyDialog
  open={keyTarget !== null}
  title={`Set ${keyTarget?.label ?? ''} API key`}
  description={`Saved to auth.json alongside model credentials. Environment fallback: ${keyTarget?.env.join(', ') || 'none'}.`}
  bind:key={keyValue}
  busy={webBusy}
  onSave={saveSearchKey}
  onClose={() => {
    keyTarget = null
    keyValue = ''
  }}
/>
