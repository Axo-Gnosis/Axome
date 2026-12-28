import type { ToneStatus } from '$lib/components/ui/status-dot'
import type { AxoAccountUsage, AxoProvider, AxoUsageLimit, PinnedUsageLimit } from '$lib/types/backend'
import { timeAgo } from '$lib/utils/date'
import { isAccount, providerLabel } from './providers'

export type UsageTone = 'normal' | 'warning' | 'danger'

export interface WindowLabelParts {
  title: string
  scope: string | null
  shortTitle: string
  inline: string
}

export interface FormattedReset {
  compact: string
  full: string
  /** "in 4h 21m" or "in 5 days"; null once the reset time has passed. */
  countdown: string | null
}

interface FormattedLimit {
  value: string
  detail: string | null
  countOnly: boolean
}

export interface AccountSummary {
  provider: AxoProvider
  usage: AxoAccountUsage | null
  /** Display name with attribution. */
  name: string
  /** The account has a credential problem; it outranks every usage warning. */
  needsAttention: boolean
  /** The fullest usage window, or the first reported count if no fraction is known. */
  headline: AxoUsageLimit | null
  tone: UsageTone
}

export interface TrackedLimit {
  account: AccountSummary
  limit: AxoUsageLimit | null
  tone: UsageTone
  pinned: boolean
}

export interface AccountsSummary {
  /** Signed-in (or faulted) usage-capable accounts, sorted worst-first. */
  accounts: AccountSummary[]
  /** The limit/account driving the rail glyph and status line (pinned limit if present, else worst-first). */
  tracked: TrackedLimit | null
  /** First account with a credential problem, if any. */
  attention: AccountSummary | null
  status: ToneStatus
}

const HOUR_MS = 3_600_000
const DAY_MS = 24 * HOUR_MS
const WEEK_MS = 7 * DAY_MS
const ISO_CURRENCY = /^[A-Z]{3}$/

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
    return { title: limit.label, scope, shortTitle: limit.label, inline: scoped }
  }
  const name = isFiveHour ? '5-hour' : 'Weekly'
  return {
    title: isFiveHour ? '5-hour window' : 'Weekly',
    scope: limit.model ?? 'all models',
    shortTitle: name,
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
  if (ms >= DAY_MS) {
    const days = Math.round(ms / DAY_MS)
    return `in ${days} ${days === 1 ? 'day' : 'days'}`
  }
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
  if (delta <= 0) return { compact: 'now', full: 'resets soon', countdown: null }
  const countdown = formatCountdown(delta)

  const date = new Date(resetsAt)
  const clock = date.toLocaleTimeString('en-US', { hour: '2-digit', minute: '2-digit', hourCycle: 'h23' })
  if (delta < DAY_MS) {
    return { compact: clock, full: `resets ${clock} · ${countdown}`, countdown }
  }
  const day =
    delta < WEEK_MS
      ? date.toLocaleDateString('en-US', { weekday: 'short' })
      : date.toLocaleDateString('en-US', { month: 'short', day: 'numeric' })
  const label = `${day} ${clock}`
  return { compact: label, full: `resets ${label}`, countdown }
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
  const needsAttention = provider.problem !== null
  const headline = needsAttention ? null : headlineLimit(usage)
  const tone: UsageTone = needsAttention ? 'danger' : headline ? limitTone(headline, warnAt) : 'normal'
  return { provider, usage, name: providerLabel(provider), needsAttention, headline, tone }
}

function compareSeverity(a: AccountSummary, b: AccountSummary): number {
  if (a.needsAttention !== b.needsAttention) return a.needsAttention ? -1 : 1
  const aUsed = a.headline?.used ?? -1
  const bUsed = b.headline?.used ?? -1
  if (aUsed !== bUsed) return bUsed - aUsed
  if (Boolean(a.headline) !== Boolean(b.headline)) return a.headline ? -1 : 1
  return a.name.localeCompare(b.name)
}

function resolveTracked(
  accounts: AccountSummary[],
  pinned: PinnedUsageLimit | null,
  warnAt: number | null
): TrackedLimit | null {
  if (pinned) {
    const account = accounts.find((entry) => entry.provider.id === pinned.providerId)
    if (account) {
      if (account.needsAttention) return { account, limit: null, tone: 'danger', pinned: true }
      const limit = account.usage?.limits.find((entry) => entry.id === pinned.limitId) ?? null
      if (limit) return { account, limit, tone: limitTone(limit, warnAt), pinned: true }
    }
  }
  const leading = accounts[0]
  if (!leading) return null
  return { account: leading, limit: leading.headline, tone: leading.tone, pinned: false }
}

function summaryStatus(accounts: AccountSummary[], tracked: TrackedLimit | null, nowMs: number): ToneStatus {
  if (!tracked) return { tone: 'idle', text: 'No active subscriptions' }
  const { account, limit, tone } = tracked
  if (account.needsAttention) return { tone: 'danger', text: `${account.name} needs attention` }
  if (!limit) {
    return {
      tone: 'idle',
      text: accounts.length === 1 ? `${account.name} signed in` : `${accounts.length} accounts signed in`
    }
  }
  const window = formatWindowParts(limit).inline
  if (tone === 'danger') {
    const reset = formatReset(limit.resetsAt, nowMs)
    return { tone, text: `${account.name} ${window} limit${reset ? ` · back ${reset.compact}` : ''}` }
  }
  const { value, countOnly } = formatLimit(limit)
  return {
    tone: tone === 'warning' ? 'waiting' : 'idle',
    text: `${account.name} ${window}${countOnly ? ' · ' : ' at '}${value}`
  }
}

export function summarizeAccounts(
  providers: AxoProvider[],
  usage: Record<string, AxoAccountUsage>,
  warnAt: number | null,
  nowMs: number,
  pinned: PinnedUsageLimit | null = null
): AccountsSummary {
  const accounts = providers
    .filter(
      (provider) =>
        provider.supportsUsage && isAccount(provider) && (provider.state === 'signedIn' || provider.problem !== null)
    )
    .map((provider) => summarizeOne(provider, usage[provider.id] ?? null, warnAt))
    .sort(compareSeverity)

  const tracked = resolveTracked(accounts, pinned, warnAt)
  const attention = accounts.find((account) => account.needsAttention) ?? null

  return { accounts, tracked, attention, status: summaryStatus(accounts, tracked, nowMs) }
}
