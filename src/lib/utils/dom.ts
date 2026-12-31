export const INTERACTIVE_CONTROL_SELECTOR = 'button, a, input, textarea, select, summary, [role="button"]'

const FORM_CONTROL_SELECTOR = 'input, textarea, select'
export const EDITABLE_ELEMENT_SELECTOR = `${FORM_CONTROL_SELECTOR}, [contenteditable]:not([contenteditable="false"])`

export function isInteractiveControl(target: EventTarget | null): boolean {
  return target instanceof Element && target.closest(INTERACTIVE_CONTROL_SELECTOR) !== null
}

export function isEditableElement(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false
  if (target instanceof HTMLElement) {
    return target.isContentEditable || target.closest(FORM_CONTROL_SELECTOR) !== null
  }
  return target.closest(EDITABLE_ELEMENT_SELECTOR) !== null
}

/** Whether focus rests in an editable control outside `container`. */
export function isEditingElsewhere(container: HTMLElement): boolean {
  const active = document.activeElement
  return active instanceof HTMLElement && !container.contains(active) && isEditableElement(active)
}
