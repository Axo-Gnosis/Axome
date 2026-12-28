import type { Machine } from '$lib/types/backend'

type NamedMachine = Pick<Machine, 'id' | 'name'>

/** Names can collide after a sync. Labels are display-only, never saved or parsed. */
export function machineLabels(machines: NamedMachine[]): Map<string, string> {
  const labels = new Map<string, string>()
  for (const [name, group] of Map.groupBy(machines, (machine) => machine.name)) {
    if (group.length === 1) {
      labels.set(group[0].id, name)
      continue
    }
    // Put the distinguishing suffix first so narrow pickers truncate the name instead.
    let width = 8
    while (width < 64 && new Set(group.map(({ id }) => id.slice(-width))).size < group.length) width += 4
    for (const { id } of group) labels.set(id, `…${id.slice(-width)} · ${name}`)
  }
  return labels
}

/** A full ID always wins, even if a different machine has that exact name. */
export function resolveHost(machines: NamedMachine[], nameOrId: string): string | null {
  if (/^[a-f0-9]{64}$/i.test(nameOrId)) return nameOrId.toLowerCase()
  const matches = machines.filter(({ name }) => name === nameOrId)
  return matches.length === 1 ? matches[0].id : null
}

/** Prefer the machine's name for editable links when it resolves unambiguously back to `host`. */
export function editableHost(machines: NamedMachine[], host: string): string {
  const machine = machines.find(({ id }) => id === host)
  return machine && resolveHost(machines, machine.name) === host ? machine.name : host
}
