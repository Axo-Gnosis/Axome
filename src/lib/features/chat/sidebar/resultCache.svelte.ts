import { SvelteMap } from 'svelte/reactivity'

/**
 * The latest result per key, kept across panel remounts so switching back shows it at once
 * while a refetch runs. Holds the `limit` most recently stored keys.
 */
export class ResultCache<T> {
  readonly #values = new SvelteMap<string, T>()
  readonly #pending = new Map<string, Promise<T>>()

  constructor(readonly limit: number) {}

  get(key: string): T | undefined {
    return this.#values.get(key)
  }

  /** Fetches and stores the result; an older request finishing late never replaces a newer one. */
  load(key: string, fetch: () => Promise<T>): Promise<T> {
    const pending = Promise.resolve()
      .then(fetch)
      .then((value) => {
        if (this.#pending.get(key) === pending) this.#store(key, value)
        return value
      })
      .finally(() => {
        if (this.#pending.get(key) === pending) this.#pending.delete(key)
      })
    this.#pending.set(key, pending)
    return pending
  }

  /** Joins the newest request already running for the key, else starts one like `load`. */
  join(key: string, fetch: () => Promise<T>): Promise<T> {
    return this.#pending.get(key) ?? this.load(key, fetch)
  }

  #store(key: string, value: T): void {
    this.#values.delete(key)
    this.#values.set(key, value)
    while (this.#values.size > this.limit) this.#values.delete(this.#values.keys().next().value!)
  }
}

export function sessionKey(folderPath: string, sessionId: string): string {
  return JSON.stringify([folderPath, sessionId])
}
