import { getContext, setContext } from 'svelte'
import { SvelteMap } from 'svelte/reactivity'

const KEY = Symbol('transcript-row-memory')

/**
 * Local UI choices inside transcript rows (show all, open disclosures, calls already fetched),
 * kept while virtualization unmounts a row. A chat's memory lives on its view state, so it also
 * survives tab switches; a transcript without one keeps it for as long as it stays mounted.
 * Keys start with the owning component's kind and end with a transcript-unique step, call or turn
 * id, so rows of different kinds, or a nested call and its root, never share an entry.
 */
export class TranscriptRowMemory {
  readonly #values = new SvelteMap<string, unknown>()

  get<T>(key: string, fallback: T): T {
    const value = this.#values.get(key)
    return value === undefined ? fallback : (value as T)
  }

  /** `fallback` must match the one the key is read with: storing the default is skipped, so readers stay valid. */
  set<T>(key: string, value: T, fallback: T) {
    if (value === fallback && !this.#values.has(key)) return
    this.#values.set(key, value)
  }
}

/** Gives every row rendered inside this component `memory`, or a fresh one; call once per mounted transcript. */
export function setTranscriptRowMemory(memory = new TranscriptRowMemory()): TranscriptRowMemory {
  return setContext(KEY, memory)
}

/** The transcript's memory, or a private one outside a transcript so the row forgets on unmount as before. */
export function getTranscriptRowMemory(): TranscriptRowMemory {
  return getContext<TranscriptRowMemory | undefined>(KEY) ?? new TranscriptRowMemory()
}
