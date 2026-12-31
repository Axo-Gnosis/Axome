<script lang="ts">
  import { untrack } from 'svelte'
  import MarkdownRenderer from '$lib/features/chat/markdown/MarkdownRenderer.svelte'
  import { Button } from '$lib/components/ui/button'
  import { Textarea } from '$lib/components/ui/input'
  import type { ChatReview } from '$lib/types/backend'
  import { KeyHint } from '$lib/components/ui/kbd'
  import { chatShortcut } from '$lib/features/chat/keymap/bindings.svelte'
  import { getConversationScroll } from '$lib/features/chat/elements/conversation/scrollContext'
  import { getTranscriptNav } from '$lib/features/chat/keymap/nav.svelte'
  import { getChatKeys } from '$lib/features/chat/keymap/router.svelte'
  import { ReviewAction } from '$lib/features/chat/reviewAction.svelte'
  import { isEditableElement } from '$lib/utils/dom'

  type Action = () => Promise<string | null>

  let {
    review,
    folderPath,
    sessionId,
    disabled = false,
    onAccept,
    onRevise,
    onDismiss
  }: {
    review: ChatReview
    folderPath: string
    sessionId: string | null
    disabled?: boolean
    /** Each action resolves to its error message, or null once it took effect. */
    onAccept: Action
    onRevise: (feedback: string) => Promise<string | null>
    onDismiss: Action
  } = $props()

  const id = $props.id()
  const nav = getTranscriptNav()
  const scroll = getConversationScroll()
  const keys = getChatKeys()
  let feedbackField = $state<HTMLTextAreaElement | null>(null)
  let feedback = $state('')
  // Accept and Dismiss resolve the review, which unmounts the card; Request Changes keeps it until the agent yields again.
  const action = new ReviewAction()
  const locked = $derived(disabled || action.busy)
  const canRevise = $derived(!locked && feedback.trim().length > 0)

  async function run(work: Action) {
    if (!locked) await action.run(work)
  }

  const accept = () => run(onAccept)
  const revise = () => {
    if (!canRevise) return
    void run(async () => {
      const failure = await onRevise(feedback.trim())
      if (failure === null) feedback = ''
      return failure
    })
  }
  const dismiss = () => run(onDismiss)
</script>

<!-- One stop: Activate accepts, or requests changes from inside the feedback; typing starts the feedback. -->
<section
  data-slot="review-card"
  class="flex min-w-0 flex-col gap-3 rounded-lg border border-edge p-3 data-[nav-active]:border-accent"
  aria-label={`Review ${review.mode} result`}
  {@attach nav.stop(`review:${review.callId}`, () => ({
    activate: (editing) => (editing ? revise() : void accept()),
    field: () => feedbackField,
    submitOnEnter: true
  }))}
  {@attach keys.scope(() => ({ commands: { dismiss: () => void dismiss() } }))}
  {@attach (element) => {
    // Never steal focus from text the user is typing or hijack scroll while reading earlier turns.
    if (untrack(() => scroll.isFollowing()) && !isEditableElement(document.activeElement)) {
      nav.focus(element)
    }
  }}
>
  <span class="text-sm text-muted">Review <span class="font-mono text-fg">{review.mode}</span> result</span>
  {#if typeof review.result === 'string'}
    <MarkdownRenderer source={review.result} {folderPath} {sessionId} />
  {:else}
    <pre
      class="m-0 max-h-80 overflow-auto rounded bg-surface p-2 font-mono text-xs wrap-anywhere whitespace-pre-wrap text-fg">{JSON.stringify(
        review.result,
        null,
        2
      )}</pre>
  {/if}
  <label for={`${id}-feedback`} class="sr-only">Requested changes</label>
  <Textarea
    id={`${id}-feedback`}
    bind:ref={feedbackField}
    rows={3}
    placeholder="What should change?"
    bind:value={feedback}
    disabled={locked}
  />
  <div class="flex flex-wrap items-center gap-2">
    <Button type="button" variant="accent" size="xs" disabled={locked} onclick={() => void accept()}>
      Accept <KeyHint keys={chatShortcut('activate')} />
    </Button>
    <Button type="button" size="xs" disabled={!canRevise} onclick={revise}>Request Changes</Button>
    <Button type="button" variant="ghost" size="xs" disabled={locked} onclick={() => void dismiss()}>
      Dismiss <KeyHint keys={chatShortcut('dismiss')} />
    </Button>
  </div>
  {#if action.error}
    <p role="alert" class="text-sm whitespace-pre-wrap text-danger">{action.error}</p>
  {/if}
</section>
