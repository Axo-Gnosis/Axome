import type { ToneStatus } from '$lib/components/ui/status-dot'
import type { AxoAccountUsage, AxoProvider, AxoUsageLimit } from '$lib/types/backend'
import { timeAgo } from '$lib/utils/date'

export type UsageTone = 'normal' | 'warning' | 'danger'

export interface WindowLabelParts {
  title: string
  scope: string | null
  compact: string
  inline: string
}

export interface FormattedReset {
  compact: string
  full: string
}

interface FormattedLimit {
  value: string
  detail: string | null
  countOnly: boolean
}

export interface AccountSummary {
  provider: AxoProvider
  usage: AxoAccountUsage | null
  name: string
  expired: boolean
  /** The fullest usage window, or the first reported count if no fraction is known. */
  headline: AxoUsageLimit | null
  tone: UsageTone
}

export interface AccountsSummary {
  /** Signed-in usage-capable accounts, sorted worst-first. */
  accounts: AccountSummary[]
  /** Login-capable accounts that are currently signed out. */
  signedOut: AxoProvider[]
  status: ToneStatus
}

const KNOWN_ACCOUNTS: Record<string, { name: string; subtitle: string }> = {
  'anthropic-auth': { name: 'Claude', subtitle: 'Claude models with your subscription' },
  'openai-codex': { name: 'ChatGPT', subtitle: 'Codex models with your ChatGPT plan' },
  'google-antigravity': { name: 'Antigravity', subtitle: 'Chat models with your Antigravity subscription' }
}

const HOUR_MS = 3_600_000
const DAY_MS = 24 * HOUR_MS
const WEEK_MS = 7 * DAY_MS
const ISO_CURRENCY = /^[A-Z]{3}$/

export function accountDisplayName(id: string): string {
  return KNOWN_ACCOUNTS[id]?.name ?? id
}

export function accountSubtitle(id: string): string | null {
  return KNOWN_ACCOUNTS[id]?.subtitle ?? null
}

export function isSignedInAccount(provider: AxoProvider): boolean {
  return provider.source.kind === 'oauth'
}

export function isExpiredAccount(provider: AxoProvider): boolean {
  return provider.source.kind === 'oauth' && provider.status.kind === 'error'
}

/** Spend meters never warn; a window is danger once full and warning from `warnAt` percent. */
export function limitTone(limit: AxoUsageLimit, warnAt: number | null): UsageTone {
  if (limit.spend !== null || limit.used === null) return 'normal'
  if (limit.used >= 1) return 'danger'
  return warnAt !== null && limit.used * 100 >= warnAt ? 'warning' : 'normal'
}

export function formatWindowParts(limit: AxoUsageLimit): WindowLabelParts {
  const isFiveHour =
    limit.windowMs !== null
      ? Math.abs(limit.windowMs - 5 * HOUR_MS) <= 5 * 60_000
      : limit.label.toLowerCase().includes('5 hour')
  const isWeekly =
    limit.windowMs !== null
      ? Math.abs(limit.windowMs - WEEK_MS) <= HOUR_MS
      : limit.label.toLowerCase().includes('7 day')

  if (!isFiveHour && !isWeekly) {
    const scope = limit.model === limit.label ? null : limit.model
    const scoped = scope ? `${limit.label} · ${scope}` : limit.label
    return { title: limit.label, scope, compact: scoped, inline: scoped }
  }
  const name = isFiveHour ? '5-hour' : 'Weekly'
  return {
    title: isFiveHour ? '5-hour window' : 'Weekly',
    scope: limit.model ?? 'all models',
    compact: limit.model ? `${name} · ${limit.model}` : name,
    inline: limit.model ? `${limit.model} ${name.toLowerCase()}` : name.toLowerCase()
  }
}

function plainAmount(amount: number): string {
  return Number.isInteger(amount) ? String(amount) : amount.toFixed(2).replace(/\.?0+$/, '')
}

function formatMoney(amount: number, currency: string): string {
  if (ISO_CURRENCY.test(currency)) {
    try {
      const decimals = Number.isInteger(amount) ? 0 : 2
      return new Intl.NumberFormat('en-US', {
        style: 'currency',
        currency,
        minimumFractionDigits: decimals,
        maximumFractionDigits: 2
      }).format(amount)
    } catch {
      // Fall through to plain formatting for unrecognized currency codes.
    }
  }
  return `${plainAmount(amount)} ${currency}`
}

function remainingCount(limit: AxoUsageLimit): string | null {
  return limit.spend === null && limit.used === null ? (limit.remaining ?? null) : null
}

export function formatLimit(limit: AxoUsageLimit): FormattedLimit {
  const { spend, used } = limit
  if (spend !== null) {
    const value = ISO_CURRENCY.test(spend.currency) ? formatMoney(spend.used, spend.currency) : plainAmount(spend.used)
    const detail = spend.limit !== null ? `of ${formatMoney(spend.limit, spend.currency)}` : null
    return { value, detail, countOnly: false }
  }
  const remaining = remainingCount(limit)
  if (remaining !== null) return { value: `${remaining} remaining`, detail: null, countOnly: true }
  return { value: used === null ? '-' : `${Math.round(Math.max(0, used) * 100)}%`, detail: null, countOnly: false }
}

function formatCountdown(ms: number): string {
  const totalMinutes = Math.max(1, Math.round(ms / 60_000))
  const hours = Math.floor(totalMinutes / 60)
  const minutes = totalMinutes % 60
  if (hours === 0) return `in ${minutes}m`
  if (minutes === 0) return `in ${hours}h`
  return `in ${hours}h ${minutes}m`
}

export function formatReset(resetsAt: number | null, nowMs: number): FormattedReset | null {
  if (resetsAt === null) return null
  const delta = resetsAt - nowMs
  if (delta <= 0) return { compact: 'now', full: 'resets soon' }

  const date = new Date(resetsAt)
  const clock = date.toLocaleTimeString('en-US', { hour: '2-digit', minute: '2-digit', hourCycle: 'h23' })
  if (delta < DAY_MS) {
    return { compact: clock, full: `resets ${clock} · ${formatCountdown(delta)}` }
  }
  const day =
    delta < WEEK_MS
      ? date.toLocaleDateString('en-US', { weekday: 'short' })
      : date.toLocaleDateString('en-US', { month: 'short', day: 'numeric' })
  const label = `${day} ${clock}`
  return { compact: label, full: `resets ${label}` }
}

/** "Updated 2m ago" from the newer of the fetched and observed times; null before any report. */
export function formatUpdatedAge(usage: AxoAccountUsage | null | undefined, nowMs: number): string | null {
  const at = Math.max(usage?.fetchedAt ?? 0, usage?.observedAt ?? 0)
  if (!at) return null
  const age = timeAgo(at, nowMs)
  return age === 'now' ? 'Updated just now' : `Updated ${age}`
}

function headlineLimit(usage: AxoAccountUsage | null): AxoUsageLimit | null {
  if (!usage) return null
  let fullest: AxoUsageLimit | null = null
  let firstCount: AxoUsageLimit | null = null
  for (const limit of usage.limits) {
    if (remainingCount(limit) !== null) firstCount ??= limit
    if (limit.spend !== null || limit.used === null) continue
    if (fullest === null || limit.used > (fullest.used ?? -1)) fullest = limit
  }
  return fullest ?? firstCount
}

function summarizeOne(provider: AxoProvider, usage: AxoAccountUsage | null, warnAt: number | null): AccountSummary {
  const expired = isExpiredAccount(provider)
  const headline = expired ? null : headlineLimit(usage)
  const tone: UsageTone = expired ? 'danger' : headline ? limitTone(headline, warnAt) : 'normal'
  return { provider, usage, name: accountDisplayName(provider.id), expired, headline, tone }
}

function compareSeverity(a: AccountSummary, b: AccountSummary): number {
  if (a.expired !== b.expired) return a.expired ? -1 : 1
  const aUsed = a.headline?.used ?? -1
  const bUsed = b.headline?.used ?? -1
  if (aUsed !== bUsed) return bUsed - aUsed
  if (Boolean(a.headline) !== Boolean(b.headline)) return a.headline ? -1 : 1
  return a.name.localeCompare(b.name)
}

function summaryStatus(accounts: AccountSummary[], nowMs: number): ToneStatus {
  const leading = accounts[0]
  if (!leading) return { tone: 'idle', text: 'No active subscriptions' }
  if (leading.expired) return { tone: 'danger', text: `${leading.name} sign-in expired` }
  const { name, headline, tone } = leading
  if (!headline) {
    return { tone: 'idle', text: accounts.length === 1 ? `${name} signed in` : `${accounts.length} accounts signed in` }
  }
  const window = formatWindowParts(headline).inline
  if (tone === 'danger') {
    const reset = formatReset(headline.resetsAt, nowMs)
    return { tone, text: `${name} ${window} limit${reset ? ` · back ${reset.compact}` : ''}` }
  }
  const { value, countOnly } = formatLimit(headline)
  return { tone: tone === 'warning' ? 'waiting' : 'idle', text: `${name} ${window}${countOnly ? ' · ' : ' at '}${value}` }
}

export function summarizeAccounts(
  providers: AxoProvider[],
  usage: Record<string, AxoAccountUsage>,
  warnAt: number | null,
  nowMs: number
): AccountsSummary {
  const accounts = providers
    .filter((provider) => provider.supportsUsage && isSignedInAccount(provider))
    .map((provider) => summarizeOne(provider, usage[provider.id] ?? null, warnAt))
    .sort(compareSeverity)

  const signedOut = providers
    .filter((provider) => provider.login && !isSignedInAccount(provider))
    .sort((a, b) => accountDisplayName(a.id).localeCompare(accountDisplayName(b.id)))

  return { accounts, signedOut, status: summaryStatus(accounts, nowMs) }
}
