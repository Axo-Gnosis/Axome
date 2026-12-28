<!--
  @component
  The Writing editor a Markdown file tab mounts. It edits the file's Monaco text model, the same
  buffer Source shows, so saving, dirty state and unsaved edits work as in any text tab.
-->
<script lang="ts">
  import type { editor as monacoEditor } from 'monaco-editor'
  import { getAllContexts, onMount } from 'svelte'
  import {
    onEditorBlur,
    onEditorDestroy,
    onEditorFocus,
    publishEditorActions
  } from '$lib/features/editor/actions.svelte'
  import { onOverridesChange } from '$lib/features/command-palette/shortcuts/overrides.svelte'
  import { loadMonaco } from '$lib/features/editor/renderers/monaco/core/monaco'
  import { getActivePolarity } from '$lib/features/theme/state.svelte'
  import { acquireTextModel } from '$lib/features/editor/renderers/monaco/text/modelCache'
  import { ModelValueSync } from '$lib/features/editor/renderers/monaco/text/valueSync'
  import {
    registerMountedTextSurface,
    takePendingTextReveal,
    unregisterMountedTextSurface,
    type MountedTextSurfaceController
  } from '$lib/features/workbench/surfaces/text/buffers.svelte'
  import { isAnyModalOpen } from '$lib/utils/modalRegistry.svelte'
  import MarkdownContextMenu from './MarkdownContextMenu.svelte'
  import type { MarkdownView, MarkdownWidth, WritingViewState } from './view'

  let {
    tabId,
    value,
    readonly,
    width,
    folderPath,
    projectFile,
    diskPath,
    markdownFolder,
    markdownFile,
    onchange
  }: {
    tabId: string
    value: string
    readonly: boolean
    width: MarkdownWidth
    folderPath: string
    projectFile: string | null
    diskPath: string | null
    markdownFolder: string
    markdownFile: string | null
    onchange: (value: string) => void
  } = $props()

  const componentContext = getAllContexts()
  let host = $state<HTMLDivElement | null>(null)
  let editor = $state.raw<MarkdownView | null>(null)
  let model: monacoEditor.ITextModel | null = null
  const sync = new ModelValueSync((next) => onchange(next))

  onMount(() => {
    let disposed = false
    let cleanup: (() => void) | null = null

    async function init() {
      const [monaco, cm] = await Promise.all([loadMonaco(), import('./view')])
      if (disposed || !host) return

      const handle = readonly
        ? null
        : acquireTextModel<WritingViewState>({
            monaco,
            tabId,
            diskPath,
            value,
            language: 'markdown',
            viewKind: 'writing'
          })
      const textModel = handle?.model ?? monaco.editor.createModel(value, 'markdown')
      model = textModel

      const actions = () => (mv ? cm.commandActions(mv.view, mv.commands) : [])
      let mv: MarkdownView | null = null
      mv = cm.createMarkdownView({
        parent: host,
        model: textModel,
        restored: handle?.restoreViewState() ?? null,
        readonly,
        width,
        polarity: getActivePolarity(),
        context: { folderPath, projectFile, diskPath, markdownFolder, markdownFile, readonly },
        svelteContext: componentContext,
        onChange: () => sync.report(textModel.getValue()),
        onFocus: () => {
          if (mv) onEditorFocus(mv.view, actions)
        },
        onBlur: () => onEditorBlur()
      })
      const markdownView = mv
      const view = markdownView.view
      editor = markdownView
      handle?.attachEditor(() => markdownView.viewState())

      const controller: MountedTextSurfaceController = {
        focus: () => view.focus(),
        reveal: (target) => markdownView.reveal(target)
      }
      registerMountedTextSurface(tabId, controller)
      const reveal = takePendingTextReveal(tabId)
      if (reveal) controller.reveal(reveal)

      sync.adopt(textModel.getValue(), value)

      publishEditorActions(view, actions())
      const stopOverrides = onOverridesChange(() => markdownView.refreshKeymap())

      // Freshly opened tabs start ready to type; the modal guard keeps palette and settings focus.
      if (!isAnyModalOpen()) {
        view.focus()
        requestAnimationFrame(() => {
          if (!disposed) view.focus()
        })
      }

      cleanup = () => {
        stopOverrides()
        onEditorDestroy(view)
        unregisterMountedTextSurface(tabId, controller)
        if (handle) {
          handle.detachEditor()
          handle.saveViewState(markdownView.viewState())
        }
        markdownView.destroy()
        if (handle) handle.release()
        else textModel.dispose()
      }
    }

    void init()

    return () => {
      disposed = true
      cleanup?.()
      cleanup = null
      editor = null
      model = null
    }
  })

  // Sync external value changes (file reloads) into the model; Writing follows the model.
  // Skip when the value originated from the editor itself (typing).
  $effect(() => {
    if (!editor || !model) return
    if (sync.takes(value) && value !== model.getValue()) model.setValue(value)
  })

  $effect(() => {
    editor?.setWidth(width)
  })

  $effect(() => {
    editor?.setPolarity(getActivePolarity())
  })
</script>

<MarkdownContextMenu editor={() => editor} {readonly}>
  <div bind:this={host} class="h-full min-h-0"></div>
</MarkdownContextMenu>
