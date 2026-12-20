/**
 * Runs `pass` one at a time. A request while a pass runs queues exactly one trailing pass,
 * however many requests arrive, so the last request always sees a pass that started after it.
 * Every request resolves when the passes it joined have finished.
 */
export function coalesced(pass: () => Promise<void>): () => Promise<void> {
  let running: Promise<void> | undefined
  let again = false
  return () => {
    if (running) {
      again = true
      return running
    }
    running = (async () => {
      try {
        do {
          again = false
          await pass()
        } while (again)
      } finally {
        running = undefined
      }
    })()
    return running
  }
}
