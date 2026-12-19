/** One active read and at most one trailing read per resource. A caller waits
 * only for its own pass, never for later invalidations or unrelated resources. */
export function createReadQueue(read: () => Promise<void>) {
  let active: Promise<void> | null = null
  let trailing: Promise<void> | null = null

  function start(): Promise<void> {
    trailing = null
    const pass = read().finally(() => {
      if (active === pass && !trailing) active = null
    })
    active = pass
    return pass
  }

  return {
    get busy() {
      return active !== null
    },
    load: () => active ?? start(),
    refresh: () => (active ? (trailing ??= active.then(start, start)) : start())
  }
}
