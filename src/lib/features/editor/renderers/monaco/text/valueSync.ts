/**
 * Keeps a tab's text and its model in step for one mounted editor: reports the editor's changes,
 * and tells external changes (a reload from disk) from the editor's own echo.
 */
export class ModelValueSync {
  #reported = ''
  /** Text adopted from a retained model that the tab has not echoed back yet. */
  #adopting: string | null = null
  readonly #onchange: ((value: string) => void) | undefined

  constructor(onchange: ((value: string) => void) | undefined) {
    this.#onchange = onchange
  }

  /** At mount: a retained model may hold unsaved text the tab has not seen. */
  adopt(modelValue: string, tabValue: string): void {
    this.#reported = modelValue
    if (modelValue === tabValue || !this.#onchange) return
    this.#adopting = modelValue
    this.#onchange(modelValue)
  }

  /** The editor changed the text. */
  report(modelValue: string): void {
    this.#reported = modelValue
    this.#onchange?.(modelValue)
  }

  /** Whether `tabValue` is an external change the model must take. */
  takes(tabValue: string): boolean {
    if (this.#adopting !== null) {
      if (tabValue !== this.#adopting) return false
      this.#adopting = null
    }
    if (tabValue === this.#reported) return false
    this.#reported = tabValue
    return true
  }
}
