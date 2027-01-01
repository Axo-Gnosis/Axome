<!--
  @component
  SharingView — overview and drill-down router for Settings → Sharing.
  Top level shows Shared Artifacts (clicking any row opens ArtifactDetail),
  Share Hosts pairing & telemetry, and global Publish Defaults.
-->

<script lang="ts">
  import { onMount } from 'svelte'
  import { ArrowRight01Icon, LockPasswordIcon, RefreshIcon } from '@hugeicons/core-free-icons'
  import { Badge } from '$lib/components/ui/badge'
  import { Button } from '$lib/components/ui/button'
  import { SearchInput } from '$lib/components/ui/input'
  import { Spinner } from '$lib/components/ui/progress'
  import { Select } from '$lib/components/ui/select'
  import { Switch } from '$lib/components/ui/switch'
  import { ToggleChip } from '$lib/components/ui/toggle-chip'
  import { openGlobalSettingsFile } from '$lib/features/app-actions/actions.svelte'
  import { formatCount } from '$lib/features/chat/format'
  import { confirmRevokeAllArtifacts } from '$lib/features/sharing/actions'
  import { EXPIRY_OPTIONS, formatBytes, formatExpiryCountdown, subdomainFromUrl } from '$lib/features/sharing/format'
  import { getSharedArtifacts, getShareHosts, refreshShares } from '$lib/features/sharing/state.svelte'
  import { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import type { ArtifactExpiry, ArtifactSummary, SecretPolicy, ShareSettings } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { folderName } from '$lib/utils/paths'
  import SettingList from '../dialog/SettingList.svelte'
  import SettingRow from '../dialog/SettingRow.svelte'
  import SettingsSection from '../dialog/SettingsSection.svelte'
  import { closeArtifactDetail, getArtifactDetail, setArtifactDetail } from '../dialog/state.svelte'
  import { getDesktopSettings, loadDesktopSettings, saveSharingSettings } from '../state/settings.svelte'
  import ArtifactDetail from './ArtifactDetail.svelte'
  import ShareHostsSection from './ShareHostsSection.svelte'

  const SECRET_POLICY_ITEMS: readonly { value: SecretPolicy; label: string }[] = [
    { value: 'warnConfirm', label: 'Warn & require confirm' },
    { value: 'hardBlock', label: 'Hard block' }
  ]

  const ALL_HOSTS = '__all__'

  const artifactDetail = $derived(getArtifactDetail())
  const hosts = $derived(getShareHosts())
  const artifacts = $derived(getSharedArtifacts())
  const shareDefaults = $derived(getDesktopSettings()?.sharing)
  const activeFolderPath = $derived(getActiveFolderPath())
  const activeProject = $derived(activeFolderPath ? folderName(activeFolderPath) : '')

  let query = $state('')
  let hostFilter = $state<string>(ALL_HOSTS)
  let onlyThisProject = $state(false)
  let refreshing = $state(false)
  let revokingAll = $state(false)

  let savingDefaults = $state(false)
  let defaultsError = $state('')

  const hostSelectItems = $derived([
    { value: ALL_HOSTS, label: 'All hosts' },
    ...hosts.map((host) => ({ value: host.id, label: host.name }))
  ])

  const filteredArtifacts = $derived.by(() => {
    const q = query.trim().toLowerCase()
    return artifacts.filter((item) => {
      if (hostFilter !== ALL_HOSTS && item.hostId !== hostFilter) return false
      if (onlyThisProject && activeProject) {
        if ((item.project ? folderName(item.project) : '').toLowerCase() !== activeProject.toLowerCase()) return false
      }
      if (!q) return true
      return (
        item.title.toLowerCase().includes(q) ||
        item.id.toLowerCase().includes(q) ||
        subdomainFromUrl(item.url, item.id).toLowerCase().includes(q) ||
        (item.project?.toLowerCase().includes(q) ?? false)
      )
    })
  })

  const revocableArtifacts = $derived(
    hostFilter === ALL_HOSTS ? artifacts : artifacts.filter((item) => item.hostId === hostFilter)
  )

  async function savePublishDefaults(patch: Partial<ShareSettings>): Promise<void> {
    if (!shareDefaults || savingDefaults) return
    savingDefaults = true
    defaultsError = ''
    try {
      await saveSharingSettings({ ...shareDefaults, ...patch })
    } catch (error) {
      defaultsError = getErrorMessage(error)
    } finally {
      savingDefaults = false
    }
  }

  onMount(() => {
    void refreshShares()
    if (!getDesktopSettings()) {
      void loadDesktopSettings().catch((error) => {
        defaultsError = getErrorMessage(error)
      })
    }
  })

  function hostNameFor(hostId: string): string {
    return hosts.find((entry) => entry.id === hostId)?.name ?? hostId
  }

  function openArtifact(artifact: ArtifactSummary): void {
    setArtifactDetail({
      hostId: artifact.hostId,
      id: artifact.id,
      title: artifact.title
    })
  }

  async function handleRefresh(): Promise<void> {
    if (refreshing) return
    refreshing = true
    try {
      await refreshShares()
    } finally {
      refreshing = false
    }
  }

  async function revokeAll(): Promise<void> {
    if (revokingAll || revocableArtifacts.length === 0) return
    const hostIds = [...new Set(revocableArtifacts.map((item) => item.hostId))]
    const scopeLabel = hostIds.length === 1 ? hostNameFor(hostIds[0]) : formatCount(hostIds.length, 'host')
    await confirmRevokeAllArtifacts(revocableArtifacts, null, {
      scopeLabel,
      onBusyChange: (busy) => (revokingAll = busy)
    })
  }
</script>

{#if artifactDetail}
  <ArtifactDetail target={artifactDetail} onBack={closeArtifactDetail} />
{:else}
  <SettingsSection
    title="Shared Artifacts"
    description="Live web artifacts hosted across your paired share hosts. Click any artifact to inspect files, versions, password, or expiry."
  >
    {#snippet actions()}
      <Button size="xs" variant="ghost" disabled={refreshing} onclick={() => void handleRefresh()}>
        {#if refreshing}
          <Spinner size={12} />
        {:else}
          <Icon icon={RefreshIcon} size={12} />
        {/if}
        {refreshing ? 'Refreshing…' : 'Refresh'}
      </Button>
      {#if revocableArtifacts.length > 0}
        <Button size="xs" variant="destructive" disabled={revokingAll} onclick={() => void revokeAll()}>
          Revoke All
        </Button>
      {/if}
    {/snippet}

    {#if hosts.length === 0 && artifacts.length === 0}
      <p class="text-sm text-muted">Pair a share host below to start publishing artifacts.</p>
    {:else}
      {#if artifacts.length > 0 || hosts.length > 1}
        <div class="flex flex-wrap items-center gap-2">
          <SearchInput
            class="min-w-48 flex-1"
            placeholder="Filter by title, slug, or project…"
            aria-label="Filter shared artifacts"
            bind:value={query}
          />
          {#if hosts.length > 1}
            <Select
              class="w-44 shrink-0"
              aria-label="Filter by share host"
              value={hostFilter}
              items={hostSelectItems}
              onValueChange={(value) => (hostFilter = value)}
            />
          {/if}
          {#if activeProject}
            <ToggleChip pressed={onlyThisProject} onclick={() => (onlyThisProject = !onlyThisProject)}>
              This Project
            </ToggleChip>
          {/if}
        </div>
      {/if}

      {#if filteredArtifacts.length === 0}
        <p class="text-sm text-muted">
          {artifacts.length === 0 ? 'No live shared artifacts yet.' : 'No artifacts match the current filter.'}
        </p>
      {:else}
        <SettingList>
          {#each filteredArtifacts as artifact (`${artifact.hostId}:${artifact.id}`)}
            {@const subtitle = artifact.project
              ? folderName(artifact.project)
              : subdomainFromUrl(artifact.url, artifact.id)}
            <button
              type="button"
              class="flex min-h-11 w-full cursor-pointer items-center gap-2.5 bg-transparent px-3 py-2 text-left outline-none hover:bg-raised focus-visible:shadow-focus-ring"
              onclick={() => openArtifact(artifact)}
            >
              <span class="min-w-0 truncate text-sm font-medium text-fg">{artifact.title}</span>
              <Badge>v{artifact.activeVersion}</Badge>
              {#if artifact.passwordProtected}
                <Icon icon={LockPasswordIcon} size={12} class="shrink-0 text-muted" />
              {/if}
              {#if subtitle}
                <span class="hidden min-w-0 truncate font-mono text-xs text-subtle sm:inline" title={subtitle}>
                  {subtitle}
                </span>
              {/if}
              <span class="ml-auto flex shrink-0 items-center gap-3">
                <span class="hidden font-mono text-xs text-muted sm:inline">{formatBytes(artifact.totalBytes)}</span>
                <span class="font-mono text-xs text-subtle">{formatExpiryCountdown(artifact.expiresAt)}</span>
                <Icon icon={ArrowRight01Icon} size={13} class="text-subtle" />
              </span>
            </button>
          {/each}
        </SettingList>
      {/if}
    {/if}
  </SettingsSection>

  <ShareHostsSection
    onHostRemoved={(hostId) => {
      if (hostFilter === hostId) hostFilter = ALL_HOSTS
    }}
  />

  <SettingsSection title="Publish Defaults">
    {#snippet description()}
      Defaults applied when agents stage and publish artifacts from this machine. Saved to the
      <code class="font-mono text-fg">sharing</code> section of global
      <code class="font-mono text-fg">settings.jsonc</code>.
    {/snippet}
    {#snippet actions()}
      <Button size="xs" variant="outline" onclick={() => void openGlobalSettingsFile()}>Edit settings.jsonc</Button>
    {/snippet}

    {#if defaultsError}
      <p class="text-sm text-danger" role="alert">{defaultsError}</p>
    {/if}

    <SettingRow label="Default Expiry" description="Initial lifetime applied when publishing a new artifact.">
      <Select
        class="w-48 shrink-0"
        aria-label="Default expiry"
        value={(shareDefaults?.defaultExpiry ?? 'days30') as ArtifactExpiry}
        items={EXPIRY_OPTIONS}
        disabled={savingDefaults || !shareDefaults}
        onValueChange={(value) => void savePublishDefaults({ defaultExpiry: value as ArtifactExpiry })}
      />
    </SettingRow>

    <SettingRow
      label="Scrub Local Paths"
      description="Rewrites local filesystem paths found in staged artifacts before upload."
      as="div"
    >
      <Switch
        aria-label="Scrub local paths"
        checked={shareDefaults?.scrubLocalPaths ?? true}
        disabled={savingDefaults || !shareDefaults}
        onCheckedChange={(checked) => void savePublishDefaults({ scrubLocalPaths: checked })}
      />
    </SettingRow>

    <SettingRow label="Secret Detection Policy" description="How secret-scan findings affect artifact publishing.">
      <Select
        class="w-52 shrink-0"
        aria-label="Secret detection policy"
        value={(shareDefaults?.secretPolicy ?? 'warnConfirm') as SecretPolicy}
        items={SECRET_POLICY_ITEMS}
        disabled={savingDefaults || !shareDefaults}
        onValueChange={(value) => void savePublishDefaults({ secretPolicy: value as SecretPolicy })}
      />
    </SettingRow>

    <SettingRow
      label="Allow Per-Artifact Auto-Approve"
      description="Allows approving subsequent version updates to an existing artifact without prompting each time."
      as="div"
    >
      <Switch
        aria-label="Allow per-artifact auto-approve"
        checked={shareDefaults?.allowAutoApprove ?? true}
        disabled={savingDefaults || !shareDefaults}
        onCheckedChange={(checked) => void savePublishDefaults({ allowAutoApprove: checked })}
      />
    </SettingRow>
  </SettingsSection>
{/if}
