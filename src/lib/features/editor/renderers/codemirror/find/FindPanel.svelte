<!--
  @component
  Find and Replace for CodeMirror editors, laid out like Monaco's find widget:
  a 33px Find row and an optional Replace row, floated top right by the editor theme.
-->
<script lang="ts">
  import {
    closeSearchPanel,
    findNext,
    findPrevious,
    getSearchQuery,
    replaceAll,
    replaceNext,
    SearchQuery,
    setSearchQuery
  } from '@codemirror/search'
  import type { EditorView, ViewUpdate } from '@codemirror/view'
  import {
    ArrowDown01Icon,
    ArrowRight01Icon,
    ArrowUp01Icon,
    CaseSensitiveIcon,
    RegexIcon,
    ReplaceAllIcon,
    ReplaceIcon,
    WholeWordIcon,
    XIcon
  } from '@hugeicons/core-free-icons'
  import { onMount, untrack } from 'svelte'
  import { IconButton } from '$lib/components/ui/button'
  import { Input } from '$lib/components/ui/input'
  import Icon from '$lib/icons/Icon.svelte'
  import { cn } from '$lib/utils/cn'
  import { logicalKey } from '$lib/utils/keyboardEvent'
  import type { PanelUpdates } from '../core/panel'
  import { countMatches, replaceOpen, setReplaceOpen } from './find'

  let { view, updates }: { view: EditorView; updates: PanelUpdates } = $props()

  const LIMIT = 9999
  const LARGE_DOCUMENT = 200_000

  // The panel lives and dies with one view.
  const initialState = untrack(() => view.state)
  const initial = getSearchQuery(initialState)
  let search = $state(initial.search)
  let replace = $state(initial.replace)
  let caseSensitive = $state(initial.caseSensitive)
  let wholeWord = $state(initial.wholeWord)
  let regexp = $state(initial.regexp)
  let showReplace = $state(initialState.field(replaceOpen, false) ?? false)
  let readonly = $state(initialState.readOnly)
  let starts = $state.raw<number[]>([])
  let selectionFrom = $state(initialState.selection.main.from)
  let findInput = $state<HTMLInputElement | null>(null)

  const total = $derived(starts.length)
  const current = $derived(starts.indexOf(selectionFrom) + 1)
  const countLabel = $derived(
    search === ''
      ? ''
      : total === 0
        ? 'No results'
        : `${current === 0 ? '?' : current} of ${total >= LIMIT ? `${LIMIT}+` : total}`
  )

  let countTimer: ReturnType<typeof setTimeout> | null = null

  function recount(debounce: boolean) {
    if (countTimer) clearTimeout(countTimer)
    countTimer = null
    const run = () => {
      countTimer = null
      starts = countMatches(view.state, getSearchQuery(view.state), LIMIT)
    }
    if (debounce && view.state.doc.length > LARGE_DOCUMENT) countTimer = setTimeout(run, 100)
    else run()
  }

  function commit() {
    view.dispatch({
      effects: setSearchQuery.of(new SearchQuery({ search, caseSensitive, regexp, wholeWord, replace }))
    })
  }

  function toggle(option: 'caseSensitive' | 'wholeWord' | 'regexp') {
    if (option === 'caseSensitive') caseSensitive = !caseSensitive
    else if (option === 'wholeWord') wholeWord = !wholeWord
    else regexp = !regexp
    commit()
  }

  function close() {
    closeSearchPanel(view)
    view.focus()
  }

  function setShowReplace(open: boolean) {
    view.dispatch({ effects: setReplaceOpen.of(open) })
  }

  /** Alt+C/W/R toggles, shared by both inputs. */
  function toggleKey(event: KeyboardEvent): boolean {
    if (!event.altKey || event.ctrlKey || event.metaKey) return false
    const option =
      event.code === 'KeyC'
        ? 'caseSensitive'
        : event.code === 'KeyW'
          ? 'wholeWord'
          : event.code === 'KeyR'
            ? 'regexp'
            : null
    if (!option) return false
    toggle(option)
    return true
  }

  function onFindKeydown(event: KeyboardEvent) {
    const key = logicalKey(event)
    if (key === 'Enter') {
      if (event.shiftKey) findPrevious(view)
      else findNext(view)
    } else if (key === 'Escape') {
      close()
    } else if (!toggleKey(event)) {
      return
    }
    event.preventDefault()
  }

  function onReplaceKeydown(event: KeyboardEvent) {
    const key = logicalKey(event)
    if (key === 'Enter' && event.ctrlKey && event.altKey) replaceAll(view)
    else if (key === 'Enter') replaceNext(view)
    else if (key === 'Escape') close()
    else if (!toggleKey(event)) return
    event.preventDefault()
  }

  function onUpdate(update: ViewUpdate) {
    const query = getSearchQuery(update.state)
    const queryChanged = !query.eq(getSearchQuery(update.startState))
    if (queryChanged) {
      // Prefill from openSearchPanel, or our own commit echoing back.
      search = query.search
      replace = query.replace
      caseSensitive = query.caseSensitive
      wholeWord = query.wholeWord
      regexp = query.regexp
    }
    showReplace = update.state.field(replaceOpen, false) ?? false
    readonly = update.state.readOnly
    if (queryChanged || update.docChanged) recount(update.docChanged && !queryChanged)
    selectionFrom = update.state.selection.main.from
  }

  onMount(() => {
    recount(false)
    // openSearchPanel refocuses the input marked as the main field when the panel is already open.
    findInput?.setAttribute('main-field', 'true')
    findInput?.focus()
    findInput?.select()
    const unsubscribe = updates(onUpdate)
    return () => {
      unsubscribe()
      if (countTimer) clearTimeout(countTimer)
    }
  })
</script>

<div data-slot="find-panel" class="flex flex-col gap-1 p-1 text-sm">
  <div class="flex h-[25px] items-center gap-1">
    {#if !readonly}
      <IconButton
        tooltip={showReplace ? 'Hide Replace' : 'Show Replace'}
        aria-expanded={showReplace}
        onclick={() => setShowReplace(!showReplace)}
      >
        <Icon icon={showReplace ? ArrowDown01Icon : ArrowRight01Icon} size={14} />
      </IconButton>
    {/if}
    <Input
      bind:ref={findInput}
      value={search}
      placeholder="Find"
      aria-label="Find"
      class="h-6 w-56 min-w-12 shrink py-0 font-mono text-sm"
      oninput={(event) => {
        search = event.currentTarget.value
        commit()
      }}
      onkeydown={onFindKeydown}
    />
    <IconButton tooltip="Match Case (Alt+C)" active={caseSensitive} onclick={() => toggle('caseSensitive')}>
      <Icon icon={CaseSensitiveIcon} size={14} />
    </IconButton>
    <IconButton tooltip="Match Whole Word (Alt+W)" active={wholeWord} onclick={() => toggle('wholeWord')}>
      <Icon icon={WholeWordIcon} size={14} />
    </IconButton>
    <IconButton tooltip="Use Regular Expression (Alt+R)" active={regexp} onclick={() => toggle('regexp')}>
      <Icon icon={RegexIcon} size={14} />
    </IconButton>
    <span
      role="status"
      class={cn('min-w-[72px] px-1 text-xs whitespace-nowrap', total === 0 ? 'text-danger' : 'text-muted')}
    >
      {countLabel}
    </span>
    <IconButton tooltip="Previous Match (Shift+Enter)" disabled={total === 0} onclick={() => findPrevious(view)}>
      <Icon icon={ArrowUp01Icon} size={14} />
    </IconButton>
    <IconButton tooltip="Next Match (Enter)" disabled={total === 0} onclick={() => findNext(view)}>
      <Icon icon={ArrowDown01Icon} size={14} />
    </IconButton>
    <IconButton tooltip="Close (Esc)" onclick={close}>
      <Icon icon={XIcon} size={14} />
    </IconButton>
  </div>
  {#if showReplace && !readonly}
    <div class="flex h-[25px] items-center gap-1 pl-6">
      <Input
        value={replace}
        placeholder="Replace"
        aria-label="Replace"
        class="h-6 w-56 min-w-12 shrink py-0 font-mono text-sm"
        oninput={(event) => {
          replace = event.currentTarget.value
          commit()
        }}
        onkeydown={onReplaceKeydown}
      />
      <IconButton tooltip="Replace (Enter)" disabled={total === 0} onclick={() => replaceNext(view)}>
        <Icon icon={ReplaceIcon} size={14} />
      </IconButton>
      <IconButton tooltip="Replace All (Ctrl+Alt+Enter)" disabled={total === 0} onclick={() => replaceAll(view)}>
        <Icon icon={ReplaceAllIcon} size={14} />
      </IconButton>
    </div>
  {/if}
</div>
