<script lang="ts">
  import { backend } from '$lib/api/backend'
  import * as Alert from '$lib/components/ui/alert'
  import { Badge } from '$lib/components/ui/badge'
  import { Button } from '$lib/components/ui/button'
  import { Checkbox } from '$lib/components/ui/checkbox'
  import * as Collapsible from '$lib/components/ui/collapsible'
  import { DisclosureChevron } from '$lib/components/ui/disclosure-chevron'
  import { Input } from '$lib/components/ui/input'
  import { Select } from '$lib/components/ui/select'
  import type { ChatController } from '$lib/features/chat/controller.svelte'
  import { formatCount } from '$lib/features/chat/format'
  import type { ToolStep } from '$lib/features/chat/turns'
  import {
    cspSummary,
    expiryOptionsFor,
    formatBytes,
    formatExpiryLabel,
    isShareSlugTaken
  } from '$lib/features/sharing/format'
  import { ensureRemoteShares, getShareHostStatuses } from '$lib/features/sharing/state.svelte'
  import { openFileLocation, resolveFileLocationPath } from '$lib/features/workbench/links/openLink'
  import { openNewBrowserTab } from '$lib/features/workbench/surfaces/browser/service.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import type { ArtifactExpiry, ChatArtifactApproval } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { hostOf, splitLocation } from '$lib/utils/location'
  import { isSvgFile } from '$lib/utils/media'
  import { isHtmlFile } from '$lib/utils/paths'
  import { isSessionUrl } from '$lib/utils/urls'
  import { Layers01Icon, TriangleAlertIcon } from '@hugeicons/core-free-icons'
  import { artifactSource, pickEntryFile } from './artifactCall'

  let {
    pending,
    call,
    controller,
    folderPath,
    sessionId
  }: {
    pending: ChatArtifactApproval
    call?: ToolStep
    controller: ChatController
    folderPath: string
    sessionId: string | null
  } = $props()

  let manifestOpen = $state(false)
  let customizeOpen = $state(false)
  let customSlug = $state('')
  // Intentionally seeded from the initial approval payload so user edits persist across live ticks.
  // svelte-ignore state_referenced_locally
  let expiry = $state<ArtifactExpiry>(pending.defaultExpiry)
  let password = $state('')
  // svelte-ignore state_referenced_locally
  let autoApprove = $state(pending.autoApproveDefault)
  let busy = $state(false)
  let slugError = $state<string | null>(null)
  let errorMessage = $state<string | null>(null)

  const machineHost = $derived(hostOf(folderPath))
  const hostStatus = $derived(getShareHostStatuses(machineHost).find((entry) => entry.id === pending.hostId))
  const allowNeverExpire = $derived(hostStatus?.limits?.allowNeverExpire ?? true)
  const expiryItems = $derived(expiryOptionsFor(allowNeverExpire))
  const effectiveExpiry = $derived<ArtifactExpiry>(!allowNeverExpire && expiry === 'never' ? 'days7' : expiry)

  $effect(() => {
    if (machineHost !== null) ensureRemoteShares(machineHost, { includeStatuses: true })
  })

  const disabled = $derived(busy || controller.readOnly || controller.connection !== 'live')
  const source = $derived(artifactSource(call?.arguments))
  const secretCount = $derived(pending.audit.findings.length)
  const slugSummary = $derived(
    pending.existingId !== null
      ? pending.existingId
      : customSlug.trim()
        ? `${customSlug.trim()}.${pending.baseDomain}`
        : 'Random URL'
  )

  function joinEntryPath(base: string, entryPath: string): string {
    return `${base.replace(/\/+$/, '')}/${entryPath.replace(/^\/+/, '')}`
  }

  async function previewLocally() {
    if (!source) return
    errorMessage = null
    try {
      let resolvedPath: string
      let displayUrl: string | undefined
      if (isSessionUrl(source)) {
        if (!sessionId) throw new Error('No active session to resolve preview link')
        const resolved = await backend.chat.resolveLink(folderPath, sessionId, source)
        if (resolved.kind !== 'file') {
          throw new Error(resolved.kind === 'virtual' ? resolved.text : `Could not resolve ${source}`)
        }
        resolvedPath = await resolveFileLocationPath(resolved.path, folderPath)
        if (resolved.isDir) {
          const entry = pickEntryFile(pending.files)
          if (!entry) throw new Error(`No entry file found in ${source}`)
          resolvedPath = joinEntryPath(resolvedPath, entry.path)
          displayUrl = joinEntryPath(source, entry.path)
        } else {
          displayUrl = source
        }
      } else {
        resolvedPath = await resolveFileLocationPath(source, folderPath)
        const directory = await backend.folders.resolve(resolvedPath).catch(() => null)
        if (directory) {
          const entry = pickEntryFile(pending.files)
          if (!entry) throw new Error(`No entry file found in ${source}`)
          resolvedPath = joinEntryPath(directory.path, entry.path)
        }
      }

      if (isHtmlFile(resolvedPath) || isSvgFile(resolvedPath)) {
        openNewBrowserTab(folderPath, splitLocation(resolvedPath).path, {
          title: pending.title,
          reuseUrl: true,
          fileHost: hostOf(resolvedPath),
          displayUrl
        })
      } else {
        await openFileLocation(resolvedPath, null, folderPath, folderPath, { readOnly: true })
      }
    } catch (error) {
      errorMessage = getErrorMessage(error)
    }
  }

  async function approve() {
    if (disabled || !sessionId) return
    busy = true
    slugError = null
    errorMessage = null
    try {
      await backend.chat.approveArtifact(folderPath, sessionId, pending.callId, {
        customSlug: pending.existingId === null && customSlug.trim() ? customSlug.trim() : null,
        expiry: effectiveExpiry,
        password: password.trim() ? password : null,
        autoApprove: pending.allowAutoApprove && autoApprove
      })
    } catch (error) {
      if (isShareSlugTaken(error)) {
        customizeOpen = true
        slugError = getErrorMessage(error)
      } else {
        errorMessage = getErrorMessage(error)
      }
    } finally {
      busy = false
    }
  }

  async function decline() {
    if (disabled || !sessionId) return
    busy = true
    errorMessage = null
    try {
      await backend.chat.declineArtifact(folderPath, sessionId, pending.callId)
    } catch (error) {
      errorMessage = getErrorMessage(error)
    } finally {
      busy = false
    }
  }
</script>

<section
  data-slot="artifact-card"
  data-artifact-call-id={pending.callId}
  aria-label={`Publish artifact: ${pending.title}`}
  class="flex min-w-0 flex-col divide-y divide-edge overflow-hidden rounded-lg border border-edge bg-surface"
>
  <header class="flex min-w-0 items-center gap-3 px-3 py-2.5">
    <div
      class="flex size-9 shrink-0 items-center justify-center rounded-md border border-edge bg-ground text-accent"
      aria-hidden="true"
    >
      <Icon icon={Layers01Icon} size={16} />
    </div>

    <div class="flex min-w-0 flex-1 flex-col gap-0.5">
      <div class="flex min-w-0 items-center gap-2">
        <span class="min-w-0 truncate text-sm font-medium text-bright">{pending.title}</span>
        {#if pending.audit.hasEscalation}
          <Badge variant="warning">Review</Badge>
        {/if}
      </div>
      <div class="flex min-w-0 flex-wrap items-center gap-x-1.5 text-xs text-muted">
        <span
          >{pending.existingId === null ? `Publish v${pending.nextVersion}` : `Update to v${pending.nextVersion}`}</span
        >
        <span class="text-subtle" aria-hidden="true">·</span>
        <span class="truncate">{pending.hostName}</span>
        <span class="font-mono text-subtle">({pending.baseDomain})</span>
      </div>
    </div>

    {#if source}
      <Button variant="outline" size="xs" class="shrink-0" onclick={() => void previewLocally()}>Preview</Button>
    {/if}
  </header>

  {#if pending.audit.hasEscalation}
    <div class="px-3 py-2.5">
      <Alert.Root variant="warning">
        <Icon icon={TriangleAlertIcon} size={14} class="mt-0.5 shrink-0" aria-hidden="true" />
        <div class="flex min-w-0 flex-col gap-1.5">
          <Alert.Title class="text-sm font-medium">Review required before publishing</Alert.Title>
          {#if pending.audit.escalationReasons.length}
            <ul class="m-0 flex list-disc flex-col gap-0.5 ps-4 text-xs">
              {#each pending.audit.escalationReasons as reason (reason)}
                <li class="wrap-anywhere">{reason}</li>
              {/each}
            </ul>
          {/if}
          {#if pending.audit.findings.length}
            <ul class="m-0 flex flex-col gap-1 text-xs">
              {#each pending.audit.findings as finding, index (`${finding.kind}:${finding.path}:${index}`)}
                <li class="flex min-w-0 flex-wrap items-baseline gap-1.5">
                  <Badge variant={finding.severity === 'block' ? 'danger' : 'warning'}>{finding.kind}</Badge>
                  <span class="font-mono text-fg">{finding.path}</span>
                  <span class="text-muted">{finding.detail}</span>
                </li>
              {/each}
            </ul>
          {/if}
        </div>
      </Alert.Root>
    </div>
  {/if}

  <Collapsible.Root bind:open={manifestOpen} class="min-w-0">
    <Collapsible.Trigger
      class="flex w-full cursor-pointer items-center gap-2 px-3 py-2 text-left text-xs text-muted transition-colors hover:bg-fg/6 hover:text-fg focus-visible:shadow-focus-ring focus-visible:outline-none"
    >
      <DisclosureChevron open={manifestOpen} size={12} class="shrink-0 text-muted" />
      <span class="min-w-0 truncate tabular-nums">
        {formatCount(pending.files.length, 'file')} · {formatBytes(pending.totalBytes)}
        {#if secretCount > 0}
          · <span class="text-warning">{formatCount(secretCount, 'finding')}</span>
        {/if}
        {#if pending.csp.kind === 'external'}
          · {cspSummary(pending.csp)}
        {/if}
      </span>
      {#if pending.audit.scrubbedPaths > 0}
        <span class="ms-auto shrink-0 text-subtle tabular-nums">
          {pending.audit.scrubbedPaths} scrubbed
        </span>
      {/if}
    </Collapsible.Trigger>
    <Collapsible.Content class="border-t border-edge bg-ground">
      <ul class="m-0 flex max-h-48 list-none flex-col divide-y divide-edge/50 overflow-y-auto p-0">
        {#each pending.files as file (file.path)}
          <li class="flex min-w-0 items-center gap-2 px-3 py-1.5 text-xs">
            <span class="min-w-0 flex-1 truncate font-mono text-fg">{file.path}</span>
            {#if file.isEntry}
              <Badge variant="accent">entry</Badge>
            {/if}
            <span class="hidden shrink-0 font-mono text-2xs text-subtle sm:inline">{file.contentType}</span>
            <span class="shrink-0 font-mono text-2xs text-muted tabular-nums">{formatBytes(file.size)}</span>
          </li>
        {/each}
      </ul>
    </Collapsible.Content>
  </Collapsible.Root>

  <div class="flex min-w-0 flex-col gap-2.5 px-3 py-2">
    <div class="flex min-w-0 flex-wrap items-center gap-2 text-xs text-muted">
      <span class="min-w-0 truncate">
        {slugSummary} · {formatExpiryLabel(effectiveExpiry)} · {password.trim() ? 'Password protected' : 'Unlisted'}
      </span>
      <Button
        variant="text"
        size="xs"
        class="ms-auto px-0"
        aria-expanded={customizeOpen}
        onclick={() => (customizeOpen = !customizeOpen)}
      >
        {customizeOpen ? 'Done' : 'Options'}
      </Button>
    </div>

    {#if customizeOpen}
      <div class="grid grid-cols-1 gap-2.5 rounded-md border border-edge bg-ground p-2.5 sm:grid-cols-2">
        {#if pending.existingId === null}
          <label class="flex min-w-0 flex-col gap-1 sm:col-span-2">
            <span class="text-xs font-medium text-muted">Subdomain</span>
            <div class="flex min-w-0 items-center gap-1.5">
              <Input
                bind:value={customSlug}
                placeholder={pending.suggestedRandomId}
                {disabled}
                aria-invalid={slugError ? 'true' : undefined}
                oninput={() => (slugError = null)}
                class="min-w-0 flex-1 font-mono text-sm"
              />
              <span class="shrink-0 font-mono text-xs text-subtle">.{pending.baseDomain}</span>
            </div>
            {#if slugError}
              <span role="alert" class="text-xs text-danger-bright">{slugError}</span>
            {/if}
          </label>
        {/if}

        <div class="flex min-w-0 flex-col gap-1">
          <span class="text-xs font-medium text-muted">Expiry</span>
          <Select
            value={effectiveExpiry}
            onValueChange={(next) => (expiry = next)}
            items={expiryItems}
            {disabled}
            aria-label="Expiry"
          />
        </div>

        <label class="flex min-w-0 flex-col gap-1">
          <span class="text-xs font-medium text-muted">Password</span>
          <Input type="password" bind:value={password} placeholder="Optional" {disabled} class="text-sm" />
        </label>
      </div>
    {/if}

    {#if errorMessage}
      <p role="alert" class="m-0 text-xs text-danger-bright">{errorMessage}</p>
    {/if}
  </div>

  <footer class="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-2 py-2 ps-3 pe-2">
    {#if pending.allowAutoApprove}
      <label class="flex min-w-0 cursor-pointer items-center gap-2 text-xs text-muted">
        <Checkbox bind:checked={autoApprove} {disabled} />
        <span class="min-w-0">Auto-approve safe updates in this chat</span>
      </label>
    {/if}
    <div class="ms-auto flex shrink-0 items-center gap-1.5">
      <Button variant="text" size="xs" {disabled} onclick={() => void decline()}>Decline</Button>
      <Button variant="accent" size="xs" {disabled} onclick={() => void approve()}>Publish</Button>
    </div>
  </footer>
</section>
