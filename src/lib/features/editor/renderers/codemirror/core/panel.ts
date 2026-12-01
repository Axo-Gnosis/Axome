// A CodeMirror panel whose content is a Svelte component.
import { Facet } from '@codemirror/state'
import type { EditorView, Panel, PanelConstructor, ViewUpdate } from '@codemirror/view'
import { mount, unmount, type Component } from 'svelte'

/** Svelte contexts of the component that owns the editor; panels mount outside its tree. */
export const svelteContext = Facet.define<Map<unknown, unknown>, Map<unknown, unknown>>({
  combine: (values) => values[0] ?? new Map()
})

/** Subscribes to the editor's updates while the panel is open; returns the unsubscribe. */
export type PanelUpdates = (listener: (update: ViewUpdate) => void) => () => void

export function sveltePanel<P extends Record<string, unknown>>(
  component: Component<P>,
  props: (view: EditorView, updates: PanelUpdates) => P
): PanelConstructor {
  return (view): Panel => {
    const dom = document.createElement('div')
    const listeners = new Set<(update: ViewUpdate) => void>()
    const updates: PanelUpdates = (listener) => {
      listeners.add(listener)
      return () => listeners.delete(listener)
    }
    let instance: ReturnType<typeof mount> | null = null
    return {
      dom,
      top: true,
      mount() {
        instance = mount(component, {
          target: dom,
          props: props(view, updates),
          context: view.state.facet(svelteContext)
        })
      },
      update(update) {
        for (const listener of listeners) listener(update)
      },
      destroy() {
        listeners.clear()
        if (instance) void unmount(instance)
        instance = null
      }
    }
  }
}
