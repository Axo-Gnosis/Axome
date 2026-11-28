import test, { describe } from 'node:test'
import assert from 'node:assert/strict'
import type { AxoProvider, AxoUsageLimit } from '$lib/types/backend'
import { formatReset, formatSpend, formatUpdatedAge, summarizeAccounts } from './format'

function makeProvider(overrides: Partial<AxoProvider> & { id: string }): AxoProvider {
  return {
    origin: null,
    originProject: false,
    hides: null,
    env: [],
    requiresKey: true,
    oauthOnly: true,
    login: true,
    supportsUsage: true,
    status: { kind: 'ready' },
    source: { kind: 'oauth' },
    models: 3,
    ...overrides
  }
}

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
    const signedOut = makeProvider({
      id: 'anthropic-auth',
      source: { kind: 'none' },
      status: { kind: 'needsCredentials' }
    })
    const summary = summarizeAccounts([signedOut], {}, 80, NOW)
    assert.equal(summary.accounts.length, 0)
    assert.deepEqual(
      summary.signedOut.map((p) => p.id),
      ['anthropic-auth']
    )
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
      ['ChatGPT', 'Claude']
    )
    assert.equal(summary.accounts[0].tightest?.used, 0.91)
    assert.equal(summary.accounts[0].tone, 'warning')
    assert.deepEqual(summary.status, { tone: 'waiting', text: 'ChatGPT weekly at 91%' })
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
      text: 'Claude 5-hour at 92%'
    })

    const hit = summarizeAccounts([account], report(1, resetAt), null, NOW)
    assert.equal(hit.accounts[0].tightest?.used, 1)
    assert.equal(hit.accounts[0].tone, 'danger')
    assert.equal(hit.status.tone, 'danger')
    assert.match(hit.status.text, /^Claude 5-hour limit · back /)
  })

  test('prioritizes expired sign-in ahead of healthy or warning accounts', () => {
    const expired = makeProvider({
      id: 'anthropic-auth',
      status: { kind: 'error', message: 'Claude subscription refresh: failed (HTTP 400)' }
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
    assert.equal(summary.accounts[0].name, 'Claude')
    assert.equal(summary.accounts[0].expired, true)
    assert.deepEqual(summary.status, { tone: 'danger', text: 'Claude sign-in expired' })
  })

  test('formats observedAt freshness, resets, and spend meters', () => {
    assert.equal(
      formatUpdatedAge(
        { plan: null, account: null, limits: [], fetchedAt: NOW - 10 * 60_000, observedAt: NOW - 2 * 60_000 },
        NOW
      ),
      'Updated 2m ago'
    )
    assert.deepEqual(formatSpend({ used: 4.2, limit: 50, currency: 'USD' }), { value: '$4.20', detail: 'of $50' })
    assert.deepEqual(formatSpend({ used: 12.5, limit: 50, currency: 'credits' }), {
      value: '12.5',
      detail: 'of 50 credits'
    })
    const inTwoHours = formatReset(NOW + 2 * 3_600_000 + 14 * 60_000, NOW)
    assert.match(inTwoHours?.full ?? '', /in 2h 14m/)
  })
})
