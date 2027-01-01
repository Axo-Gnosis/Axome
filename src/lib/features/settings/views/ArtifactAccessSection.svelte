<!--
  @component
  ArtifactAccessSection — Link & Access settings section for one artifact.
  Keyed by `${summary.hostId}:${summary.id}` in ArtifactDetail so inline drafts reset on switch/rename.
-->

<script lang="ts">
  import { Badge } from '$lib/components/ui/badge'
  import { Button } from '$lib/components/ui/button'
  import { Input } from '$lib/components/ui/input'
  import { Select } from '$lib/components/ui/select'
  import {
    cspExternalOrigins,
    expiryOptionsFor,
    formatExpiryCountdown,
    subdomainFromUrl
  } from '$lib/features/sharing/format'
  import type { ArtifactExpiry, ArtifactSummary } from '$lib/types/backend'
  import { folderName } from '$lib/utils/paths'
  import SettingRow from '../dialog/SettingRow.svelte'
  import SettingsSection from '../dialog/SettingsSection.svelte'

  let {
    summary,
    baseDomain,
    allowNeverExpire,
    busy,
    formatTimestamp,
    onRename,
    onSavePassword,
    onUpdateExpiry,
    onLockCsp
  }: {
    summary: ArtifactSummary
    baseDomain: string
    allowNeverExpire: boolean
    busy: boolean
    formatTimestamp: (iso: string) => string
    onRename: (nextSlug: string) => Promise<string | null>
    onSavePassword: (password: string | null) => Promise<string | null>
    onUpdateExpiry: (next: ArtifactExpiry) => Promise<void>
    onLockCsp: () => Promise<void>
  } = $props()

  let renaming = $state(false)
  let slugDraft = $state('')
  let slugError = $state('')

  let editingPassword = $state(false)
  let passwordDraft = $state('')
  let passwordError = $state('')

  const expiryItems = $derived(expiryOptionsFor(allowNeverExpire))
  const externalOrigins = $derived(cspExternalOrigins(summary.csp))

  function startRename(): void {
    slugDraft = subdomainFromUrl(summary.url, summary.id)
    slugError = ''
    renaming = true
  }

  async function submitRename(): Promise<void> {
    if (busy) return
    const nextSlug = slugDraft.trim().toLowerCase()
    if (!nextSlug) {
      slugError = 'Enter a subdomain slug.'
      return
    }
    slugError = ''
    const error = await onRename(nextSlug)
    if (error) {
      slugError = error
    } else {
      renaming = false
    }
  }

  async function submitPassword(password: string | null): Promise<void> {
    if (busy) return
    if (password !== null && password.trim().length === 0) {
      passwordError = 'Enter a password or cancel.'
      return
    }
    passwordError = ''
    const error = await onSavePassword(password)
    if (error) {
      passwordError = error
    } else {
      editingPassword = false
      passwordDraft = ''
    }
  }
</script>

<SettingsSection title="Link & Access">
  <SettingRow as="div" label="Address">
    {#snippet description()}
      <span class="font-mono text-xs break-all text-fg select-all">{summary.url}</span>
    {/snippet}
    {#if !renaming}
      <Button size="xs" disabled={busy} onclick={startRename}>Rename</Button>
    {/if}
  </SettingRow>

  {#if renaming}
    <SettingRow
      as="div"
      label="New Subdomain"
      description="Renaming changes the URL and breaks existing links."
      stacked
    >
      <div class="flex flex-wrap items-center gap-2">
        <div class="flex min-w-56 flex-1 items-center gap-1.5">
          <Input
            class="flex-1 font-mono text-sm"
            bind:value={slugDraft}
            disabled={busy}
            aria-label="New subdomain slug"
            aria-invalid={slugError !== ''}
            oninput={() => (slugError = '')}
            onkeydown={(event) => {
              if (!event.isComposing && event.key === 'Enter') void submitRename()
              if (event.key === 'Escape') renaming = false
            }}
          />
          {#if baseDomain}
            <span class="shrink-0 font-mono text-xs text-subtle">.{baseDomain}</span>
          {/if}
        </div>
        <Button size="sm" variant="accent" disabled={busy} onclick={() => void submitRename()}>Save</Button>
        <Button size="sm" variant="text" disabled={busy} onclick={() => (renaming = false)}>Cancel</Button>
      </div>
      {#if slugError}
        <p role="alert" class="text-sm text-danger-bright">{slugError}</p>
      {/if}
    </SettingRow>
  {/if}

  <SettingRow
    as="div"
    label="Access Gate"
    description={summary.passwordProtected
      ? 'Visitors must enter the password before viewing. Changing or removing it invalidates existing unlock cookies.'
      : 'Unlisted — anyone with the link can view.'}
  >
    {#if !editingPassword}
      <Button
        size="xs"
        disabled={busy}
        onclick={() => {
          passwordDraft = ''
          passwordError = ''
          editingPassword = true
        }}
      >
        {summary.passwordProtected ? 'Change Password' : 'Set Password'}
      </Button>
      {#if summary.passwordProtected}
        <Button size="xs" variant="destructive" disabled={busy} onclick={() => void submitPassword(null)}>
          Remove
        </Button>
      {/if}
    {/if}
  </SettingRow>
  {#if !editingPassword && passwordError}
    <p role="alert" class="text-sm text-danger-bright">{passwordError}</p>
  {/if}

  {#if editingPassword}
    <SettingRow as="div" label={summary.passwordProtected ? 'New Password' : 'Password'} stacked>
      <div class="flex flex-wrap items-center gap-2">
        <Input
          type="password"
          class="min-w-56 flex-1 text-sm"
          placeholder="Enter password"
          autocomplete="new-password"
          bind:value={passwordDraft}
          disabled={busy}
          aria-invalid={passwordError !== ''}
          oninput={() => (passwordError = '')}
          onkeydown={(event) => {
            if (!event.isComposing && event.key === 'Enter') void submitPassword(passwordDraft)
            if (event.key === 'Escape') editingPassword = false
          }}
        />
        <Button size="sm" variant="accent" disabled={busy} onclick={() => void submitPassword(passwordDraft)}>
          Save
        </Button>
        <Button size="sm" variant="text" disabled={busy} onclick={() => (editingPassword = false)}>Cancel</Button>
      </div>
      {#if passwordError}
        <p role="alert" class="text-sm text-danger-bright">{passwordError}</p>
      {/if}
    </SettingRow>
  {/if}

  <SettingRow
    label="Expires"
    description={allowNeverExpire
      ? formatExpiryCountdown(summary.expiresAt)
      : `${formatExpiryCountdown(summary.expiresAt)} · Never is disabled by this host.`}
  >
    <Select
      class="w-44 shrink-0"
      aria-label="Artifact expiry"
      value={summary.expiry}
      items={expiryItems}
      disabled={busy}
      onValueChange={(value) => void onUpdateExpiry(value as ArtifactExpiry)}
    />
  </SettingRow>

  <SettingRow as="div" label="Security Policy (CSP)">
    {#snippet description()}
      {#if summary.csp.kind === 'selfContained'}
        Self-contained — no external network requests allowed.
      {:else}
        Relaxed external origins:
        <span class="font-mono text-xs text-fg">{externalOrigins.join(', ') || 'custom'}</span>
      {/if}
    {/snippet}
    {#if summary.csp.kind === 'selfContained'}
      <Badge variant="success">Self-contained</Badge>
    {:else}
      <Button size="xs" disabled={busy} onclick={() => void onLockCsp()}>Lock to Self-Contained</Button>
    {/if}
  </SettingRow>

  <SettingRow as="div" label="Origin">
    {#snippet description()}
      <span class="flex flex-wrap items-center gap-x-3 gap-y-0.5 text-xs text-muted">
        {#if summary.project}
          <span>Project: <span class="text-fg">{folderName(summary.project)}</span></span>
        {/if}
        <span>Machine: <span class="font-mono text-fg">{summary.publisherMachine}</span></span>
        <span>Created: {formatTimestamp(summary.createdAt)}</span>
        <span>Updated: {formatTimestamp(summary.updatedAt)}</span>
      </span>
    {/snippet}
  </SettingRow>
</SettingsSection>
