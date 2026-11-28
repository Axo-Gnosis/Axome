import { cn } from '$lib/utils/cn'
import type { NoteColor } from '$lib/types/backend'

/** Every note colour in picker order: its name, swatch fill, and the card's tinted fill and border. */
export const NOTE_COLORS: Record<NoteColor, { label: string; swatch: string; card: string }> = {
  red: { label: 'Red', swatch: 'bg-danger', card: 'bg-danger-bg border-danger/40' },
  orange: { label: 'Orange', swatch: 'bg-accent', card: 'bg-accent-bg border-accent/40' },
  yellow: { label: 'Yellow', swatch: 'bg-warning', card: 'bg-warning-bg border-warning/40' },
  green: { label: 'Green', swatch: 'bg-success', card: 'bg-success-bg border-success/40' },
  teal: { label: 'Teal', swatch: 'bg-teal', card: 'bg-teal-bg border-teal/40' },
  blue: { label: 'Blue', swatch: 'bg-info', card: 'bg-info-bg border-info/40' },
  purple: { label: 'Purple', swatch: 'bg-purple', card: 'bg-purple-bg border-purple/40' }
}

/** A swatch's fill; "none" shows the ground colour. */
export function noteSwatchClass(color: NoteColor | null): string {
  return color ? NOTE_COLORS[color].swatch : 'bg-ground'
}

/** A note card's frame: the colour's tint and border when it has one. */
export function noteCardClass(color: NoteColor | null, ...extra: (string | false | null | undefined)[]): string {
  return cn('rounded-lg border border-edge bg-surface', color && NOTE_COLORS[color].card, ...extra)
}
