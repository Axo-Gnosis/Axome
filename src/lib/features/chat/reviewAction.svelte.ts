/** One review action at a time: `busy` while it runs, then its error, or null once it took effect. */
export class ReviewAction {
  busy = $state(false)
  error = $state<string | null>(null)

  async run(action: () => Promise<string | null>) {
    if (this.busy) return
    this.busy = true
    this.error = null
    try {
      this.error = await action()
    } finally {
      this.busy = false
    }
  }
}
