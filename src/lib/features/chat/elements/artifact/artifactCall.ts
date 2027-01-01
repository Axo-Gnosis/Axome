import type { ArtifactCsp, ChatArtifactPublishResult } from '$lib/types/backend'
import { isHtmlFile } from '$lib/utils/paths'
import { record } from '$lib/utils/record'

export function isArtifactPublishArgs(args: unknown): boolean {
  return record(args).action === 'publish'
}

export function artifactSource(args: unknown): string | null {
  const source = record(args).source
  if (typeof source !== 'string') return null
  const trimmed = source.trim()
  return trimmed || null
}

export function pickEntryFile(
  files: readonly { path: string; isEntry: boolean }[]
): { path: string; isEntry: boolean } | null {
  return files.find((file) => file.isEntry) ?? files.find((file) => isHtmlFile(file.path)) ?? null
}

function parseCsp(value: unknown): ArtifactCsp {
  const c = record(value)
  if (c.kind === 'external') {
    const list = (item: unknown) => (Array.isArray(item) ? item.filter((v): v is string => typeof v === 'string') : [])
    return {
      kind: 'external',
      connectSrc: list(c.connectSrc),
      imgSrc: list(c.imgSrc),
      scriptSrc: list(c.scriptSrc)
    }
  }
  return { kind: 'selfContained' }
}

export function parsePublishResult(details: unknown): ChatArtifactPublishResult | null {
  const d = record(details)
  if (typeof d.status !== 'string' || typeof d.hostId !== 'string' || typeof d.title !== 'string') return null
  return {
    status: d.status,
    hostId: d.hostId,
    id: typeof d.id === 'string' ? d.id : null,
    url: typeof d.url === 'string' ? d.url : null,
    version: typeof d.version === 'number' && Number.isFinite(d.version) ? d.version : null,
    title: d.title,
    totalBytes: typeof d.totalBytes === 'number' && Number.isFinite(d.totalBytes) ? d.totalBytes : 0,
    deltaBytes: typeof d.deltaBytes === 'number' && Number.isFinite(d.deltaBytes) ? d.deltaBytes : 0,
    fileCount: typeof d.fileCount === 'number' && Number.isFinite(d.fileCount) ? d.fileCount : 0,
    autoApproved: d.autoApproved === true,
    autoApproveEnabled: d.autoApproveEnabled === true,
    passwordProtected: d.passwordProtected === true,
    csp: parseCsp(d.csp),
    expiresAt: typeof d.expiresAt === 'string' ? d.expiresAt : null,
    declineReason: typeof d.declineReason === 'string' ? d.declineReason : null
  }
}
