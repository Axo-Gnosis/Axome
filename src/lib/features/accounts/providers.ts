import { backend } from '$lib/api/backend'
import type { StatusTone } from '$lib/components/ui/status-dot'
import type { AxoCredentialSource, AxoLoginStarted, AxoProvider } from '$lib/types/backend'

/** What `ProviderLoginDialog` runs: its title and the call that starts the login on a host. */
export interface LoginRequest {
  title: string
  detail: string | null
  start: (host: string | null) => Promise<AxoLoginStarted>
}

const SUBTITLES: Record<string, string> = {
  'anthropic-auth': 'Claude models with your subscription',
  'openai-codex': 'Codex models with your ChatGPT plan'
}

export const credentialReminder =
  'Remove and Log Out clear stored credentials and can sign out linked accounts. Keys in models.jsonc or the environment remain in effect.'

export function accountSubtitle(id: string): string | null {
  return SUBTITLES[id] ?? null
}

/** The display name with its attribution, for text that cannot render `via` separately. */
export function providerLabel(provider: Pick<AxoProvider, 'name' | 'via'>): string {
  return provider.via === null ? provider.name : `${provider.name} via ${provider.via}`
}

/** Logs in to `provider` as its actions offer; only its id reaches the host. */
export function providerLoginRequest(provider: AxoProvider, scopeFolder: string | null): LoginRequest {
  const id = provider.id
  return {
    title: `Log In to ${providerLabel(provider)}`,
    detail: null,
    start: (host) => backend.axo.loginStart(id, scopeFolder, host)
  }
}

/** Signs in through an account (a login or an external credential), whatever else it accepts. */
export function isAccount(provider: AxoProvider): boolean {
  return provider.methods.login || provider.methods.external
}

export function isSignedInAccount(provider: AxoProvider): boolean {
  return isAccount(provider) && provider.state === 'signedIn'
}

export function isConfigured(provider: AxoProvider): boolean {
  return provider.state !== 'signedOut'
}

export function isReady(provider: AxoProvider): boolean {
  return isConfigured(provider) && provider.problem === null
}

export function compareProviders(a: AxoProvider, b: AxoProvider): number {
  return a.name.localeCompare(b.name) || a.id.localeCompare(b.id)
}

export function providerStatus(provider: AxoProvider): { tone: StatusTone; label: string } {
  if (provider.problem !== null) return { tone: 'danger', label: 'Needs attention' }
  if (isConfigured(provider)) return { tone: 'success', label: 'Configured' }
  return { tone: 'idle', label: 'Not configured' }
}

export function sourceLabel(provider: AxoProvider): string | null {
  const { source } = provider
  if (source === null) {
    if (provider.state !== 'notNeeded') return null
    return provider.methods.key?.optional ? 'Key optional' : 'No credentials required'
  }
  return credentialSourceLabel(source)
}

/** Where an active credential comes from, in a few words. */
export function credentialSourceLabel(source: AxoCredentialSource): string {
  switch (source.kind) {
    case 'config':
      return 'models.jsonc'
    case 'apiKey':
      return 'Stored key'
    case 'oauth':
      return 'Logged in'
    case 'env':
      return 'Environment'
    case 'external':
      return `External: ${source.label}`
  }
}

export function sourceDetail(provider: AxoProvider): string | null {
  if (provider.source?.kind === 'env')
    return `${provider.source.name} is set in the environment. Unset it to stop using it.`
  const env = provider.methods.key?.env ?? []
  if (provider.source === null && provider.state === 'signedOut' && env.length) return `Set ${env.join(' or ')}`
  return null
}

/** The label of the remove action: Log Out when an account is what signs in, Remove otherwise. */
export function removeLabel(provider: AxoProvider): string {
  const kind = provider.source?.kind
  return kind === 'oauth' || kind === 'external' ? 'Log Out' : 'Remove'
}
