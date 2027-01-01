<!--
  @component
  ArtifactDetail — drill-down page for one shared artifact (`Sharing / <Title>`).
  Lives inside SettingsDialog's centered column alongside ExtensionDetail and ProviderDetail.
-->

<script lang="ts" module>
  const shortDate = new Intl.DateTimeFormat(undefined, {
    month: 'short',
    day: 'numeric',
    year: 'numeric',
    hour: 'numeric',
    minute: '2-digit'
  })

  function formatTimestamp(iso: string): string {
    const date = new Date(iso)
    return Number.isFinite(date.getTime()) ? shortDate.format(date) : iso
  }
</script>

<script lang="ts">
  import { untrack } from 'svelte'
  import {
    Attachment01Icon,
    Copy01Icon,
    Delete02Icon,
    Download01Icon,
    LinkSquare02Icon,
    LockPasswordIcon,
    ViewIcon
  } from '@hugeicons/core-free-icons'
  import { backend } from '$lib/api/backend'
  import * as Alert from '$lib/components/ui/alert'
  import { Badge } from '$lib/components/ui/badge'
  import { Button } from '$lib/components/ui/button'
  import { Spinner } from '$lib/components/ui/progress'
  import { formatCount } from '$lib/features/chat/format'
  import { confirmAsync } from '$lib/features/confirm/service.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'
  import { confirmRevokeArtifact, requestAttachArtifact } from '$lib/features/sharing/actions'
  import {
    formatBytes,
    formatExpiryCountdown,
    formatRetention,
    isShareSlugTaken,
    joinArtifactUrl
  } from '$lib/features/sharing/format'
  import { ensureRemoteShares, getShareHosts, getShareHostStatuses } from '$lib/features/sharing/state.svelte'
  import { openLink } from '$lib/features/workbench/links/openLink'
  import { getSelectedItem } from '$lib/features/workbench/openItems.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import { platform } from '$lib/platform'
  import type { ArtifactDetail as ArtifactDetailModel, ArtifactExpiry } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { copyToClipboard } from '$lib/utils/clipboard'
  import { ARTIFACT_SCHEME } from '$lib/utils/urls'
  import SettingList from '../dialog/SettingList.svelte'
  import SettingListRow from '../dialog/SettingListRow.svelte'
  import SettingsSection from '../dialog/SettingsSection.svelte'
  import { closeSettings, setArtifactDetail, type ArtifactDetailTarget } from '../dialog/state.svelte'
  import ArtifactAccessSection from './ArtifactAccessSection.svelte'

  let {
    target,
    onBack
  }: {
    target: ArtifactDetailTarget
    onBack: () => void
  } = $props()

  const machineHost = $derived(target.machineHost ?? null)
  const hosts = $derived(getShareHosts(machineHost))
  const statuses = $derived(getShareHostStatuses(machineHost))
  const host = $derived(hosts.find((entry) => entry.id === target.hostId))
  const hostStatus = $derived(statuses.find((entry) => entry.id === target.hostId))
  const allowNeverExpire = $derived(hostStatus?.limits?.allowNeverExpire ?? true)

  let detail = $state.raw<ArtifactDetailModel | null>(null)
  let loading = $state(false)
  let loadError = $state<string | null>(null)
  let busy = $state(false)
  let inspectNonce = 0
  let loadedKey = ''

  const currentExpiry = $derived(detail?.summary.expiry ?? 'days30')
  const baseDomain = $derived(host?.baseDomain ?? '')

  function targetKey(host: string | null, hostId: string, id: string): string {
    return `${host ?? ''}:${hostId}:${id}`
  }

  async function load(hostId: string, id: string, host: string | null): Promise<void> {
    if (!hostId || !id) {
      detail = null
      loadedKey = ''
      loadError = 'No share host configured for this artifact.'
      return
    }
    const token = ++inspectNonce
    loadedKey = targetKey(host, hostId, id)
    loading = true
    loadError = null
    try {
      const loaded = await backend.share.inspect(hostId, id, host)
      if (token !== inspectNonce) return
      detail = loaded
      loadedKey = targetKey(host, loaded.summary.hostId, loaded.summary.id)
      if (loaded.summary.title !== target.title || loaded.summary.id !== target.id) {
        setArtifactDetail({
          hostId: loaded.summary.hostId,
          id: loaded.summary.id,
          title: loaded.summary.title,
          machineHost: host
        })
      }
    } catch (error) {
      if (token !== inspectNonce) return
      detail = null
      loadedKey = ''
      loadError = getErrorMessage(error)
    } finally {
      if (token === inspectNonce) loading = false
    }
  }

  $effect(() => {
    const host = machineHost
    if (host !== null) untrack(() => ensureRemoteShares(host, { includeStatuses: true }))
  })

  $effect(() => {
    const hostId = target.hostId
    const id = target.id
    const host = target.machineHost ?? null
    const key = targetKey(host, hostId, id)
    if (key === loadedKey) return
    untrack(() => {
      void load(hostId, id, host)
    })
  })

  async function runMutation(
    errorLabel: string,
    action: () => Promise<ArtifactDetailModel>,
    onSuccess?: (updated: ArtifactDetailModel) => void
  ): Promise<void> {
    if (!detail || busy) return
    busy = true
    try {
      const updated = await action()
      detail = updated
      onSuccess?.(updated)
    } catch (error) {
      notify.error(errorLabel, getErrorMessage(error))
    } finally {
      busy = false
    }
  }

  async function submitRename(nextSlug: string): Promise<string | null> {
    if (!detail || busy) return null
    busy = true
    try {
      const updated = await backend.share.update(
        detail.summary.hostId,
        detail.summary.id,
        { newSlug: nextSlug },
        machineHost
      )
      detail = updated
      loadedKey = targetKey(machineHost, updated.summary.hostId, updated.summary.id)
      setArtifactDetail({
        hostId: updated.summary.hostId,
        id: updated.summary.id,
        title: updated.summary.title,
        machineHost
      })
      notify.info('Artifact renamed', updated.summary.url)
      return null
    } catch (error) {
      return isShareSlugTaken(error) ? `Subdomain “${nextSlug}” is already taken on this host.` : getErrorMessage(error)
    } finally {
      busy = false
    }
  }

  async function updateExpiry(next: ArtifactExpiry): Promise<void> {
    if (!detail || next === currentExpiry) return
    const { hostId, id } = detail.summary
    await runMutation('Update expiry failed', () => backend.share.update(hostId, id, { expiry: next }, machineHost))
  }

  async function lockCsp(): Promise<void> {
    if (!detail) return
    const { hostId, id } = detail.summary
    await runMutation(
      'Update CSP failed',
      () => backend.share.update(hostId, id, { lockCspSelfContained: true }, machineHost),
      (updated) => notify.info('CSP locked to self-contained', updated.summary.title)
    )
  }

  async function savePassword(password: string | null): Promise<string | null> {
    if (!detail || busy) return null
    busy = true
    try {
      const updated = await backend.share.setPassword(detail.summary.hostId, detail.summary.id, password, machineHost)
      detail = updated
      notify.info(password === null ? 'Password removed' : 'Password updated', updated.summary.title)
      return null
    } catch (error) {
      return getErrorMessage(error)
    } finally {
      busy = false
    }
  }

  async function handleDownload(): Promise<void> {
    if (!detail || busy || machineHost !== null) return
    const native = platform.native
    if (!native) {
      notify.error('Download unavailable', 'Downloading shared artifacts requires the desktop app.')
      return
    }
    try {
      const directory = await native.dialogs.selectDirectory()
      if (!directory) return
      busy = true
      const savedPath = await backend.share.download(detail.summary.hostId, detail.summary.id, directory, machineHost)
      notify.success('Artifact downloaded', savedPath)
    } catch (error) {
      notify.error('Download failed', getErrorMessage(error))
    } finally {
      busy = false
    }
  }

  async function handleOpenUrl(url: string): Promise<void> {
    try {
      await platform.links.openExternal(url)
    } catch (error) {
      notify.error('Open URL failed', getErrorMessage(error))
    }
  }

  async function handleViewFile(filePath: string): Promise<void> {
    if (!detail) return
    const chat = getSelectedItem()
    if (chat?.sessionId) {
      const artifactUrl = `${ARTIFACT_SCHEME}${detail.summary.id}/${filePath}`
      const result = await openLink(artifactUrl, { folderPath: chat.folderPath, sessionId: chat.sessionId })
      if (result.opened) closeSettings()
      return
    }
    await handleOpenUrl(joinArtifactUrl(detail.summary.url, filePath))
  }

  async function handleRollback(version: number): Promise<void> {
    if (!detail) return
    const { hostId, id } = detail.summary
    await runMutation(
      'Rollback failed',
      () => backend.share.rollback(hostId, id, version, machineHost),
      () => notify.info('Rolled back version', `Active version is now v${version}.`)
    )
  }

  async function handleDropVersion(version: number): Promise<void> {
    if (!detail || busy) return
    const current = detail
    try {
      const confirmed = await confirmAsync({
        title: `Drop v${version}?`,
        message: `Permanently deletes version v${version} of “${current.summary.title}” from the share host. This cannot be undone.`,
        confirmLabel: 'Drop Version',
        run: async () => {
          busy = true
          try {
            detail = await backend.share.dropVersion(current.summary.hostId, current.summary.id, version, machineHost)
          } finally {
            busy = false
          }
        }
      })
      if (confirmed) notify.info('Version dropped', `Removed v${version}.`)
    } catch (error) {
      notify.error('Drop version failed', getErrorMessage(error))
    }
  }

  async function handleRevoke(): Promise<void> {
    if (!detail || busy) return
    const confirmed = await confirmRevokeArtifact(detail.summary, machineHost, {
      message: `Removes ${detail.summary.url} and all versions on ${host?.name ?? 'the share host'}. Existing links will stop working immediately.`,
      onBusyChange: (next) => (busy = next)
    })
    if (confirmed) onBack()
  }
</script>

{#if loading && !detail}
  <p class="flex items-center gap-2 text-sm text-muted"><Spinner /> Loading artifact…</p>
{:else if loadError && !detail}
  <div class="flex flex-col gap-3">
    <Alert.Root variant="danger">
      <p>{loadError}</p>
    </Alert.Root>
    <div class="flex items-center gap-2">
      <Button size="sm" onclick={() => void load(target.hostId, target.id, machineHost)}>Try Again</Button>
      <Button size="sm" variant="ghost" onclick={onBack}>Back to Sharing</Button>
    </div>
  </div>
{:else if detail}
  {@const summary = detail.summary}
  <header class="flex flex-col gap-3 pb-6">
    <div class="flex flex-wrap items-center gap-2">
      <h2 class="min-w-0 text-2xl font-semibold text-bright">{summary.title}</h2>
      <Badge variant="success">Live</Badge>
      <Badge>v{summary.activeVersion}</Badge>
      {#if summary.passwordProtected}
        <Badge><Icon icon={LockPasswordIcon} size={11} class="mr-1 inline" />Password</Badge>
      {/if}
    </div>
    <p class="text-sm text-muted">
      {host?.name ?? summary.hostId} · {formatBytes(summary.totalBytes)} · {formatCount(summary.fileCount, 'file')} · {formatExpiryCountdown(
        summary.expiresAt
      )}
    </p>
    <div class="flex flex-wrap items-center gap-2 pt-1">
      <Button size="sm" variant="accent" disabled={busy} onclick={() => requestAttachArtifact(summary.id, machineHost)}>
        <Icon icon={Attachment01Icon} size={13} />
        Attach to Chat
      </Button>
      <Button size="sm" onclick={() => void copyToClipboard(summary.url, 'Copy URL failed')}>
        <Icon icon={Copy01Icon} size={13} />
        Copy URL
      </Button>
      <Button size="sm" onclick={() => void handleOpenUrl(summary.url)}>
        <Icon icon={LinkSquare02Icon} size={13} />
        Open
      </Button>
      {#if platform.native && machineHost === null}
        <Button size="sm" disabled={busy} onclick={() => void handleDownload()}>
          <Icon icon={Download01Icon} size={13} />
          Download
        </Button>
      {/if}
      <Button size="sm" variant="destructive" disabled={busy} onclick={() => void handleRevoke()}>
        <Icon icon={Delete02Icon} size={13} />
        Revoke
      </Button>
    </div>
  </header>

  {#key `${summary.hostId}:${summary.id}`}
    <ArtifactAccessSection
      {summary}
      {baseDomain}
      {allowNeverExpire}
      {busy}
      {formatTimestamp}
      onRename={submitRename}
      onSavePassword={savePassword}
      onUpdateExpiry={updateExpiry}
      onLockCsp={lockCsp}
    />
  {/key}

  <SettingsSection
    title="Files"
    description={`${formatCount(detail.files.length, 'file')} in active version v${summary.activeVersion}${detail.spaFallback ? ' · SPA fallback enabled' : ''}.`}
  >
    <SettingList>
      {#each detail.files as file (file.path)}
        <SettingListRow>
          <span class="min-w-0 flex-1 truncate font-mono text-sm text-fg" title={file.path}>{file.path}</span>
          {#if file.isEntry}
            <Badge variant="accent">Entry</Badge>
          {/if}
          <span class="hidden max-w-44 truncate font-mono text-xs text-subtle sm:inline" title={file.contentType}>
            {file.contentType}
          </span>
          <span class="shrink-0 font-mono text-xs text-muted">{formatBytes(file.size)}</span>
          <Button size="xs" variant="ghost" onclick={() => void handleViewFile(file.path)}>
            <Icon icon={ViewIcon} size={12} />
            View
          </Button>
        </SettingListRow>
      {/each}
    </SettingList>
  </SettingsSection>

  {#if detail.retentionLimit !== 0}
    <SettingsSection title="Versions" description={formatRetention(detail.retentionLimit)}>
      <SettingList>
        {#each detail.versions as version (version.version)}
          {@const isActive = version.version === summary.activeVersion}
          <SettingListRow class="flex-wrap gap-y-1.5 py-2">
            <span class="shrink-0 font-mono text-sm font-medium text-bright">v{version.version}</span>
            {#if isActive}
              <Badge variant="success">Active</Badge>
            {/if}
            <span class="min-w-0 flex-1 truncate text-sm text-muted" title={version.note ?? undefined}>
              {version.note ?? '—'}
            </span>
            <span class="shrink-0 font-mono text-xs text-subtle">
              {formatBytes(version.totalBytes)} · {formatTimestamp(version.createdAt)}
            </span>
            {#if !isActive}
              <div class="flex shrink-0 items-center gap-1.5">
                <Button size="xs" disabled={busy} onclick={() => void handleRollback(version.version)}>Rollback</Button>
                <Button
                  size="xs"
                  variant="ghost"
                  class="text-danger hover:text-danger-bright"
                  disabled={busy}
                  onclick={() => void handleDropVersion(version.version)}
                >
                  Drop
                </Button>
              </div>
            {/if}
          </SettingListRow>
        {/each}
      </SettingList>
    </SettingsSection>
  {/if}
{/if}
