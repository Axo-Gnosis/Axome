<script lang="ts">
  import { Button } from '$lib/components/ui/button'
  import { Input } from '$lib/components/ui/input'
  import { Select } from '$lib/components/ui/select'
  import { Switch } from '$lib/components/ui/switch'
  import { backend } from '$lib/api/backend'
  import type { AxoKeywordInfo } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { onMount } from 'svelte'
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
  const QUEUE_MODES = [
    { value: 'all', label: 'All at once' },
    { value: 'one-at-a-time', label: 'One at a time' }
  ]
  let settings = $derived(fields.settings)
  let keywords = $state<AxoKeywordInfo[]>([])
  let keywordError = $state('')
  let disabledKeywords = $derived(fields.draft(['keywords', 'disabled'], settings?.keywords.disabled ?? []))
  let fileName = $state('')
  onMount(() => {
    let active = true
    void backend.axo
      .keywords(fields.host)
      .then((result) => {
        if (active) keywords = result
      })
      .catch((error) => {
        if (active) keywordError = getErrorMessage(error)
      })
    return () => {
      active = false
    }
  })

  function keyword(name: string, enabled: boolean) {
    const next = enabled ? disabledKeywords.filter((item) => item !== name) : [...new Set([...disabledKeywords, name])]
    fields.save(['keywords', 'disabled'], next, next)
  }

  function addFile() {
    const name = fileName.trim()
    if (!name || Object.hasOwn(settings?.contextFiles ?? {}, name)) return
    fields.save(['contextFiles', name], true)
    fileName = ''
  }
</script>

<SettingsSection title="Chats">
  <AxoTextRow
    {fields}
    path={['homeFolder']}
    label="Space folder"
    description="Where chats without a folder run on this machine. Empty uses ~/Axome."
    value={settings?.homeFolder ?? null}
    placeholder="~/Axome"
    browse
  />
  <AxoTextRow
    {fields}
    path={['defaultAgent']}
    label="Default persona"
    description="Root persona for new chats. Empty uses Default."
    value={settings?.defaultAgent ?? null}
    placeholder="Default"
  />
  <AxoTextRow
    {fields}
    path={['plansDir']}
    label="Plans directory"
    description="Where accepted plans are saved. Relative paths start at the chat's folder."
    value={settings?.plansDir ?? null}
    placeholder=".axome/plans"
  />
  <AxoToggleRow
    {fields}
    path={['generateTitles']}
    label="Generate titles"
    description="Name and pick an icon for a new chat from its first reply, using the chat's model."
    checked={settings?.generateTitles ?? true}
  />
</SettingsSection>

<SettingsSection title="Queue">
  <AxoChoiceRow
    {fields}
    path={['steeringMode']}
    label="Steering mode"
    value={settings?.steeringMode ?? 'all'}
    choices={QUEUE_MODES}
  />
  <AxoChoiceRow
    {fields}
    path={['followUpMode']}
    label="Follow-up mode"
    value={settings?.followUpMode ?? 'one-at-a-time'}
    choices={QUEUE_MODES}
  />
  <AxoNumberRow
    {fields}
    path={['ask', 'timeoutMs']}
    label="Question timeout"
    unit="ms"
    value={settings?.ask.timeoutMs ?? null}
  />
</SettingsSection>

<SettingsSection title="Context">
  <SettingRow label="Context files" stacked as="div">
    <SettingList>
      {#each Object.entries(settings?.contextFiles ?? {}) as [name, enabled] (name)}
        <SettingListRow>
          <span class="min-w-0 flex-1 font-mono text-sm break-all text-fg">{name}</span>
          <Switch
            aria-label={`Load ${name}`}
            checked={enabled}
            onCheckedChange={(value) => fields.save(['contextFiles', name], value)}
          />
          <Button size="sm" variant="ghost" onclick={() => fields.save(['contextFiles', name], null)}>Remove</Button>
        </SettingListRow>
      {/each}
      {#snippet add()}
        <Input class="min-w-0 flex-1" aria-label="Context file name" placeholder="AGENTS.md" bind:value={fileName} />
        <Button
          size="sm"
          disabled={!settings || !fileName.trim() || Object.hasOwn(settings.contextFiles, fileName.trim())}
          onclick={addFile}>Add File</Button
        >
      {/snippet}
    </SettingList>
  </SettingRow>
  <AxoToggleRow
    {fields}
    path={['nestedContextFiles']}
    label="Nested context files"
    checked={settings?.nestedContextFiles ?? false}
  />
  <AxoToggleRow
    {fields}
    path={['homeAgentsDir']}
    label="Home agents directory"
    checked={settings?.homeAgentsDir ?? false}
  />
  <AxoToggleRow
    {fields}
    path={['extendedContext']}
    label="Extended context"
    description="May incur premium pricing. Off keeps context windows at the standard-price size."
    checked={settings?.extendedContext ?? false}
  />
  <SettingRow
    label="Root cache lifetime"
    description="Anthropic prompt cache for main chats. Automatic uses 1 hour on subscriptions, 5 minutes on priced routes."
  >
    <Select
      aria-label="Root cache lifetime"
      value={settings?.cacheTtl.root ?? 'auto'}
      disabled={!settings}
      onValueChange={(next) => fields.save(['cacheTtl', 'root'], next === 'auto' ? null : next)}
      items={[
        { value: 'auto', label: 'Automatic' },
        { value: '5m', label: '5 minutes' },
        { value: '1h', label: '1 hour' }
      ]}
    />
  </SettingRow>
  <AxoChoiceRow
    {fields}
    path={['cacheTtl', 'child']}
    label="Subagent cache lifetime"
    value={settings?.cacheTtl.child ?? '5m'}
    choices={[
      { value: '5m', label: '5 minutes' },
      { value: '1h', label: '1 hour' }
    ]}
  />
  <AxoChoiceRow
    {fields}
    path={['cacheWarming']}
    label="Cache warming"
    value={settings?.cacheWarming ?? 'idle'}
    choices={[
      { value: 'off', label: 'Off' },
      { value: 'streaming', label: 'Streaming' },
      { value: 'idle', label: 'Idle' }
    ]}
  />
</SettingsSection>

<SettingsSection title="Keywords">
  <AxoToggleRow
    {fields}
    path={['keywords', 'enabled']}
    label="Enable keywords"
    checked={settings?.keywords.enabled ?? false}
  />
  {#if keywordError}<p class="text-sm text-danger" role="alert">{keywordError}</p>{/if}
  {#if keywords.length > 0}
    <SettingGroup disabled={!(settings?.keywords.enabled ?? false)}>
      {#each keywords as entry (entry.name)}
        <SettingRow label={entry.name} description={entry.description} as="div">
          <Switch
            aria-label={`Enable keyword ${entry.name}`}
            checked={!disabledKeywords.includes(entry.name)}
            disabled={!settings}
            onCheckedChange={(enabled) => keyword(entry.name, enabled)}
          />
        </SettingRow>
      {/each}
    </SettingGroup>
  {/if}
</SettingsSection>

<SettingsSection title="Compaction">
  <AxoToggleRow
    {fields}
    path={['compaction', 'enabled']}
    label="Enable compaction"
    checked={settings?.compaction.enabled ?? false}
  />
  <SettingGroup disabled={!(settings?.compaction.enabled ?? false)}>
    <AxoNumberRow
      {fields}
      path={['compaction', 'maxContext']}
      label="Maximum context"
      unit="tokens"
      value={settings?.compaction.maxContext ?? null}
    />
    <AxoNumberRow
      {fields}
      path={['compaction', 'reserveTokens']}
      label="Reserve"
      unit="tokens"
      value={settings?.compaction.reserveTokens ?? null}
    />
    <AxoNumberRow
      {fields}
      path={['compaction', 'keepRecentTokens']}
      label="Keep recent"
      unit="tokens"
      value={settings?.compaction.keepRecentTokens ?? null}
    />
    <AxoChoiceRow
      {fields}
      path={['compaction', 'summaryRequest']}
      label="Summary request"
      value={settings?.compaction.summaryRequest ?? 'live'}
      choices={[
        { value: 'live', label: 'Live' },
        { value: 'separate', label: 'Separate' }
      ]}
    />
  </SettingGroup>
</SettingsSection>

<SettingsSection title="Retry">
  <AxoNumberRow
    {fields}
    path={['retry', 'maxRetries']}
    label="Maximum retries"
    value={settings?.retry.maxRetries ?? null}
  />
  <AxoNumberRow
    {fields}
    path={['retry', 'baseDelayMs']}
    label="Base delay"
    unit="ms"
    value={settings?.retry.baseDelayMs ?? null}
  />
  <AxoNumberRow
    {fields}
    path={['retry', 'maxDelayMs']}
    label="Maximum delay"
    unit="ms"
    value={settings?.retry.maxDelayMs ?? null}
  />
</SettingsSection>
