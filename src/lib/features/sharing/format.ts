import type { ToneStatus } from '$lib/components/ui/status-dot'
import type { ArtifactCsp, ArtifactExpiry, ShareHostStatus } from '$lib/types/backend'

const MINUTE = 60_000
const HOUR = 60 * MINUTE
const DAY = 24 * HOUR

export const EXPIRY_OPTIONS: readonly { value: ArtifactExpiry; label: string }[] = [
  { value: 'hours24', label: '24 hours' },
  { value: 'days7', label: '7 days' },
  { value: 'days30', label: '30 days' },
  { value: 'days90', label: '90 days' },
  { value: 'never', label: 'Never' }
]

export function expiryOptionsFor(allowNeverExpire: boolean): readonly { value: ArtifactExpiry; label: string }[] {
  return allowNeverExpire ? EXPIRY_OPTIONS : EXPIRY_OPTIONS.filter((opt) => opt.value !== 'never')
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 1024) return `${Math.max(0, Number.isFinite(bytes) ? Math.round(bytes) : 0)} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1).replace(/\.0$/, '')} KiB`
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1).replace(/\.0$/, '')} MiB`
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2).replace(/\.?0+$/, '')} GiB`
}

export function formatRetention(limit: number | null | undefined): string {
  if (limit === null || limit === undefined) return 'Unlimited'
  if (limit === 0) return 'Overwrite only'
  return `Keep last ${limit}`
}

export function formatExpiryCountdown(expiresAt: string | null | undefined, nowMs = Date.now()): string {
  if (!expiresAt) return 'Never'
  const ts = new Date(expiresAt).getTime()
  if (!Number.isFinite(ts)) return '—'
  const remaining = ts - nowMs
  if (remaining <= 0) return 'Expired'
  if (remaining < MINUTE) return '<1m left'
  if (remaining < HOUR) return `${Math.floor(remaining / MINUTE)}m left`
  if (remaining < DAY) return `${Math.floor(remaining / HOUR)}h left`
  return `${Math.floor(remaining / DAY)}d left`
}

export function formatExpiryLabel(expiry: ArtifactExpiry): string {
  return EXPIRY_OPTIONS.find((opt) => opt.value === expiry)?.label ?? expiry
}

export function subdomainFromUrl(url: string, fallbackId: string): string {
  try {
    const { hostname } = new URL(url)
    const dot = hostname.indexOf('.')
    return dot > 0 ? hostname.slice(0, dot) : hostname || fallbackId
  } catch {
    return fallbackId
  }
}

export function joinArtifactUrl(baseUrl: string, filePath: string): string {
  const base = baseUrl.replace(/\/+$/, '')
  const rel = filePath.replace(/^\/+/, '').split('/').map(encodeURIComponent).join('/')
  return `${base}/${rel}`
}

export function isShareSlugTaken(error: unknown): boolean {
  const kind = (error as { kind?: unknown } | null)?.kind
  return kind === 'shareSlugTaken'
}

export function hostStatusTone(status: ShareHostStatus | undefined): ToneStatus {
  if (!status) return { tone: 'idle', text: 'Checking…' }
  if (status.connected) {
    return {
      tone: 'success',
      text:
        status.route === 'direct' ? 'Connected · direct' : status.route === 'relay' ? 'Connected · relay' : 'Connected'
    }
  }
  return { tone: 'waiting', text: status.error ? `Unreachable · ${status.error}` : 'Unreachable' }
}

export function cspExternalOrigins(csp: ArtifactCsp): string[] {
  if (csp.kind === 'selfContained') return []
  return [...new Set([...csp.connectSrc, ...csp.imgSrc, ...csp.scriptSrc])]
}

export function cspSummary(csp: ArtifactCsp): string {
  if (csp.kind === 'selfContained') return 'Self-contained CSP'
  const origins = cspExternalOrigins(csp)
  return origins.length ? `External: ${origins.join(', ')}` : 'External CSP'
}
