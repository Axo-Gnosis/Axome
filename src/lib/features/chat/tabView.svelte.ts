import type { TranscriptScrollState } from './elements/conversation/scrollAnchor'
import { SessionSidebarState } from './sidebar/state.svelte'
import type { BlockView } from './view'

/** Presentation retained per tab, without keeping its surface or any DOM alive. */
export class ChatTabView {
  readonly sidebar = new SessionSidebarState()
  expansion = $state<BlockView>('collapsed')
  overrides = $state<Record<string, BlockView>>({})
  readonly scroll: TranscriptScrollState = { reading: null }
}
