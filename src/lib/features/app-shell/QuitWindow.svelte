<script lang="ts">
  import { onMount, type Snippet } from 'svelte'
  import { Button } from '$lib/components/ui/button'
  import * as Dialog from '$lib/components/ui/dialog'
  import { Spinner } from '$lib/components/ui/progress'
  import { releaseAllEntries } from '$lib/features/chat/registry'
  import { suspendKeybindings } from '$lib/features/command-palette/shortcuts/keybindings.svelte'
  import * as terminals from '$lib/features/terminal/registry'
  import { flushWorkbench, stopWorkbenchPersistence } from '$lib/features/workbench/persistence'
  import { snapshotQuitConsent } from '$lib/features/workbench/quitConsent'
  import { requireNative, type QuitRequest } from '$lib/platform'
  import { getErrorMessage } from '$lib/utils/client-error'

  let { content, onError }: { content: Snippet<[boolean]>; onError: (title: string, error: unknown) => void } = $props()
  const native = requireNative().window

  interface Close {
    request: QuitRequest | null
    consent: ReturnType<typeof snapshotQuitConsent>
  }
  interface Question {
    title: string
    message: string
    label: string
    resolve: (answer: boolean) => void
  }

  let active = $state.raw<Close | null>(null)
  let question = $state.raw<Question | null>(null)
  let disposed = false

  function clear(veto = false) {
    if (veto && active?.request) vote(active.request, false)
    question?.resolve(false)
    question = null
    active = null
  }

  // Quit must not wait behind the workbench's FIFO confirmation queue.
  function ask(title: string, message: string, label: string) {
    return new Promise<boolean>((resolve) => {
      question = { title, message, label, resolve }
    })
  }

  async function prepare(close: Close) {
    const { request, consent } = close
    const details = []
    if (consent.dirty.length) details.push(`Unsaved files:\n${consent.dirty.join('\n')}`)
    if (request && consent.chats.length) details.push(`Unsent chat work:\n${consent.chats.join('\n')}`)
    if (details.length) {
      if (request) await native.quitFocus(request.attempt)
      if (active !== close) return false
      const message = request
        ? 'The service has stopped. Quitting will discard these changes in this window.'
        : 'Closing this window will discard these changes.'
      const discard = await ask(
        'Discard unsaved work?',
        [message, ...details].join('\n\n'),
        request ? 'Discard and Quit' : 'Discard and Close'
      )
      if (!discard || active !== close) return false
      question = null
    }
    if (!consent.unchanged()) return false
    try {
      flushWorkbench()
      return true
    } catch (error) {
      if (request) throw error
      return ask(
        'Could not save workbench layout',
        `${getErrorMessage(error)}\n\nSome layout changes may not be restored.`,
        'Close Anyway'
      )
    }
  }

  function vote(request: QuitRequest, approve: boolean) {
    void native.quitVote(request, approve).catch((error) => onError('Could not confirm quit', error))
  }

  async function respond(request: QuitRequest) {
    let approve = false
    try {
      if (request.round === 'prepare' && !active) {
        active = { request, consent: snapshotQuitConsent() }
        approve = await prepare(active)
      } else if (request.round === 'validate' && active?.request?.attempt === request.attempt) {
        flushWorkbench()
        approve = active.consent.unchanged()
      }
    } catch (error) {
      onError('Could not quit', error)
    }
    vote(request, approve)
  }

  $effect(() => {
    if (active) return suspendKeybindings()
  })

  $effect(() => {
    if (active?.request && !active.consent.unchanged()) vote(active.request, false)
  })

  async function closeWindow(event: { preventDefault(): void }) {
    if (disposed || active) {
      event.preventDefault()
      if (active?.request) vote(active.request, false)
      return
    }
    let admitted = false
    try {
      const close = { request: null, consent: snapshotQuitConsent() }
      active = close
      admitted = await native.closeState(true)
      if (admitted && !disposed && (await prepare(close)) && active === close && close.consent.unchanged()) {
        // Service quit keeps all resources alive until native exits the whole app.
        stopWorkbenchPersistence()
        terminals.releaseAll()
        releaseAllEntries()
        return
      }
    } catch (error) {
      onError('Could not close window', error)
    }
    event.preventDefault()
    clear()
    if (admitted) await native.closeState(false).catch((error) => onError('Could not cancel close', error))
  }

  // Native owns transitions and timeout. Keep listening while a prompt is open
  // so a sibling's veto can immediately release this window.
  async function watchQuit() {
    let previous: QuitRequest | null = null
    while (!disposed) {
      previous = await native.quitWait(previous)
      if (disposed) return
      if (active?.request && active.request.attempt !== previous?.attempt) clear()
      if (previous) void respond(previous)
    }
  }

  onMount(() => {
    const listener = native.onCloseRequested(closeWindow)
    void listener.then(watchQuit).catch((error) => {
      if (disposed) return
      if (active?.request) clear(true)
      onError('Could not monitor window close', error)
    })
    return () => {
      disposed = true
      clear(true)
      void listener.then(
        (stop) => stop(),
        () => {}
      )
    }
  })
</script>

{@render content(active !== null)}
{#if active}
  <!-- The waiting dialog has no controls. Mount a fresh focus scope when a question arrives. -->
  {#key question}
    <Dialog.Root
      open={true}
      onOpenChange={(open) => {
        if (!open) question?.resolve(false)
      }}
    >
      <Dialog.Content escapeKeydownBehavior={question ? 'close' : 'ignore'} interactOutsideBehavior="ignore">
        {#if question}
          <Dialog.Title>{question.title}</Dialog.Title>
          <Dialog.Description class="max-h-[55dvh] overflow-auto wrap-anywhere">{question.message}</Dialog.Description>
          <Dialog.Footer>
            <Button variant="outline" onclick={question.resolve.bind(null, false)}>Keep Working</Button>
            <Button variant="destructive" onclick={question.resolve.bind(null, true)}>{question.label}</Button>
          </Dialog.Footer>
        {:else}
          <Dialog.Title class="flex items-center gap-2.5"><Spinner />Waiting for other windows…</Dialog.Title>
        {/if}
      </Dialog.Content>
    </Dialog.Root>
  {/key}
{/if}
