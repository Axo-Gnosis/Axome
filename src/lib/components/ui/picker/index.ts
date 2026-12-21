// The shared picker parts: the folder, file, attachment and model pickers are built from these.
import { paletteSurfaceVariants } from '$lib/components/ui/command'

export { default as PickerOption } from './PickerOption.svelte'
export { default as PickerFooter, type PickerStatus } from './PickerFooter.svelte'
export { PICKER_ROW_HEIGHT_PX, pageRows, pickerIntent, stepIndex, type PickerIntent } from './keys'

// One size for every picker, so nothing moves as lists grow and shrink.
export const pickerPopoverClass = paletteSurfaceVariants({
  class: 'h-[min(30rem,var(--bits-popover-content-available-height,30rem))] w-180 max-w-[calc(100vw-1.5rem)] p-0'
})
export const PICKER_DIALOG_SIZE = 'h-[min(30rem,80dvh)] w-180'
