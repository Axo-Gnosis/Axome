<!--
  @component
  Right-click menu of the Markdown editor: link actions, clipboard, and the Format, Paragraph and
  Insert commands. Holds no CodeMirror imports so the editor stays out of the startup bundle.
-->
<script lang="ts">
  import type { Snippet } from 'svelte'
  import * as ContextMenu from '$lib/components/ui/context-menu'
  import { getEffectiveBindings } from '$lib/features/command-palette/shortcuts/overrides.svelte'
  import { formatShortcut } from '$lib/features/command-palette/shortcuts/spec'
  import { notify } from '$lib/features/notifications/state.svelte'
  import { platform } from '$lib/platform'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { copyToClipboard } from '$lib/utils/clipboard'
  import type { EditorCommand } from '../core/keymap'
  import type { MarkdownView } from './view'

  let {
    editor,
    readonly,
    children
  }: {
    editor: () => MarkdownView | null
    readonly: boolean
    children: Snippet
  } = $props()

  let link = $state<string | null>(null)

  const FORMAT = ['markdown.bold', 'markdown.italic', 'markdown.strikethrough', 'markdown.inlineCode']
  const HEADINGS = [
    'markdown.body',
    'markdown.heading1',
    'markdown.heading2',
    'markdown.heading3',
    'markdown.heading4',
    'markdown.heading5',
    'markdown.heading6'
  ]
  const BLOCKS = ['markdown.bulletList', 'markdown.numberedList', 'markdown.taskList', 'markdown.quote']
  const INSERT = [
    'markdown.insertLink',
    'markdown.insertImage',
    'markdown.insertTable',
    'markdown.insertCodeBlock',
    'markdown.insertAlert',
    'markdown.insertRule'
  ]

  function command(id: string): EditorCommand | undefined {
    return editor()?.commands.find((candidate) => candidate.id === id)
  }

  /** Menu labels drop the "Insert " prefix inside the Insert submenu. */
  function label(item: EditorCommand, prefix = ''): string {
    return prefix && item.label.startsWith(prefix) ? item.label.slice(prefix.length) : item.label
  }

  function shortcut(item: EditorCommand): string | null {
    const binding = getEffectiveBindings(`editor:${item.id}`, item.defaultKeybindings)[0]
    return binding ? formatShortcut(binding) : null
  }

  function run(item: EditorCommand) {
    const current = editor()
    if (!current) return
    // Focus first: a command that opens a panel moves focus there.
    current.view.focus()
    item.run(current.view)
  }

  function selectedText(): string {
    const view = editor()?.view
    if (!view) return ''
    return view.state.selection.ranges.map((range) => view.state.sliceDoc(range.from, range.to)).join('\n')
  }

  async function copy(cut: boolean) {
    const view = editor()?.view
    const text = selectedText()
    if (!view || !text) return
    const { doc, selection, readOnly } = view.state
    try {
      await platform.clipboard.writeText(text)
      // Cut removes only what was copied: skip it if the text or selection moved meanwhile.
      const unchanged = view.dom.isConnected && view.state.doc === doc && view.state.selection.eq(selection)
      if (cut && !readOnly && unchanged) {
        view.dispatch(view.state.replaceSelection(''), { userEvent: 'delete.cut' })
      }
    } catch (error) {
      notify.error('Clipboard unavailable', getErrorMessage(error))
    }
    if (view.dom.isConnected) view.focus()
  }

  async function paste() {
    const view = editor()?.view
    if (!view || view.state.readOnly) return
    try {
      const text = await platform.clipboard.readText()
      if (!view.dom.isConnected || view.state.readOnly) return
      view.dispatch(view.state.replaceSelection(text), { userEvent: 'input.paste', scrollIntoView: true })
    } catch (error) {
      notify.error('Clipboard unavailable', getErrorMessage(error))
    }
    if (view.dom.isConnected) view.focus()
  }

  function onContextMenu(event: MouseEvent) {
    link = editor()?.contextMenuAt(event.clientX, event.clientY) ?? null
  }
</script>

{#snippet commandItem(id: string, prefix = '')}
  {@const item = command(id)}
  {#if item}
    {@const keys = shortcut(item)}
    <ContextMenu.Item onSelect={() => run(item)}>
      <span>{label(item, prefix)}</span>
      {#if keys}
        <ContextMenu.Shortcut>{keys}</ContextMenu.Shortcut>
      {/if}
    </ContextMenu.Item>
  {/if}
{/snippet}

<ContextMenu.Root>
  <ContextMenu.Trigger class="block h-full min-h-0" oncontextmenucapture={onContextMenu}>
    {@render children()}
  </ContextMenu.Trigger>

  <ContextMenu.Content>
    {#if link}
      {@const href = link}
      <ContextMenu.Item onSelect={() => editor()?.openLink(href)}>
        <span>Open Link</span>
      </ContextMenu.Item>
      <ContextMenu.Item onSelect={() => void copyToClipboard(href, 'Clipboard unavailable')}>
        <span>Copy Link Address</span>
      </ContextMenu.Item>
      <ContextMenu.Separator />
    {/if}
    {#if !readonly}
      <ContextMenu.Item onSelect={() => void copy(true)}>
        <span>Cut</span>
      </ContextMenu.Item>
    {/if}
    <ContextMenu.Item onSelect={() => void copy(false)}>
      <span>Copy</span>
    </ContextMenu.Item>
    {#if !readonly}
      <ContextMenu.Item onSelect={() => void paste()}>
        <span>Paste</span>
      </ContextMenu.Item>
      <ContextMenu.Separator />
      <ContextMenu.Sub>
        <ContextMenu.SubTrigger><span>Format</span></ContextMenu.SubTrigger>
        <ContextMenu.SubContent>
          {#each FORMAT as id (id)}
            {@render commandItem(id)}
          {/each}
        </ContextMenu.SubContent>
      </ContextMenu.Sub>
      <ContextMenu.Sub>
        <ContextMenu.SubTrigger><span>Paragraph</span></ContextMenu.SubTrigger>
        <ContextMenu.SubContent>
          {#each HEADINGS as id (id)}
            {@render commandItem(id)}
          {/each}
          <ContextMenu.Separator />
          {#each BLOCKS as id (id)}
            {@render commandItem(id)}
          {/each}
        </ContextMenu.SubContent>
      </ContextMenu.Sub>
      <ContextMenu.Sub>
        <ContextMenu.SubTrigger><span>Insert</span></ContextMenu.SubTrigger>
        <ContextMenu.SubContent>
          {#each INSERT as id (id)}
            {@render commandItem(id, 'Insert ')}
          {/each}
        </ContextMenu.SubContent>
      </ContextMenu.Sub>
    {/if}
  </ContextMenu.Content>
</ContextMenu.Root>
