import { backend } from '$lib/api/backend'
import { formatCount } from '$lib/features/chat/format'
import { confirmAsync } from '$lib/features/confirm/service.svelte'
import { notify } from '$lib/features/notifications/state.svelte'
import { openArtifactSettings, openSettingsPage } from '$lib/features/settings/dialog/actions'
import { closeArtifactDetail, closeSettings } from '$lib/features/settings/dialog/state.svelte'
import { platform } from '$lib/platform'
import type { ArtifactSummary } from '$lib/types/backend'
import { getErrorMessage } from '$lib/utils/client-error'
import { ARTIFACT_SCHEME } from '$lib/utils/urls'
import { findSharedArtifact, getShareHosts, sharePairForm } from './state.svelte'

export type AttachArtifactHandler = (artifactId: string, machineHost: string | null) => boolean

let attachHandler: AttachArtifactHandler | null = null

export function openSharedArtifact(artifactId: string, hostId?: string | null, machineHost?: string | null): void {
  const found = findSharedArtifact(artifactId, hostId, machineHost)
  const hosts = getShareHosts(machineHost)
  const resolvedHostId = hostId ?? found?.hostId ?? hosts.find((host) => host.isDefault)?.id ?? hosts[0]?.id ?? ''
  openArtifactSettings({
    hostId: resolvedHostId,
    id: artifactId,
    title: found?.title ?? artifactId,
    machineHost: machineHost ?? null
  })
}

export function openSharingSettings(): void {
  closeArtifactDetail()
  openSettingsPage('sharing')
}

export function openSharePairLink(link: string): void {
  sharePairForm.input = link
  openSharingSettings()
}

export async function confirmRevokeArtifact(
  artifact: { id: string; hostId: string; title: string; url?: string | null },
  machineHost?: string | null,
  options?: { message?: string; onBusyChange?: (busy: boolean) => void }
): Promise<boolean> {
  try {
    const confirmed = await confirmAsync({
      title: `Revoke “${artifact.title}”?`,
      message:
        options?.message ??
        `Removes ${artifact.url ?? artifact.id} and invalidates all versions on the share host. This cannot be undone.`,
      confirmLabel: 'Revoke',
      run: async () => {
        options?.onBusyChange?.(true)
        try {
          await backend.share.revoke(artifact.hostId, artifact.id, machineHost ?? null)
        } finally {
          options?.onBusyChange?.(false)
        }
      }
    })
    if (confirmed) notify.info('Artifact revoked', artifact.title)
    return confirmed
  } catch (error) {
    notify.error('Revoke failed', getErrorMessage(error))
    return false
  }
}

export async function confirmRevokeAllArtifacts(
  artifacts: ArtifactSummary[],
  machineHost?: string | null,
  options?: { scopeLabel?: string; onBusyChange?: (busy: boolean) => void }
): Promise<boolean> {
  if (artifacts.length === 0) return false
  const hostIds = [...new Set(artifacts.map((artifact) => artifact.hostId))]
  const count = artifacts.length
  const scopeLabel = options?.scopeLabel ?? formatCount(hostIds.length, 'host')
  const title = count === 1 ? 'Revoke 1 shared artifact?' : `Revoke all ${formatCount(count, 'shared artifact')}?`
  try {
    const confirmed = await confirmAsync({
      title,
      message: `Removes all ${formatCount(count, 'live artifact')} on ${scopeLabel}. Existing links will stop working immediately.`,
      confirmLabel: 'Revoke All',
      run: async () => {
        options?.onBusyChange?.(true)
        try {
          const results = await Promise.allSettled(
            hostIds.map((hostId) => backend.share.revokeAll(hostId, machineHost ?? null))
          )
          const failed = results.find((result): result is PromiseRejectedResult => result.status === 'rejected')
          if (failed) throw failed.reason
        } finally {
          options?.onBusyChange?.(false)
        }
      }
    })
    if (confirmed) notify.info('Shared artifacts revoked', `Removed ${formatCount(count, 'artifact')}.`)
    return confirmed
  } catch (error) {
    notify.error('Revoke all failed', getErrorMessage(error))
    return false
  }
}

export function registerAttachArtifactHandler(handler: AttachArtifactHandler): () => void {
  attachHandler = handler
  return () => {
    if (attachHandler === handler) attachHandler = null
  }
}

export function requestAttachArtifact(artifactId: string, machineHost: string | null): void {
  const ref = `${ARTIFACT_SCHEME}${artifactId}`
  if (attachHandler?.(artifactId, machineHost)) {
    closeSettings()
    return
  }
  const reason = attachHandler ? 'no matching chat is open' : 'no chat is open'
  void platform.clipboard
    .writeText(ref)
    .then(() => {
      notify.info('Copied artifact reference', `${ref} copied to clipboard because ${reason}.`)
    })
    .catch((error) => {
      notify.error('Copy artifact reference failed', getErrorMessage(error))
    })
  closeSettings()
}
