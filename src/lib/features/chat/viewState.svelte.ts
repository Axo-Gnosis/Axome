import type { TranscriptScrollState } from './elements/conversation/scrollAnchor'
import { TranscriptRowMemory } from './elements/transcript/rowMemory.svelte'
import type { BlockView } from './view'

export type ComposerDockTab = 'agents' | 'queue' | null

/** Presentation retained per chat without keeping its surface or any DOM alive. */
export class ChatViewState {
  selectedJob = $state<string | null>(null)
  composerDockTab = $state<ComposerDockTab>(null)
  showStoppedAgents = $state(false)
  boardFilter = $state<string>('all')
  /** Each request is consumed by the mounted transcript, even if it repeats a step. */
  jump = $state.raw<{ stepId: string } | null>(null)
  expansion = $state<BlockView>('collapsed')
  overrides = $state<Record<string, BlockView>>({})
  readonly scroll: TranscriptScrollState = { reading: null }
  /** Open/closed row state and fetched nested calls; `overrides` resets with the details cycle, this does not. */
  readonly rows = new TranscriptRowMemory()
}
