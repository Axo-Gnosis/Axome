<script lang="ts">
  import { Button } from '$lib/components/ui/button'
  import { Input, Textarea } from '$lib/components/ui/input'
  import SidebarDivision from '$lib/components/layout/SidebarDivision.svelte'
  import type { ChatController } from '$lib/features/chat/controller.svelte'
  import { record } from '$lib/utils/record'
  import { openSeededChat } from '$lib/features/workbench/state.svelte'
  import { ReviewAction } from '$lib/features/chat/reviewAction.svelte'
  import type { ChatPlanThen, ChatReview } from '$lib/types/backend'

  let {
    review,
    controller,
    owner
  }: {
    review: ChatReview
    controller: ChatController
    owner: { folderPath: string; sessionId: string | null }
  } = $props()

  const id = $props.id()
  const result = $derived(record(review.result))
  const title = $derived(typeof result.title === 'string' ? result.title : '')
  const canReview = $derived(controller.connection === 'live' && !controller.readOnly && !controller.busy)
  const canCompact = $derived(controller.capabilities?.canCompact ?? true)
  let saveAsDraft = $state<string | null>(null)
  const saveAs = $derived(saveAsDraft ?? (typeof result.saveAs === 'string' ? result.saveAs : ''))
  const freeze = () => {
    saveAsDraft ??= saveAs
  }
  let feedback = $state('')
  const action = new ReviewAction()
  const locked = $derived(!canReview || action.busy)
  const canAccept = $derived(!locked && !!saveAs.trim())
  const canRevise = $derived(!locked && !!feedback.trim())

  function run(work: () => Promise<string | null>) {
    freeze()
    void action.run(work)
  }

  function accept(then: ChatPlanThen, newSession = false) {
    const path = saveAs.trim()
    if (!canAccept || !path) return
    const { folderPath } = owner
    run(async () => {
      const outcome = await controller.acceptPlan(review.callId, path, then)
      if ('error' in outcome) return outcome.error
      if (newSession) {
        // The Rust twin is `plan_work_parts` in axome-protocol.
        await openSeededChat(
          folderPath,
          [
            { type: 'text', text: 'Implement the plan in ' },
            { type: 'file', path: outcome.path }
          ],
          outcome.path
        )
      }
      return null
    })
  }

  function revise() {
    const message = feedback.trim()
    if (!canRevise || !message) return
    run(async () => {
      const failure = await controller.reviseResult(review.callId, message)
      if (failure === null) feedback = ''
      return failure
    })
  }
</script>

<SidebarDivision title="Review">
  <div class="flex flex-col gap-2.5 px-3 pt-1 pb-3">
    {#if title}
      <p class="text-md text-bright">{title}</p>
    {/if}
    <label class="flex flex-col gap-1 text-sm text-muted">
      Save as
      <Input
        class="font-mono text-sm"
        bind:value={() => saveAs, (value) => (saveAsDraft = String(value ?? ''))}
        disabled={locked}
        spellcheck={false}
      />
    </label>
    <label for={`${id}-feedback`} class="sr-only">Requested changes</label>
    <Textarea
      id={`${id}-feedback`}
      rows={3}
      placeholder="What should change?"
      bind:value={
        () => feedback,
        (value) => {
          freeze()
          feedback = value ?? ''
        }
      }
      disabled={locked}
    />
    <div class="flex flex-wrap items-center gap-2">
      <Button type="button" variant="accent" size="xs" disabled={!canAccept} onclick={() => accept('work')}>
        Work
      </Button>
      {#if canCompact}
        <Button type="button" size="xs" disabled={!canAccept} onclick={() => accept('compactWork')}>
          Compact & Work
        </Button>
      {/if}
      <Button type="button" size="xs" disabled={!canAccept} onclick={() => accept('save', true)}>
        Work in New Session
      </Button>
      <Button type="button" size="xs" disabled={!canAccept} onclick={() => accept('save')}>Save Only</Button>
      <Button type="button" size="xs" disabled={!canRevise} onclick={revise}>Request Changes</Button>
    </div>
    {#if action.error}
      <p role="alert" class="text-sm whitespace-pre-wrap text-danger">{action.error}</p>
    {/if}
  </div>
</SidebarDivision>
