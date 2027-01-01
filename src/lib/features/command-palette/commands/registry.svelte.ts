import type { IconData } from '$lib/icons/Icon.svelte'
import type { ChatContext } from '$lib/features/chat/keymap/commands'
import type { Command, CommandGroup } from './types'
import { getGitCommandDefinitions } from './git.svelte'
import { getTextEditorActions } from '$lib/features/editor/actions.svelte'
import { platform } from '$lib/platform'
import {
  clearAllNotifications,
  getNotifications,
  isNotificationCenterOpen,
  setNotificationCenterOpen
} from '$lib/features/notifications/state.svelte'
import { getShellListing } from '$lib/features/shells/state.svelte'
import {
  isLeftSidebarPinned,
  isMobileSidebarOpen,
  toggleLeftSidebarPinned,
  toggleMobileSidebar
} from '$lib/features/app-shell/leftSidebar.svelte'
import {
  getRightPanelView,
  isRightPanelOpen,
  openRightPanel,
  toggleRightPanelOpen
} from '$lib/features/app-shell/rightPanel.svelte'
import { isChatRightPanelView } from '$lib/features/app-shell/sidebar/panelViews'
import { isAnyModalOpen } from '$lib/utils/modalRegistry.svelte'
import { isMobile } from '$lib/utils/viewport.svelte'
import { zoomIn, zoomOut, zoomReset } from '$lib/features/app-shell/zoom/state.svelte'
import { openBrowser } from '$lib/features/browser/state.svelte'
import { getMachines, isMachineConnected, machineName } from '$lib/features/machines/state.svelte'
import { openMachines } from '$lib/features/machines/actions'
import { openSharingSettings } from '$lib/features/sharing/actions'
import { toggleCommandPalette } from '$lib/features/command-palette/state.svelte'
import {
  isIndentRainbowEnabled,
  toggleIndentRainbow
} from '$lib/features/editor/renderers/monaco/text/indentRainbow.svelte'
import { hostOf } from '$lib/utils/location'
import { openSettingsPage } from '$lib/features/settings/dialog/actions'
import {
  confirmServiceAction,
  newNoteInActiveFolder,
  newEmptyFile,
  newMarkdownFile,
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
  rerunLastFolderTask,
  revealActiveFolderInFileManager,
  showFiles,
  showTasks
} from '$lib/features/app-actions/actions.svelte'
import { getTasksReactive } from '$lib/features/tasks/state.svelte'
import { getLastTaskId } from '$lib/features/tasks/service.svelte'
import { getActiveChat } from '$lib/features/active-work/state.svelte'
import { moveChatFrom } from '$lib/features/workbench/destination'
import { chatActions } from '$lib/features/inbox/items'
import { getChatRow } from '$lib/features/inbox/state.svelte'
import { closeActiveRightTab, markChatDone } from '$lib/features/workbench/actions.svelte'
import { newChat } from '$lib/features/workbench/state.svelte'
import { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'
import { getSelectedItem } from '$lib/features/workbench/openItems.svelte'
import {
  getActiveRightTab,
  getEffectivePaneLayout,
  getRightTabs,
  toggleChatExpanded,
  toggleTabsExpanded
} from '$lib/features/workbench/rightPane.svelte'
import {
  activeCompareFile,
  compareFileWith,
  compareWithClipboard
} from '$lib/features/workbench/surfaces/diff/compare.svelte'
import { openNewBrowserTab } from '$lib/features/workbench/surfaces/browser/service.svelte'
import {
  BellIcon,
  BrainIcon,
  CheckIcon,
  ClipboardPasteIcon,
  CompassIcon,
  FilePlusCornerIcon,
  FolderOpenIcon,
  GitCompareIcon,
  Globe02Icon,
  MessagesSquareIcon,
  NoteIcon,
  PaintbrushIcon,
  PanelLeftIcon,
  PanelRightIcon,
  PlayIcon,
  RefreshCwIcon,
  UndoIcon,
  RefreshIcon,
  Search01Icon,
  Settings01Icon,
  Share08Icon,
  SquareArrowOutUpRightIcon,
  SquareChevronLeftIcon,
  SquareChevronRightIcon,
  TerminalIcon,
  ServerIcon,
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
  defaultKeybindings?: string[]
  dangerous?: boolean
  terminalPolicy?: TerminalPolicy
  showInPalette?: boolean
  native?: true
  visible?: () => boolean
  /** Checked at activation time; unlike visibility, this also gates keybindings. */
  canRun?: () => boolean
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

function folderVisible(): boolean {
  return getActiveFolderPath() !== null
}

function splitVisible(): boolean {
  return folderVisible() && getEffectivePaneLayout() !== 'chat'
}

function editorVisible(): boolean {
  return splitVisible() && getActiveRightTab()?.kind === 'text'
}

function canCompareActiveFile(): boolean {
  return editorVisible() && activeCompareFile() !== null
}

function selectedRightPanelAvailable(): boolean {
  return (
    !isChatRightPanelView(getRightPanelView()) ||
    (getSelectedItem() !== undefined && (isMobile() || getEffectivePaneLayout() !== 'tabs'))
  )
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

function folderCommand({
  when = folderVisible,
  ...definition
}: Omit<AppCommandDefinition, 'visible' | 'canRun'> & { when?: () => boolean }): AppCommandDefinition {
  return { ...definition, visible: when, canRun: when }
}

function chatCommand(id: string, label: string, icon: IconData, mode: 'done' | 'move'): AppCommandDefinition {
  function target() {
    const selected = getSelectedItem()
    if (!selected?.sessionId || selected.isChild) return null
    const { folderPath, sessionId } = selected
    const row = getChatRow(folderPath, sessionId)
    if (!row) return null
    const tone = getActiveChat(folderPath, sessionId)?.summary.tone ?? 'idle'
    const can = chatActions({ done: row.done, tone, offline: !isMachineConnected(hostOf(folderPath)) })
    return (mode === 'done' ? can.canFinish : can.canMove) ? row : null
  }
  const available = () => target() !== null
  return {
    id,
    label,
    icon,
    group: 'Sessions',
    keywords: ['chat', mode],
    visible: available,
    canRun: available,
    run: () => {
      const row = target()
      if (!row) return
      if (mode === 'done') return markChatDone(row.folderPath, row.sessionId)
      moveChatFrom(row)
    }
  }
}

export function canRunAppCommand(command: Pick<AppCommandDefinition, 'canRun'>): boolean {
  return command.canRun?.() ?? true
}

export function getAppCommandDefinitions(): AppCommandDefinition[] {
  const shellCommands = getShellListing(getActiveFolderPath()).presets.map(({ name }) =>
    folderCommand({
      id: `new-terminal:${name}`,
      label: `New Terminal · ${name}`,
      group: 'Sessions',
      icon: TerminalIcon,
      keywords: ['terminal', 'shell', name],
      run: () => newTerminalWithPreset(name)
    })
  )

  const machineCommands = getMachines().map(({ id, name }) =>
    appCommand({
      id: `browse-machine-${id}`,
      label: `Browse ${name}`,
      group: 'Places',
      icon: ServerIcon,
      keywords: ['browse', 'remote', 'server', name],
      run: () => openBrowser({ host: id })
    })
  )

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
    folderCommand({
      id: 'new-file',
      label: 'New File',
      group: 'File',
      icon: FilePlusCornerIcon,
      keywords: ['new', 'empty', 'untitled', 'file', 'create'],
      native: true,
      run: newEmptyFile
    }),
    folderCommand({
      id: 'new-markdown-file',
      label: 'New Markdown File',
      group: 'File',
      icon: FilePlusCornerIcon,
      keywords: ['new', 'markdown', 'md', 'note', 'file', 'create'],
      native: true,
      defaultKeybindings: ['Ctrl+N'],
      run: newMarkdownFile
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
    appCommand({
      id: 'browse-local',
      label: `Browse ${machineName(null)}`,
      group: 'Places',
      icon: CompassIcon,
      keywords: ['browse', 'local', 'folder', machineName(null)],
      run: () => openBrowser({ host: null })
    }),
    ...machineCommands,
    appCommand({
      id: 'machines',
      label: 'Machines…',
      group: 'Places',
      icon: ServerIcon,
      keywords: ['manage', 'pair', 'remote', 'server'],
      run: openMachines
    }),
    appCommand({
      id: 'shared-artifacts',
      label: 'Shared Artifacts',
      group: 'Places',
      icon: Share08Icon,
      keywords: ['share', 'artifacts', 'library', 'published', 'links', 'revoke', 'hosts', 'pair', 'settings'],
      run: openSharingSettings
    }),
    appCommand({
      id: 'restart-axome-service',
      label: 'Restart Axome Service',
      group: 'General',
      icon: RefreshCwIcon,
      keywords: ['restart', 'local', 'server'],
      native: true,
      dangerous: true,
      run: () => confirmServiceAction('restart')
    }),
    appCommand({
      id: 'stop-axome-service',
      label: 'Stop Axome Service',
      group: 'General',
      icon: ServerIcon,
      keywords: ['stop', 'local', 'server'],
      native: true,
      dangerous: true,
      run: () => confirmServiceAction('stop')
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
      // Keeps its Accounts-era ID: saved keybindings and unbound commands refer to it.
      id: 'accounts-settings',
      label: 'Providers Settings',
      group: 'General',
      icon: Settings01Icon,
      keywords: [
        'providers',
        'accounts',
        'subscriptions',
        'usage',
        'limits',
        'models',
        'block',
        'claude',
        'chatgpt',
        'codex',
        'login'
      ],
      run: () => openSettingsPage('providers')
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
    folderCommand({
      id: 'open-folder-settings',
      label: 'Open Folder Settings',
      group: 'General',
      icon: Settings01Icon,
      keywords: ['settings', 'preferences', 'jsonc', 'folder', 'axome'],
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
    folderCommand({
      id: 'reveal-in-file-manager',
      label: 'Reveal in File Manager',
      group: 'File',
      icon: SquareArrowOutUpRightIcon,
      keywords: ['open', 'folder', 'explorer', 'finder', 'nautilus', 'files'],
      native: true,
      when: () => {
        const folder = getActiveFolderPath()
        return folder !== null && !hostOf(folder)
      },
      run: revealActiveFolderInFileManager
    }),
    folderCommand({
      id: 'open-in-external-terminal',
      label: 'Open in External Terminal',
      group: 'File',
      icon: TerminalIcon,
      keywords: ['terminal', 'shell', 'external', 'launch', 'kitty', 'alacritty', 'wezterm', 'gnome', 'konsole'],
      native: true,
      run: openActiveFolderInExternalTerminal
    }),
    appCommand({
      id: 'new-chat',
      label: 'New Chat',
      group: 'Sessions',
      icon: MessagesSquareIcon,
      keywords: ['new', 'chat', 'axo', 'agent'],
      run: newChat
    }),
    chatCommand('mark-chat-done', 'Mark Chat Done', CheckIcon, 'done'),
    chatCommand('move-chat', 'Move Chat…', FolderOpenIcon, 'move'),
    folderCommand({
      id: 'new-note',
      label: 'New Note',
      group: 'Notes',
      icon: NoteIcon,
      keywords: ['note', 'jot', 'capture', 'remember'],
      defaultKeybindings: ['Ctrl+Alt+N'],
      terminalPolicy: 'skip-shell',
      run: newNoteInActiveFolder
    }),
    folderCommand({
      id: 'new-terminal',
      label: 'New Terminal',
      group: 'Sessions',
      icon: TerminalIcon,
      keywords: ['terminal', 'shell', 'console'],
      // Web: Ctrl+T/W/Shift+T belong to browser tab management.
      defaultKeybindings: platform.native ? ['Ctrl+T'] : [],
      run: newTerminalSession
    }),
    ...shellCommands,
    folderCommand({
      id: 'open-browser',
      label: 'Open Browser',
      group: 'Sessions',
      icon: Globe02Icon,
      keywords: ['browser', 'web', 'preview', 'localhost', 'html'],
      run: () => {
        const folder = getActiveFolderPath()
        if (folder) openNewBrowserTab(folder)
      }
    }),
    folderCommand({
      id: 'files.show',
      label: 'Go to File',
      group: 'File',
      icon: Search01Icon,
      keywords: ['files', 'file', 'search', 'open', 'goto', 'quick', '/'],
      defaultKeybindings: ['Ctrl+P'],
      terminalPolicy: 'skip-shell-keeps-modals',
      run: showFiles
    }),
    folderCommand({
      id: 'compare-active-file-with',
      label: 'Compare Active File With…',
      group: 'File',
      icon: GitCompareIcon,
      keywords: ['compare', 'diff', 'file', 'with', 'active'],
      when: canCompareActiveFile,
      run: () => {
        const file = activeCompareFile()
        if (file) return compareFileWith(file)
      }
    }),
    folderCommand({
      id: 'compare-active-file-with-clipboard',
      label: 'Compare Active File with Clipboard',
      group: 'File',
      icon: ClipboardPasteIcon,
      keywords: ['compare', 'diff', 'clipboard', 'paste', 'file', 'active'],
      when: canCompareActiveFile,
      run: () => {
        const file = activeCompareFile()
        if (file) return compareWithClipboard(file)
      }
    }),
    folderCommand({
      id: 'tasks.show',
      label: 'Show Tasks',
      group: 'Tasks',
      icon: PlayIcon,
      keywords: ['tasks', 'task', 'run', '!'],
      run: showTasks
    }),
    folderCommand({
      id: 'tasks.rerun-last',
      label: 'Re-run Last Task',
      group: 'Tasks',
      icon: RefreshIcon,
      keywords: () => {
        const label = lastTaskLabel()
        return ['tasks', 'rerun', 'repeat', 'last', label ?? '']
      },
      when: () => lastTaskLabel() !== null,
      subtitle: () => lastTaskLabel() ?? undefined,
      run: rerunLastFolderTask
    }),
    appCommand({
      id: 'toggle-sidebar',
      label: () =>
        isMobile()
          ? isMobileSidebarOpen()
            ? 'Close Sidebar'
            : 'Open Sidebar'
          : isLeftSidebarPinned()
            ? 'Float Sidebar'
            : 'Dock Sidebar',
      group: 'View',
      icon: PanelLeftIcon,
      keywords: ['sidebar', 'drawer', 'left', 'float', 'dock', 'pin', 'unpin'],
      defaultKeybindings: ['Ctrl+Alt+B'],
      terminalPolicy: 'skip-shell-keeps-modals',
      canRun: () => !isAnyModalOpen() || (isMobile() && isMobileSidebarOpen()),
      run: () => (isMobile() ? toggleMobileSidebar() : toggleLeftSidebarPinned())
    }),
    folderCommand({
      id: 'toggle-right-panel',
      label: () => `${isRightPanelOpen() && selectedRightPanelAvailable() ? 'Hide' : 'Show'} Right Panel`,
      group: 'View',
      icon: PanelRightIcon,
      keywords: ['sidebar', 'panel', 'files', 'git', 'notes', 'show', 'hide'],
      run: () => {
        if (selectedRightPanelAvailable()) toggleRightPanelOpen()
        else openRightPanel('files')
      }
    }),
    folderCommand({
      id: 'toggle-expand-chat',
      label: () => (getRightTabs().length > 0 && getEffectivePaneLayout() === 'chat' ? 'Show Tabs' : 'Expand Chat'),
      group: 'View',
      icon: SquareChevronRightIcon,
      keywords: ['expand', 'chat', 'tabs', 'split', 'pane', 'maximize', 'toggle', 'hide', 'show'],
      defaultKeybindings: ['Ctrl+Alt+['],
      terminalPolicy: 'skip-shell',
      when: () => folderVisible() && getRightTabs().length > 0,
      run: () => toggleChatExpanded()
    }),
    folderCommand({
      id: 'toggle-expand-tabs',
      label: () => (getEffectivePaneLayout() === 'tabs' ? 'Show Chat' : 'Expand Tabs'),
      group: 'View',
      icon: SquareChevronLeftIcon,
      keywords: ['expand', 'tabs', 'chat', 'split', 'pane', 'maximize', 'toggle', 'hide', 'show'],
      defaultKeybindings: ['Ctrl+Alt+]'],
      terminalPolicy: 'skip-shell',
      when: () => folderVisible() && getRightTabs().length > 0,
      run: () => toggleTabsExpanded()
    }),
    folderCommand({
      id: 'close-tab',
      label: 'Close Tab',
      group: 'View',
      icon: XIcon,
      keywords: ['close', 'tab', 'dismiss'],
      defaultKeybindings: platform.native ? ['Ctrl+W'] : [],
      terminalPolicy: 'skip-shell-keeps-modals',
      when: () => splitVisible() && getActiveRightTab() !== null,
      run: closeActiveRightTab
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
    keywords: resolve(definition.keywords),
    defaultKeybindings: definition.defaultKeybindings ?? [],
    onSelect: () => {
      if (canRunAppCommand(definition)) void definition.run()
    }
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
  if (!editorVisible()) return []
  const commands = getTextEditorActions().map((action) => ({
    id: `editor:${action.id}`,
    label: action.label,
    keywords: action.id.split('.'),
    defaultKeybindings: action.defaultKeybindings,
    onSelect: () => {
      if (editorVisible() && getTextEditorActions().includes(action)) action.run()
    }
  }))
  return commands.length ? [{ heading: 'Editor', commands }] : []
}
