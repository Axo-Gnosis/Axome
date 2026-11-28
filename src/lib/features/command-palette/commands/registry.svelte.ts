import type { IconData } from '$lib/icons/Icon.svelte'
import type { ChatContext } from '$lib/features/chat/keymap/commands'
import type { Command, CommandGroup } from './types'
import { getGitCommandDefinitions } from './git.svelte'
import { getTextEditorActions } from '$lib/features/editor/renderers/monaco/text/actions.svelte'
import { platform } from '$lib/platform'
import {
  clearAllNotifications,
  getNotifications,
  isNotificationCenterOpen,
  setNotificationCenterOpen
} from '$lib/features/notifications/state.svelte'
import { svgUrl } from '$lib/features/sessions/harnesses/catalog'
import { getLaunchOptions } from '$lib/features/sessions/harnesses/state.svelte'
import { getShellListing } from '$lib/features/shells/state.svelte'
import { isSidebarCollapsed, toggleSidebar } from '$lib/features/app-shell/sidebar/state.svelte'
import { zoomIn, zoomOut, zoomReset } from '$lib/features/app-shell/zoom/state.svelte'
import { localHostLabel, openBrowser } from '$lib/features/browser/state.svelte'
import { getServers } from '$lib/features/browser/places.svelte'
import { openRemoteManager } from '$lib/features/remotes/state.svelte'
import { getGroups, getTabGroup, retryGroup } from '$lib/features/workbench/groups.svelte'
import { openCommandPaletteWithSearch, toggleCommandPalette } from '$lib/features/command-palette/state.svelte'
import {
  isIndentRainbowEnabled,
  toggleIndentRainbow
} from '$lib/features/editor/renderers/monaco/text/indentRainbow.svelte'
import { splitRemotePath } from '$lib/utils/paths'
import { openSettingsPage } from '$lib/features/settings/dialog/state.svelte'
import {
  closeActiveTab,
  closeCurrentWorkbench,
  createSession,
  newChatInActiveFolder,
  newNoteInActiveFolder,
  newDefaultSession,
  newEmptyFile,
  newTerminalSession,
  newTerminalWithPreset,
  newWindow,
  openActiveFolderInExternalTerminal,
  openFolderPicker,
  openFolderSettingsFile,
  openGlobalSettingsFile,
  openSettings,
  reloadEnvironment,
  reloadIntegrations,
  reloadView,
  reopenClosed,
  rerunLastFolderTask,
  revealActiveFolderInFileManager,
  showFiles,
  showTasks,
  takeOverServerWorkbench,
  moveServerWorkbenchToNewWindow,
  removeServerWorkbenchFromWindow
} from '$lib/features/app-actions/actions.svelte'
import { getTasksReactive } from '$lib/features/tasks/state.svelte'
import { getLastTaskId } from '$lib/features/tasks/service.svelte'
import { getActiveFolderPath, getActiveTab, hasClosedItems } from '$lib/features/workbench/state.svelte'
import {
  activeCompareFile,
  compareFileWith,
  compareWithClipboard
} from '$lib/features/workbench/surfaces/diff/compare.svelte'
import {
  BellIcon,
  BrainIcon,
  ClipboardPasteIcon,
  CompassIcon,
  FilePlusCornerIcon,
  FolderOpenIcon,
  GitCompareIcon,
  MessagesSquareIcon,
  NoteIcon,
  PaintbrushIcon,
  PanelLeftIcon,
  PlayIcon,
  PlusIcon,
  RefreshCwIcon,
  UndoIcon,
  RefreshIcon,
  Search01Icon,
  Settings01Icon,
  SquareArrowOutUpRightIcon,
  TerminalIcon,
  ServerIcon,
  Undo02Icon,
  XIcon,
  ZoomInIcon,
  ZoomOutIcon
} from '@hugeicons/core-free-icons'

export type ShortcutCommandSource = 'app' | 'editor' | 'chat'
export type TerminalPolicy = 'skip-shell' | 'skip-shell-keeps-modals'

type Dynamic<T> = T | (() => T)

export interface AppCommandDefinition {
  id: string
  label: Dynamic<string>
  group: string
  keywords: Dynamic<string[]>
  icon?: IconData
  iconSrc?: string
  defaultKeybindings?: string[]
  dangerous?: boolean
  terminalPolicy?: TerminalPolicy
  showInPalette?: boolean
  native?: true
  visible?: () => boolean
  subtitle?: () => string | undefined
  run: () => void | Promise<unknown>
}

/** A rebindable command as Settings lists it; each source dispatches its own. */
export interface ShortcutCommandDefinition {
  id: string
  label: string
  group: string
  keywords: string[]
  source: ShortcutCommandSource
  /** Chat commands only: where in the chat view the binding applies (see `chatBindingsOverlap`). */
  chatContext?: ChatContext
  dangerous?: boolean
  defaultKeybindings: string[]
  terminalPolicy?: TerminalPolicy
}

function resolve<T>(value: Dynamic<T>): T {
  return typeof value === 'function' ? (value as () => T)() : value
}

function activeFolderVisible(): boolean {
  return getActiveFolderPath() !== null
}

function lastTaskLabel(): string | null {
  const folderPath = getActiveFolderPath()
  if (!folderPath) return null
  const lastId = getLastTaskId(folderPath)
  if (!lastId) return null
  const tasks = getTasksReactive(folderPath)
  return tasks.find((task) => task.id === lastId)?.label ?? lastId
}

function appCommand(definition: AppCommandDefinition): AppCommandDefinition {
  return definition
}

export function getAppCommandDefinitions(): AppCommandDefinition[] {
  const sessionCommands = getLaunchOptions(getActiveFolderPath()).map(({ harness, preset, label, status }) =>
    appCommand({
      id: `new-session-${harness.id}${preset === null ? '' : `:${preset}`}`,
      label: `New ${label} Session`,
      group: 'Sessions',
      iconSrc: svgUrl(harness.icon),
      keywords: ['new', 'session', 'agent', harness.label, preset ?? ''],
      visible: () => activeFolderVisible() && status?.status === 'connected',
      run: () => createSession(harness.id, preset)
    })
  )
  const shellCommands = getShellListing(getActiveFolderPath()).presets.map(({ name }) =>
    appCommand({
      id: `new-terminal:${name}`,
      label: `New Terminal · ${name}`,
      group: 'Sessions',
      icon: TerminalIcon,
      keywords: ['terminal', 'shell', name],
      visible: activeFolderVisible,
      run: () => newTerminalWithPreset(name)
    })
  )

  const serverCommands = platform.native
    ? getServers().map(({ name }) =>
        appCommand({
          id: `browse-server-${name}`,
          label: `Browse ${name}`,
          group: 'Places',
          icon: ServerIcon,
          keywords: ['browse', 'remote', 'server', name],
          run: () => openBrowser({ server: name })
        })
      )
    : []
  const activeTab = getActiveTab()
  const activeGroup = activeTab ? getTabGroup(activeTab) : null
  const groupCommands = getGroups().flatMap((group) => [
    appCommand({
      id: `workbench-take-over-${group.server}`,
      label: `Take Over ${group.server} Workbench`,
      group: 'Workbenches',
      icon: ServerIcon,
      keywords: ['take', 'over', 'workbench', 'remote', group.server],
      visible: () => group.state === 'busy' || group.state === 'revoked',
      run: () => takeOverServerWorkbench(group.server)
    }),
    appCommand({
      id: `workbench-reconnect-${group.server}`,
      label: `Reconnect ${group.server} Workbench`,
      group: 'Workbenches',
      icon: RefreshCwIcon,
      keywords: ['reconnect', 'retry', 'offline', 'workbench', group.server],
      visible: () => group.state === 'offline',
      run: () => retryGroup(group.server)
    }),
    appCommand({
      id: `workbench-move-to-new-window-${group.server}`,
      label: `Move ${group.server} Workbench to New Window`,
      group: 'Workbenches',
      keywords: ['move', 'new', 'window', 'workbench', group.server],
      visible: () => group.state === 'active' && activeGroup?.server === group.server,
      run: () => moveServerWorkbenchToNewWindow(group.server)
    }),
    appCommand({
      id: `workbench-remove-from-window-${group.server}`,
      label: `Remove ${group.server} Workbench from Window`,
      group: 'Workbenches',
      icon: XIcon,
      keywords: ['remove', 'window', 'workbench', group.server],
      visible: () => group.state !== 'active',
      run: () => removeServerWorkbenchFromWindow(group.server)
    })
  ])
  return [
    appCommand({
      id: 'toggle-command-palette',
      label: 'Command Palette',
      group: 'General',
      keywords: ['command', 'palette', 'search'],
      defaultKeybindings: ['Ctrl+Shift+P'],
      terminalPolicy: 'skip-shell-keeps-modals',
      showInPalette: false,
      run: toggleCommandPalette
    }),
    appCommand({
      id: 'new-file',
      label: 'New File',
      group: 'File',
      icon: FilePlusCornerIcon,
      keywords: ['new', 'empty', 'untitled', 'file', 'create'],
      native: true,
      defaultKeybindings: ['Ctrl+N'],
      visible: activeFolderVisible,
      run: newEmptyFile
    }),
    appCommand({
      id: 'new-window',
      label: 'New Window',
      group: 'File',
      keywords: ['new', 'window', 'workbench'],
      native: true,
      defaultKeybindings: ['Ctrl+Shift+N'],
      terminalPolicy: 'skip-shell',
      run: newWindow
    }),
    appCommand({
      id: 'open-folder',
      label: 'Open Folder',
      group: 'File',
      icon: FolderOpenIcon,
      keywords: ['open', 'folder', 'directory', 'places', 'workbench', 'remote', 'server', 'recent', 'browse'],
      defaultKeybindings: ['Ctrl+O'],
      terminalPolicy: 'skip-shell-keeps-modals',
      run: () => openBrowser()
    }),
    appCommand({
      id: 'open-folder-native',
      label: 'Open Folder with System Dialog…',
      group: 'File',
      icon: FolderOpenIcon,
      keywords: ['open', 'folder', 'directory', 'native', 'system', 'dialog'],
      native: true,
      run: openFolderPicker
    }),
    ...(platform.workbench.closeCurrent
      ? [
          appCommand({
            id: 'close-workbench',
            label: 'Close Workbench',
            group: 'File',
            icon: XIcon,
            keywords: ['close', 'workbench', 'stop'],
            dangerous: true,
            run: closeCurrentWorkbench
          })
        ]
      : []),
    appCommand({
      id: 'browse-local',
      label: `Browse ${localHostLabel()}`,
      group: 'Places',
      icon: CompassIcon,
      keywords: ['browse', 'local', 'folder', localHostLabel()],
      run: () => openBrowser({ server: null })
    }),
    ...serverCommands,
    ...groupCommands,
    appCommand({
      id: 'manage-servers',
      label: 'Manage Servers…',
      group: 'Places',
      icon: ServerIcon,
      keywords: ['manage', 'pair', 'remote', 'server'],
      native: true,
      run: openRemoteManager
    }),
    appCommand({
      id: 'settings',
      label: 'Settings',
      group: 'General',
      icon: Settings01Icon,
      keywords: ['preferences', 'config', 'options'],
      defaultKeybindings: ['Ctrl+,'],
      terminalPolicy: 'skip-shell',
      run: openSettings
    }),
    appCommand({
      id: 'accounts-settings',
      label: 'Accounts Settings',
      group: 'General',
      icon: Settings01Icon,
      keywords: ['accounts', 'subscriptions', 'usage', 'limits', 'claude', 'chatgpt', 'codex', 'login'],
      run: () => openSettingsPage('accounts')
    }),
    appCommand({
      id: 'memory-settings',
      label: 'Memory Settings',
      group: 'General',
      icon: BrainIcon,
      keywords: ['memory', 'capture', 'notes', 'bank'],
      run: () => openSettingsPage('memory')
    }),
    appCommand({
      id: 'open-global-settings',
      label: 'Open Global Settings',
      group: 'General',
      icon: Settings01Icon,
      keywords: ['settings', 'preferences', 'jsonc', 'global', 'user'],
      native: true,
      run: openGlobalSettingsFile
    }),
    appCommand({
      id: 'open-folder-settings',
      label: 'Open Folder Settings',
      group: 'General',
      icon: Settings01Icon,
      keywords: ['settings', 'preferences', 'jsonc', 'folder', 'axome'],
      visible: activeFolderVisible,
      run: openFolderSettingsFile
    }),
    appCommand({
      id: 'reload-integrations',
      label: 'Reload Integrations',
      group: 'General',
      icon: RefreshCwIcon,
      keywords: ['integrations', 'reload', 'languages', 'grammars', 'formatters', 'lsp'],
      terminalPolicy: 'skip-shell',
      run: reloadIntegrations
    }),
    appCommand({
      id: 'reload-environment',
      label: 'Reload Environment',
      group: 'General',
      icon: RefreshCwIcon,
      keywords: ['environment', 'env', 'reload', 'path', 'variables', 'home-manager'],
      terminalPolicy: 'skip-shell',
      run: reloadEnvironment
    }),
    appCommand({
      id: 'reveal-in-file-manager',
      label: 'Reveal in File Manager',
      group: 'File',
      icon: SquareArrowOutUpRightIcon,
      keywords: ['open', 'folder', 'explorer', 'finder', 'nautilus', 'files'],
      native: true,
      visible: () => activeFolderVisible() && !splitRemotePath(getActiveFolderPath() ?? ''),
      run: revealActiveFolderInFileManager
    }),
    appCommand({
      id: 'open-in-external-terminal',
      label: 'Open in External Terminal',
      group: 'File',
      icon: TerminalIcon,
      keywords: ['terminal', 'shell', 'external', 'launch', 'kitty', 'alacritty', 'wezterm', 'gnome', 'konsole'],
      native: true,
      visible: activeFolderVisible,
      run: openActiveFolderInExternalTerminal
    }),
    appCommand({
      id: 'new-chat',
      label: 'New Chat',
      group: 'Sessions',
      icon: MessagesSquareIcon,
      keywords: ['new', 'chat', 'axo', 'agent'],
      visible: activeFolderVisible,
      run: newChatInActiveFolder
    }),
    appCommand({
      id: 'new-note',
      label: 'New Note',
      group: 'Notes',
      icon: NoteIcon,
      keywords: ['note', 'jot', 'capture', 'remember'],
      defaultKeybindings: ['Ctrl+Alt+N'],
      terminalPolicy: 'skip-shell',
      visible: activeFolderVisible,
      run: newNoteInActiveFolder
    }),
    appCommand({
      id: 'new-session',
      label: 'New Session',
      group: 'Sessions',
      icon: PlusIcon,
      keywords: ['new', 'session', 'agent', 'default', 'preset'],
      visible: activeFolderVisible,
      run: newDefaultSession
    }),
    ...sessionCommands,
    appCommand({
      id: 'new-terminal',
      label: 'New Terminal',
      group: 'Sessions',
      icon: TerminalIcon,
      keywords: ['terminal', 'shell', 'console'],
      // Web: Ctrl+T/W/Shift+T belong to browser tab management.
      defaultKeybindings: platform.native ? ['Ctrl+T'] : [],
      visible: activeFolderVisible,
      run: newTerminalSession
    }),
    ...shellCommands,
    appCommand({
      id: 'files.show',
      label: 'Go to File',
      group: 'File',
      icon: Search01Icon,
      keywords: ['files', 'file', 'search', 'open', 'goto', 'quick', '/'],
      defaultKeybindings: ['Ctrl+P'],
      terminalPolicy: 'skip-shell-keeps-modals',
      visible: activeFolderVisible,
      run: showFiles
    }),
    appCommand({
      id: 'compare-active-file-with',
      label: 'Compare Active File With…',
      group: 'File',
      icon: GitCompareIcon,
      keywords: ['compare', 'diff', 'file', 'with', 'active'],
      visible: () => activeCompareFile() !== null,
      run: () => {
        const file = activeCompareFile()
        if (file) return compareFileWith(file)
      }
    }),
    appCommand({
      id: 'compare-active-file-with-clipboard',
      label: 'Compare Active File with Clipboard',
      group: 'File',
      icon: ClipboardPasteIcon,
      keywords: ['compare', 'diff', 'clipboard', 'paste', 'file', 'active'],
      visible: () => activeCompareFile() !== null,
      run: () => {
        const file = activeCompareFile()
        if (file) return compareWithClipboard(file)
      }
    }),
    appCommand({
      id: 'tasks.show',
      label: 'Show Tasks',
      group: 'Tasks',
      icon: PlayIcon,
      keywords: ['tasks', 'task', 'run', '!'],
      visible: activeFolderVisible,
      run: showTasks
    }),
    appCommand({
      id: 'tasks.rerun-last',
      label: 'Re-run Last Task',
      group: 'Tasks',
      icon: RefreshIcon,
      keywords: () => {
        const label = lastTaskLabel()
        return ['tasks', 'rerun', 'repeat', 'last', label ?? '']
      },
      visible: () => lastTaskLabel() !== null,
      subtitle: () => lastTaskLabel() ?? undefined,
      run: rerunLastFolderTask
    }),
    appCommand({
      id: 'toggle-sidebar',
      label: () => `${isSidebarCollapsed() ? 'Show' : 'Hide'} Sidebar`,
      group: 'View',
      icon: PanelLeftIcon,
      keywords: ['sidebar', 'panel', 'show', 'hide'],
      visible: activeFolderVisible,
      run: toggleSidebar
    }),
    appCommand({
      id: 'close-tab',
      label: 'Close Tab',
      group: 'View',
      icon: XIcon,
      keywords: ['close', 'tab', 'dismiss'],
      defaultKeybindings: platform.native ? ['Ctrl+W'] : [],
      visible: activeFolderVisible,
      run: closeActiveTab
    }),
    appCommand({
      id: 'reopen-closed-tab',
      label: platform.native ? 'Reopen Closed Tab or Window' : 'Reopen Closed Tab',
      group: 'View',
      icon: Undo02Icon,
      keywords: ['reopen', 'undo', 'restore', 'tab', 'window'],
      defaultKeybindings: platform.native ? ['Ctrl+Shift+T'] : [],
      visible: hasClosedItems,
      run: reopenClosed
    }),
    appCommand({
      id: 'toggle-indent-rainbow',
      label: () => `${isIndentRainbowEnabled() ? 'Disable' : 'Enable'} Indent Rainbow`,
      group: 'View',
      icon: PaintbrushIcon,
      keywords: ['indent', 'rainbow', 'color', 'whitespace', 'toggle'],
      run: toggleIndentRainbow
    }),
    appCommand({
      id: 'reload-view',
      label: 'Reload View',
      group: 'View',
      icon: RefreshCwIcon,
      keywords: ['reload', 'refresh', 'hard', 'browser', 'force'],
      defaultKeybindings: ['Ctrl+Shift+R'],
      terminalPolicy: 'skip-shell',
      run: reloadView
    }),
    appCommand({
      id: 'zoom-in',
      label: 'Zoom In',
      group: 'View',
      icon: ZoomInIcon,
      keywords: ['zoom', 'larger', 'bigger', 'magnify'],
      native: true,
      defaultKeybindings: ['Ctrl+=', 'Ctrl++'],
      terminalPolicy: 'skip-shell-keeps-modals',
      run: zoomIn
    }),
    appCommand({
      id: 'zoom-out',
      label: 'Zoom Out',
      group: 'View',
      icon: ZoomOutIcon,
      keywords: ['zoom', 'smaller', 'shrink'],
      native: true,
      defaultKeybindings: ['Ctrl+-'],
      terminalPolicy: 'skip-shell-keeps-modals',
      run: zoomOut
    }),
    appCommand({
      id: 'zoom-reset',
      label: 'Reset Zoom',
      group: 'View',
      icon: UndoIcon,
      keywords: ['zoom', 'reset', 'default', '100%'],
      native: true,
      defaultKeybindings: ['Ctrl+0'],
      terminalPolicy: 'skip-shell-keeps-modals',
      run: zoomReset
    }),
    ...getGitCommandDefinitions(),
    appCommand({
      id: 'open-notifications',
      label: () => (isNotificationCenterOpen() ? 'Hide Notifications' : 'Open Notifications'),
      group: 'Notifications',
      icon: BellIcon,
      keywords: ['notification', 'notifications', 'toast', 'alerts', 'open', 'show', 'hide', 'toggle'],
      run: () => setNotificationCenterOpen(!isNotificationCenterOpen())
    }),
    appCommand({
      id: 'dismiss-notifications',
      label: 'Dismiss Notifications',
      group: 'Notifications',
      icon: XIcon,
      keywords: ['notification', 'notifications', 'toast', 'alerts', 'dismiss', 'clear', 'remove'],
      visible: () => getNotifications().length > 0,
      run: clearAllNotifications
    })
  ].filter((definition) => !definition.native || platform.native !== null)
}

export function getAppShortcutCommands(): ShortcutCommandDefinition[] {
  return getAppCommandDefinitions().map((definition) => ({
    id: definition.id,
    label: resolve(definition.label),
    group: definition.group,
    keywords: resolve(definition.keywords),
    source: 'app',
    dangerous: definition.dangerous,
    defaultKeybindings: definition.defaultKeybindings ?? [],
    terminalPolicy: definition.terminalPolicy
  }))
}

export function getEditorShortcutCommands(): ShortcutCommandDefinition[] {
  return getTextEditorActions().map((action) => ({
    id: `editor:${action.id}`,
    label: action.label,
    group: 'Editor',
    keywords: action.id.split('.'),
    source: 'editor',
    defaultKeybindings: action.defaultKeybindings
  }))
}

function getVisibleAppPaletteCommands(): AppCommandDefinition[] {
  return getAppCommandDefinitions().filter(
    (definition) => definition.showInPalette !== false && (definition.visible?.() ?? true)
  )
}

function toPaletteCommand(definition: AppCommandDefinition): Command {
  return {
    id: definition.id,
    label: resolve(definition.label),
    subtitle: definition.subtitle?.(),
    icon: definition.icon,
    iconSrc: definition.iconSrc,
    keywords: resolve(definition.keywords),
    defaultKeybindings: definition.defaultKeybindings ?? [],
    onSelect: () => void definition.run()
  }
}

export function getAppCommandGroups(): CommandGroup[] {
  const groups = new Map<string, CommandGroup>()
  for (const definition of getVisibleAppPaletteCommands()) {
    const command = toPaletteCommand(definition)
    const existing = groups.get(definition.group)
    if (existing) existing.commands.push(command)
    else groups.set(definition.group, { heading: definition.group, commands: [command] })
  }
  return [...groups.values()]
}

export function getEditorCommandGroups(): CommandGroup[] {
  const commands = getTextEditorActions().map((action) => ({
    id: `editor:${action.id}`,
    label: action.label,
    keywords: action.id.split('.'),
    defaultKeybindings: action.defaultKeybindings,
    onSelect: action.run
  }))
  return commands.length ? [{ heading: 'Editor', commands }] : []
}
