import test, { describe } from 'node:test'
import assert from 'node:assert/strict'
import type { AxoProvider, AxoUsageLimit } from '$lib/types/backend'
import { formatLimit, formatReset, formatUpdatedAge, summarizeAccounts } from './format'

const NAMES: Record<string, string> = { 'anthropic-auth': 'Claude subscription', 'openai-codex': 'OpenAI Codex' }

/** A signed-in login account unless overridden. */
function makeProvider(overrides: Partial<AxoProvider> & { id: string }): AxoProvider {
  return {
    name: NAMES[overrides.id] ?? overrides.id,
    via: null,
    origin: null,
    originProject: false,
    hides: null,
    methods: { key: null, login: true, external: false },
    state: 'signedIn',
    source: { kind: 'oauth' },
    actions: { setKey: false, login: true, logout: true },
    problem: null,
    supportsUsage: true,
    driver: false,
    models: 3,
    shown: 3,
    blockedBy: [],
    ...overrides
  }
}

const SIGNED_OUT = {
  state: 'signedOut',
  source: null,
  actions: { setKey: false, login: true, logout: false }
} satisfies Partial<AxoProvider>

function makeLimit(overrides: Partial<AxoUsageLimit> & { id: string; label: string }): AxoUsageLimit {
  return {
    used: null,
    resetsAt: null,
    windowMs: null,
    model: null,
    spend: null,
    ...overrides
  }
}

describe('summarizeAccounts', () => {
  const NOW = new Date(2026, 10, 27, 16, 26, 0).getTime()

  test('hides applet when no usage-capable account is signed in', () => {
    const signedOut = makeProvider({ id: 'anthropic-auth', ...SIGNED_OUT })
    // Signed out but managed elsewhere: no login shortcut to offer.
    const external = makeProvider({
      id: 'external-cli',
      methods: { key: null, login: false, external: true },
      ...SIGNED_OUT,
      actions: { setKey: false, login: false, logout: false }
    })
    // Key-only providers are never accounts.
    const keyOnly = makeProvider({
      id: 'key-only',
      methods: { key: { env: ['KEY_ONLY_API_KEY'], optional: false }, login: false, external: false },
      state: 'signedIn',
      source: { kind: 'apiKey' },
      actions: { setKey: true, login: false, logout: true }
    })
    const summary = summarizeAccounts([signedOut, external, keyOnly], {}, 80, NOW)
    assert.equal(summary.accounts.length, 0)
    assert.equal(summary.tracked, null)
    assert.equal(summary.attention, null)
  })

  test('picks worst window across multiple accounts and ignores spend meters for gauge', () => {
    const claude = makeProvider({ id: 'anthropic-auth' })
    const codex = makeProvider({ id: 'openai-codex' })
    const summary = summarizeAccounts(
      [claude, codex],
      {
        'anthropic-auth': {
          plan: 'Max 5x',
          account: 'you@example.com',
          fetchedAt: NOW - 180_000,
          observedAt: null,
          limits: [
            makeLimit({ id: '5h', label: '5 hours', used: 0.62, windowMs: 5 * 3_600_000 }),
            makeLimit({
              id: 'spend',
              label: 'Extra usage',
              used: 0.99,
              spend: { used: 49.5, limit: 50, currency: 'USD' }
            })
          ]
        },
        'openai-codex': {
          plan: 'plus',
          account: 'you@example.com',
          fetchedAt: NOW - 60_000,
          observedAt: null,
          limits: [
            makeLimit({ id: 'primary', label: '5 hours', used: 0.24, windowMs: 5 * 3_600_000 }),
            makeLimit({ id: 'secondary', label: '7 days', used: 0.91, windowMs: 7 * 86_400_000 })
          ]
        }
      },
      80,
      NOW
    )
    assert.equal(summary.accounts.length, 2)
    assert.deepEqual(
      summary.accounts.map((a) => a.name),
      ['OpenAI Codex', 'Claude subscription']
    )
    assert.equal(summary.accounts[0].headline?.used, 0.91)
    assert.equal(summary.accounts[0].tone, 'warning')
    assert.deepEqual(summary.status, { tone: 'waiting', text: 'OpenAI Codex weekly at 91%' })
  })

  test('shows the tightest model quota only for a signed-in usage-capable account', () => {
    const id = 'model-quota-provider'
    const provider = makeProvider({ id })
    const usage = {
      [id]: {
        plan: null,
        account: null,
        fetchedAt: NOW,
        observedAt: null,
        limits: [
          makeLimit({ id: 'count', label: 'Quota', model: 'Other', remaining: '0' }),
          makeLimit({ id: 'standard', label: 'Quota', model: 'Standard', used: 0.34 }),
          makeLimit({ id: 'pro', label: 'Quota', model: 'Pro', used: 0.93, remaining: '5' })
        ]
      }
    }
    const summary = summarizeAccounts([provider], usage, 80, NOW)
    assert.equal(summary.accounts[0].headline?.id, 'pro')
    assert.deepEqual(summary.status, { tone: 'waiting', text: `${id} Quota · Pro at 93%` })
    for (const unavailable of [makeProvider({ id, ...SIGNED_OUT }), makeProvider({ id, supportsUsage: false })]) {
      assert.equal(summarizeAccounts([unavailable], usage, 80, NOW).accounts.length, 0)
    }
  })

  test('surfaces a remaining-only quota, including zero, without a gauge or warning', () => {
    const id = 'model-quota-provider'
    const provider = makeProvider({ id })
    const noReport = makeProvider({ id: 'a-no-report' })
    for (const remaining of ['12', '0', '9007199254740993', '18446744073709551615']) {
      const limit = makeLimit({ id: 'pro', label: 'Quota', model: 'Pro', remaining })
      const value = `${remaining} remaining`
      assert.deepEqual(formatLimit(limit), { value, detail: null, countOnly: true })
      const summary = summarizeAccounts(
        [noReport, provider],
        { [id]: { plan: null, account: null, fetchedAt: NOW, observedAt: null, limits: [limit] } },
        80,
        NOW
      )
      assert.equal(summary.accounts[0].headline, limit)
      assert.equal(summary.accounts[0].tone, 'normal')
      assert.deepEqual(summary.status, { tone: 'idle', text: `${id} Quota · Pro · ${value}` })
    }
  })

  test('respects null warnAt threshold while still surfacing 100% limits as danger', () => {
    const resetAt = NOW + 2 * 3_600_000 + 14 * 60_000
    const account = makeProvider({ id: 'anthropic-auth' })
    const report = (used: number, resetsAt: number | null = null) => ({
      'anthropic-auth': {
        plan: 'Max 5x',
        account: null,
        fetchedAt: NOW,
        observedAt: null,
        limits: [makeLimit({ id: '5h', label: '5 hours', used, resetsAt, windowMs: 5 * 3_600_000 })]
      }
    })
    assert.deepEqual(summarizeAccounts([account], report(0.92), null, NOW).status, {
      tone: 'idle',
      text: 'Claude subscription 5-hour at 92%'
    })

    const hit = summarizeAccounts([account], report(1, resetAt), null, NOW)
    assert.equal(hit.accounts[0].headline?.used, 1)
    assert.equal(hit.accounts[0].tone, 'danger')
    assert.equal(hit.status.tone, 'danger')
    assert.match(hit.status.text, /^Claude subscription 5-hour limit · back /)
  })

  test('signed-in external and mixed-method accounts get usage summaries', () => {
    const external = makeProvider({
      id: 'external-cli',
      name: 'External CLI',
      via: 'pi',
      methods: { key: null, login: false, external: true },
      source: { kind: 'external', label: 'external-cli login' },
      actions: { setKey: false, login: false, logout: false }
    })
    const mixed = makeProvider({
      id: 'mixed',
      methods: { key: { env: ['MIXED_API_KEY'], optional: false }, login: true, external: false },
      source: { kind: 'apiKey' },
      actions: { setKey: true, login: true, logout: true }
    })
    const summary = summarizeAccounts([mixed, external], {}, 80, NOW)
    assert.deepEqual(
      summary.accounts.map((a) => a.name),
      ['External CLI via pi', 'mixed']
    )
  })

  test('tracks a pinned limit while keeping another broken account flagged for attention', () => {
    const expired = makeProvider({
      id: 'openai-codex',
      problem: 'Codex refresh failed'
    })
    const claude = makeProvider({ id: 'anthropic-auth' })
    const fiveHour = makeLimit({ id: '5h', label: '5 hours', used: 0.42, windowMs: 5 * 3_600_000 })
    const weekly = makeLimit({ id: '7d', label: '7 days', used: 0.85, windowMs: 7 * 86_400_000 })
    const usage = {
      'anthropic-auth': {
        plan: 'Max',
        account: null,
        fetchedAt: NOW,
        observedAt: null,
        limits: [fiveHour, weekly]
      }
    }
    const summary = summarizeAccounts([expired, claude], usage, 80, NOW, {
      providerId: 'anthropic-auth',
      limitId: '5h'
    })
    // Rows stay sorted worst-first, while tracked follows the pinned limit.
    assert.equal(summary.accounts[0].provider.id, 'openai-codex')
    assert.equal(summary.tracked?.pinned, true)
    assert.equal(summary.tracked?.limit?.id, '5h')
    assert.equal(summary.tracked?.tone, 'normal')
    assert.deepEqual(summary.status, { tone: 'idle', text: 'Claude subscription 5-hour at 42%' })
    assert.equal(summary.attention?.provider.id, 'openai-codex')

    // Stale pin falls back to worst-first without error.
    const stale = summarizeAccounts([expired, claude], usage, 80, NOW, {
      providerId: 'anthropic-auth',
      limitId: 'missing'
    })
    assert.equal(stale.tracked?.pinned, false)
    assert.equal(stale.tracked?.account.provider.id, 'openai-codex')
  })

  test('surfaces faulted driver accounts even when backend reported signedOut with a problem', () => {
    const brokenDriver = makeProvider({
      id: 'agy',
      name: 'Antigravity',
      driver: true,
      ...SIGNED_OUT,
      problem: 'agy auth status timed out'
    })
    const summary = summarizeAccounts([brokenDriver], {}, 80, NOW)
    assert.equal(summary.accounts.length, 1)
    assert.equal(summary.accounts[0].needsAttention, true)
    assert.equal(summary.attention?.provider.id, 'agy')
  })

  test('prioritizes accounts that need attention ahead of healthy or warning accounts', () => {
    const expired = makeProvider({
      id: 'anthropic-auth',
      problem: 'Claude subscription refresh: failed (HTTP 400)'
    })
    const warning = makeProvider({ id: 'openai-codex' })
    const summary = summarizeAccounts(
      [warning, expired],
      {
        'openai-codex': {
          plan: 'plus',
          account: null,
          fetchedAt: NOW,
          observedAt: null,
          limits: [makeLimit({ id: 'primary', label: '5 hours', used: 0.88, windowMs: 5 * 3_600_000 })]
        }
      },
      80,
      NOW
    )
    assert.equal(summary.accounts[0].name, 'Claude subscription')
    assert.equal(summary.accounts[0].needsAttention, true)
    assert.deepEqual(summary.status, { tone: 'danger', text: 'Claude subscription needs attention' })
  })

  test('formats observedAt freshness, resets, and spend meters', () => {
    assert.equal(
      formatUpdatedAge(
        { plan: null, account: null, limits: [], fetchedAt: NOW - 10 * 60_000, observedAt: NOW - 2 * 60_000 },
        NOW
      ),
      'Updated 2m ago'
    )
    const spendLimit = (used: number, currency: string) =>
      makeLimit({ id: 'spend', label: 'Extra usage', spend: { used, limit: 50, currency }, remaining: '0' })
    assert.deepEqual(formatLimit(spendLimit(4.2, 'USD')), { value: '$4.20', detail: 'of $50', countOnly: false })
    assert.deepEqual(formatLimit(spendLimit(12.5, 'credits')), {
      value: '12.5',
      detail: 'of 50 credits',
      countOnly: false
    })
    const inTwoHours = formatReset(NOW + 2 * 3_600_000 + 14 * 60_000, NOW)
    assert.match(inTwoHours?.full ?? '', /in 2h 14m/)
    assert.equal(inTwoHours?.countdown, 'in 2h 14m')
    assert.equal(formatReset(NOW + 5 * 24 * 3_600_000, NOW)?.countdown, 'in 5 days')
    assert.equal(formatReset(NOW - 1, NOW)?.countdown, null)
  })
})
