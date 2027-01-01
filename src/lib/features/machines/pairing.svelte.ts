import type { Machine } from '$lib/types/backend'

/** Shared with the deep-link handler. A null name lets the form suggest one from the link. */
export const pairForm = $state<{ input: string; name: string | null }>({ input: '', name: null })

export function machineNameError(
  machines: Machine[],
  id: string,
  name: string,
  action: 'pair' | 'rename'
): string | null {
  if (!/^[A-Za-z0-9_-]+$/.test(name)) return 'Use only letters, numbers, underscores and hyphens.'
  if (action === 'pair') {
    const paired = machines.find((machine) => machine.id === id && machine.source === 'direct')
    if (paired && paired.name !== name) return `Already paired as “${paired.name}”. Use Rename instead.`
  }
  const conflicts = machines.filter((machine) => machine.name === name && machine.id !== id)
  if (conflicts.some(({ source }) => source === 'coordinator'))
    return 'Another machine on the shared list uses this name.'
  if (action === 'rename' && conflicts.length) return 'Another paired machine uses this name.'
  return null
}

/** Only the typed post-acceptance failure carries safe text. Authentication errors can contain the link. */
export function pairingFailure(cause: unknown): string {
  const failure = cause as { kind?: unknown; message?: unknown } | null
  if (failure?.kind === 'joinAccepted' && typeof failure.message === 'string') return failure.message
  return 'Pairing failed. The link may have expired or the machine is unreachable. Request a fresh link and try again.'
}

function addressHost(address: string): string | null {
  const match = /^([A-Za-z0-9_.-]+|\[[a-fA-F0-9:.]+\]):(\d+)$/.exec(address)
  if (!match || Number(match[2]) < 1 || Number(match[2]) > 65535) return null
  const host = match[1]
  if (!host.startsWith('[')) return host
  // Only use the URL parser to validate IPv6, never to normalize a machine ID or a DNS hint.
  if (!URL.canParse(`http://${host}`) || /^\[fe[89ab][0-9a-f]:/i.test(host)) return null
  return host.slice(1, -1)
}

function parseRelay(encoded: string): { url: string } | null {
  if (!/^[A-Za-z0-9_-]+$/.test(encoded)) return null
  const binary = atob(encoded.replaceAll('-', '+').replaceAll('_', '/'))
  const bytes = Uint8Array.from(binary, (char) => char.charCodeAt(0))
  const relay = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes))
  if (typeof relay?.url !== 'string' || !/^https?:\/\//i.test(relay.url) || !URL.canParse(relay.url)) return null
  if (relay.token != null && typeof relay.token !== 'string') return null
  if (relay.pin != null && typeof relay.pin !== 'string') return null
  const port = relay.quicPort
  if (port != null && (!Number.isInteger(port) || port < 1 || port > 65535)) return null
  return { url: relay.url }
}

function validDomain(domain: string): boolean {
  if (!domain || domain.length > 253) return false
  return domain
    .split('.')
    .every(
      (label) =>
        label.length >= 1 &&
        label.length <= 63 &&
        !label.startsWith('-') &&
        !label.endsWith('-') &&
        /^[A-Za-z0-9-]+$/.test(label)
    )
}

/** Preview only. The backend validates the original link before connecting. */
export function parsePairLink(link: string) {
  const match = /^axome-pair:\/\/([a-f0-9]{64})\/[A-Za-z0-9_-]+(?:\?([^#]+))?$/.exec(link)
  if (!match) return null
  const [, id, query] = match
  const addresses: string[] = []
  const relays: { url: string }[] = []
  let join = false
  let share = false
  let baseDomain: string | null = null
  let name = 'machine'
  try {
    for (const parameter of query?.split('&') ?? []) {
      if (parameter === 'join' && !join) {
        join = true
      } else if (parameter === 'share' && !share) {
        share = true
      } else if (parameter.startsWith('u=')) {
        if (baseDomain !== null) return null
        baseDomain = decodeURIComponent(parameter.slice(2))
      } else if (parameter.startsWith('a=')) {
        const address = decodeURIComponent(parameter.slice(2))
        const host = addressHost(address)
        if (!host) return null
        if (!addresses.length) name = host.replace(/[^A-Za-z0-9_-]/g, '-')
        addresses.push(address)
      } else if (parameter.startsWith('r=')) {
        const relay = parseRelay(parameter.slice(2))
        if (!relay) return null
        relays.push(relay)
      } else return null
    }
  } catch {
    return null
  }
  if (join && share) return null
  if (!share && baseDomain !== null) return null
  if (share && (baseDomain === null || !validDomain(baseDomain))) return null
  if (relays.length && !(join || share)) return null
  return { join, share, baseDomain, id, addresses, relays, name }
}

export function pairCommand(address: string): string | null {
  const host = addressHost(address) ?? addressHost(`${address}:7420`)
  if (!host || host.startsWith('-')) return null
  return `ssh ${host} axome-server pair --host ${host}`
}
