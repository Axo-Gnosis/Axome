import { hostOf, splitLocation } from '$lib/utils/location'
import { resolveProjectFile } from '$lib/utils/paths'
import { platform } from '$lib/platform'
import { DND_MIME, type DragPayload } from '$lib/features/dnd/payload'
import { SvelteSet } from 'svelte/reactivity'
import { dragObserver, frameAt } from '$lib/features/dnd/observer.svelte'
import { DropRegistry } from '$lib/features/dnd/registry.svelte'
import { notify } from '$lib/features/notifications/state.svelte'
import { getErrorMessage } from '$lib/utils/client-error'

interface TerminalDropObserverArgs {
  runKey: string
  folderPath: string
  canAcceptDrop?: () => boolean
  onInsertText: (text: string) => void
}

const hoverStore = new SvelteSet<string>()

function clearHover(runKey: string): void {
  hoverStore.delete(runKey)
}

/** A remote workspace's shell runs on the daemon; this desktop's files are unreachable from it. */
function acceptsOsFiles(folderPath: string): boolean {
  return !hostOf(folderPath)
}

function canAccept(payload: DragPayload | null, folderPath: string): boolean {
  if (!payload) return false
  return payload.items.some((item) => {
    if (item.kind === 'file') return !item.isDir
    if (item.kind === 'os-files') return acceptsOsFiles(folderPath) && item.paths.length > 0
    return false
  })
}

/**
 * Absolute paths for the payload, or `null` when a file item belongs
 * to another folder — its path is relative to a different workspace
 * root, so inserting it into this shell would be wrong.
 *
 * A remote workspace's shell sees the daemon's filesystem, so it gets the
 * host-native path rather than the `axome://` URI that names it here.
 */
function collectPathsFromPayload(payload: DragPayload, folderPath: string): string[] | null {
  const paths: string[] = []
  for (const item of payload.items) {
    if (item.kind === 'file' && !item.isDir) {
      if (item.folderPath !== folderPath) return null
      const absolute = resolveProjectFile(folderPath, item.path)
      paths.push(splitLocation(absolute).path)
    } else if (item.kind === 'os-files' && acceptsOsFiles(folderPath)) {
      paths.push(...item.paths)
    }
  }
  return paths
}

function dropEnabled(args: TerminalDropObserverArgs): boolean {
  return args.canAcceptDrop?.() ?? true
}

async function collectImagePathsFromEvent(event: DragEvent): Promise<string[]> {
  const native = platform.native
  if (!native) return []
  const files = Array.from(event.dataTransfer?.files ?? [])
  const images = files.filter((file) => file.type.startsWith('image/'))
  if (images.length === 0) return []

  const tempPaths: string[] = []
  for (const image of images) {
    const bytes = new Uint8Array(await image.arrayBuffer())
    const path = await native.osDrop.saveDroppedBytes(bytes, image.name || 'dropped-image.png')
    tempPaths.push(path)
  }
  return tempPaths
}

/** Shared drop handler for both the DOM observer and the DropRegistry path. */
async function insertFromPayload(args: TerminalDropObserverArgs, payload: DragPayload, event?: DragEvent) {
  try {
    const payloadPaths = collectPathsFromPayload(payload, args.folderPath)
    if (payloadPaths === null) {
      notify.warning('Different folder')
      return
    }
    const insertPaths =
      payloadPaths.length > 0 || !event || !acceptsOsFiles(args.folderPath)
        ? payloadPaths
        : await collectImagePathsFromEvent(event)
    const unique = Array.from(new Set(insertPaths))
    if (unique.length === 0) return
    args.onInsertText(`${unique.map((path) => preparePathForShell(path)).join(' ')} `)
  } catch (error) {
    notify.error('Terminal drop failed', getErrorMessage(error))
  }
}

function isCenterDropFrame(frame: { localX: number; localY: number; width: number; height: number }): boolean {
  const edgeX = frame.width * 0.15
  const edgeY = frame.height * 0.15
  return (
    frame.localX >= edgeX &&
    frame.localX <= frame.width - edgeX &&
    frame.localY >= edgeY &&
    frame.localY <= frame.height - edgeY
  )
}

function isCenterDropPoint(element: HTMLElement, clientX: number, clientY: number): boolean {
  const frame = frameAt(element, clientX, clientY)
  return frame ? isCenterDropFrame(frame) : false
}

export function terminalDropObserver(args: TerminalDropObserverArgs) {
  const observer = dragObserver({
    accept: (payload, types) => {
      if (!dropEnabled(args)) return false
      if (payload) return canAccept(payload, args.folderPath)
      return (
        types.includes(DND_MIME.AXOME_FILE) ||
        (acceptsOsFiles(args.folderPath) && types.includes(DND_MIME.FILES)) ||
        types.includes(DND_MIME.TEXT)
      )
    },
    onOver: (_event, frame) => {
      if (!dropEnabled(args) || !isCenterDropFrame(frame)) {
        clearHover(args.runKey)
        return
      }
      hoverStore.add(args.runKey)
    },
    onLeave: () => {
      clearHover(args.runKey)
    },
    onDrop: async (event, payload, frame) => {
      clearHover(args.runKey)
      if (!dropEnabled(args) || (frame && !isCenterDropFrame(frame))) return
      await insertFromPayload(args, payload, event)
    }
  })

  return (element: HTMLElement) => {
    const disposeObserver = observer(element)
    const onTextDrop = (event: DragEvent) => {
      const transfer = event.dataTransfer
      if (
        !transfer ||
        transfer.getData(DND_MIME.AXOME_ITEM) ||
        !transfer.types.includes(DND_MIME.TEXT) ||
        !dropEnabled(args) ||
        !isCenterDropPoint(element, event.clientX, event.clientY)
      ) {
        return
      }
      const path = transfer.getData(DND_MIME.TEXT).trim()
      if (!path) return
      event.preventDefault()
      clearHover(args.runKey)
      args.onInsertText(`${preparePathForShell(path)} `)
    }
    element.addEventListener('drop', onTextDrop)
    const disposeRegistry = DropRegistry.register({
      id: `terminal:${args.runKey}`,
      element,
      accept: (payload) => dropEnabled(args) && canAccept(payload, args.folderPath),
      hitTest: (_payload, clientX, clientY) => isCenterDropPoint(element, clientX, clientY),
      hover: () => {
        hoverStore.add(args.runKey)
      },
      leave: () => {
        clearHover(args.runKey)
      },
      dispatch: async (payload) => {
        clearHover(args.runKey)
        if (!dropEnabled(args)) return
        await insertFromPayload(args, payload)
      }
    })

    return () => {
      element.removeEventListener('drop', onTextDrop)
      disposeRegistry()
      clearHover(args.runKey)
      disposeObserver()
    }
  }
}

export function isTerminalDropActive(runKey: string): boolean {
  return hoverStore.has(runKey)
}

function preparePathForShell(path: string): string {
  return `'${path.replaceAll("'", "'\\''")}'`
}
