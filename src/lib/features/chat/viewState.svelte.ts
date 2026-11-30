import type { TranscriptScrollState } from './elements/conversation/scrollAnchor'
import type { BlockView } from './view'

/** Presentation retained per chat without keeping its surface or any DOM alive. */
export class ChatViewState {
  selectedJob = $state<string | null>(null)
  selectedAgent = $state<string | null>(null)
  /** Each request is consumed by the mounted transcript, even if it repeats a step. */
  jump = $state.raw<{ stepId: string } | null>(null)
  expansion = $state<BlockView>('collapsed')
  overrides = $state<Record<string, BlockView>>({})
  readonly scroll: TranscriptScrollState = { reading: null }
}
