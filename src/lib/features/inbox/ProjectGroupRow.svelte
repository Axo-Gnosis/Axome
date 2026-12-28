<script lang="ts">
  import { onDestroy } from 'svelte'
  import { IconButton } from '$lib/components/ui/button'
  import * as ContextMenu from '$lib/components/ui/context-menu'
  import { SidebarRow } from '$lib/components/ui/sidebar-row'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import { displayLocation, isMachineConnected } from '$lib/features/machines/state.svelte'
  import { getActivePolarity } from '$lib/features/theme/state.svelte'
  import { getProjectBranch, setProjectCollapsed, toggleProjectCollapsed } from '$lib/features/projects/state.svelte'
  import { closeProjectGroup, dismissProjectGroup, pinProjectGroup } from '$lib/features/workbench/actions.svelte'
  import { openFolder } from '$lib/features/workbench/state.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import { copyToClipboard } from '$lib/utils/clipboard'
  import { cn } from '$lib/utils/cn'
  import { hostOf } from '$lib/utils/location'
  import { getPathColor } from '$lib/utils/pathColor'
  import {
    Add01Icon,
    CheckmarkCircle02Icon,
    CopyIcon,
    Folder01Icon,
    FolderOpenIcon,
    Message01Icon,
    PinIcon,
    PinOffIcon,
    Saturn01Icon,
    TerminalIcon,
    UnfoldLessIcon,
    UnfoldMoreIcon,
    XIcon
  } from '@hugeicons/core-free-icons'
  import type { ProjectGroup } from './projectGroups'

  let {
    project,
    collapsed,
    kbdFocused = false,
    onShowDone,
    onContextMenuOpenChange
  }: {
    project: ProjectGroup
    collapsed: boolean
    kbdFocused?: boolean
    onShowDone: (project: ProjectGroup) => void
    onContextMenuOpenChange: (open: boolean) => void
  } = $props()

  const pathColor = $derived(getPathColor(project.primaryFolderPath, getActivePolarity()))
  const current = $derived(project.focused && (collapsed || !project.chats.some((chat) => chat.selected)))
  const canCollapse = $derived(project.chats.length > 0)
  const leadingIcon = $derived(
    project.isSpace ? Saturn01Icon : !collapsed && project.chats.length > 0 ? FolderOpenIcon : Folder01Icon
  )
  const connectedPaths = $derived(project.folderPaths.filter((path) => isMachineConnected(hostOf(path))))
  const pin = $derived(project.pinned ? { label: 'Unpin', icon: PinOffIcon } : { label: 'Pin', icon: PinIcon })

  const chatCountClass = $derived(
    project.attentionTone === 'waiting'
      ? 'text-warning'
      : project.attentionTone === 'danger'
        ? 'text-danger'
        : project.attentionTone === 'bright'
          ? 'text-bright'
          : 'text-muted'
  )

  const tooltipLocations = $derived(
    project.folderPaths.map((folderPath) => ({
      folderPath,
      label: displayLocation(folderPath),
      branch: getProjectBranch(folderPath, project.focused && folderPath === project.primaryFolderPath),
      offline: !isMachineConnected(hostOf(folderPath))
    }))
  )

  const ariaLabel = $derived(
    [
      project.name,
      project.offline && 'Offline',
      collapsed && project.chats.length > 0 && `${project.chats.length} chats`,
      project.terminalCount > 0 &&
        (project.terminalState === 'failed'
          ? `${project.terminalCount} terminals (failed)`
          : `${project.terminalCount} terminals`)
    ]
      .filter(Boolean)
      .join(' · ')
  )

  function handleOpen() {
    if (project.offline) return
    if (collapsed && canCollapse) setProjectCollapsed(project.key, false)
    void openFolder(project.primaryFolderPath)
  }

  function handleMouseDown(event: MouseEvent) {
    if (event.button === 1 && canCollapse) event.preventDefault()
  }

  function handleAuxClick(event: MouseEvent) {
    if (event.button === 1 && canCollapse) {
      event.preventDefault()
      toggleProjectCollapsed(project.key)
    }
  }

  let rowEl = $state<HTMLElement | null>(null)
  let menuOpen = false
  function trackMenu(open: boolean) {
    if (menuOpen === open) return
    menuOpen = open
    onContextMenuOpenChange(open)
  }
  onDestroy(() => trackMenu(false))
</script>

{#snippet actions()}
  {#if canCollapse}
    <IconButton
      class="hover:bg-fg/10"
      tooltip={collapsed ? 'Expand' : 'Collapse'}
      onclick={() => toggleProjectCollapsed(project.key)}
    >
      <Icon icon={collapsed ? UnfoldMoreIcon : UnfoldLessIcon} size={12} />
    </IconButton>
  {/if}
  <IconButton
    class="hover:bg-fg/10"
    tooltip="New chat"
    disabled={project.offline}
    onclick={() => void openFolder(project.primaryFolderPath)}
  >
    <Icon icon={Add01Icon} size={12} />
  </IconButton>
{/snippet}

<ContextMenu.Root onOpenChange={trackMenu}>
  <ContextMenu.Trigger class="contents">
    <Tooltip.Root>
      <Tooltip.Trigger onclick={handleOpen}>
        {#snippet child({ props })}
          <SidebarRow
            bind:ref={rowEl}
            {...props}
            on="surface"
            divider={false}
            class={cn(
              'h-7 pe-2.5 group-hover/sidebar-row:pe-1 group-has-[:focus-visible]/sidebar-row:pe-1',
              current && 'sidebar-current hover:bg-transparent',
              kbdFocused && 'shadow-focus-ring'
            )}
            style="--path-color: {pathColor}"
            aria-label={ariaLabel}
            aria-expanded={canCollapse ? !collapsed : undefined}
            aria-current={current || undefined}
            data-nav-key={`project:${project.key}`}
            disabled={project.offline}
            onmousedown={handleMouseDown}
            onauxclick={handleAuxClick}
            actions={project.offline && !canCollapse ? undefined : actions}
          >
            <div class="flex min-w-0 flex-1 items-center gap-1.5">
              <Icon icon={leadingIcon} size={13} class="shrink-0" style="color: {pathColor}" />
              <span class="min-w-0 flex-1 truncate text-sm font-medium" style:color={pathColor}>
                {project.name}
              </span>
              {#if (collapsed && project.chats.length > 0) || project.terminalCount > 0}
                <span
                  class="flex shrink-0 items-center gap-2 font-mono text-2xs tabular-nums group-hover/sidebar-row:hidden group-has-[:focus-visible]/sidebar-row:hidden"
                >
                  {#if collapsed && project.chats.length > 0}
                    <span class={cn('inline-flex items-center gap-1', chatCountClass)}>
                      <Icon icon={Message01Icon} size={11} class="shrink-0" />
                      <span>{project.chats.length}</span>
                    </span>
                  {/if}
                  {#if project.terminalCount > 0}
                    <span
                      class={cn(
                        'inline-flex items-center gap-1',
                        project.terminalState === 'failed' ? 'text-danger' : 'text-accent'
                      )}
                    >
                      <Icon icon={TerminalIcon} size={11} class="shrink-0" />
                      <span>{project.terminalCount}</span>
                    </span>
                  {/if}
                </span>
              {/if}
            </div>
          </SidebarRow>
        {/snippet}
      </Tooltip.Trigger>
      <Tooltip.Content side="right" sideOffset={6} customAnchor={rowEl} class="flex w-72 flex-col gap-1 px-3 py-2">
        <p class="font-semibold" style:color={pathColor}>{project.name}</p>
        {#each tooltipLocations as loc (loc.folderPath)}
          <p class="font-mono text-xs break-all text-muted">
            {[loc.label, loc.offline ? 'Offline' : loc.branch].filter(Boolean).join(' · ')}
          </p>
        {/each}
        {#if project.chats.length || project.doneCount || project.terminalCount}
          <p class="text-xs text-subtle">
            {[
              project.chats.length && `${project.chats.length} ${project.chats.length === 1 ? 'chat' : 'chats'}`,
              project.doneCount && `${project.doneCount} done`,
              project.terminalCount &&
                `${project.terminalCount} ${project.terminalCount === 1 ? 'terminal' : 'terminals'}`
            ]
              .filter(Boolean)
              .join(' · ')}
          </p>
        {/if}
      </Tooltip.Content>
    </Tooltip.Root>
  </ContextMenu.Trigger>
  <ContextMenu.Content>
    {#if !project.isSpace}
      <ContextMenu.Item
        disabled={!connectedPaths.length}
        onSelect={() => void pinProjectGroup(connectedPaths, !project.pinned)}
      >
        <Icon icon={pin.icon} size={14} />
        {pin.label}
      </ContextMenu.Item>
    {/if}
    {#if project.section === 'recent'}
      <ContextMenu.Item disabled={!connectedPaths.length} onSelect={() => void dismissProjectGroup(connectedPaths)}>
        <Icon icon={XIcon} size={14} /> Remove from Recent
      </ContextMenu.Item>
    {/if}
    {#if project.hasOpenTabs}
      <ContextMenu.Item onSelect={() => void closeProjectGroup(project.folderPaths)}>
        <Icon icon={XIcon} size={14} /> Close Project
      </ContextMenu.Item>
    {/if}
    {#if canCollapse}
      <ContextMenu.Item onSelect={() => toggleProjectCollapsed(project.key)}>
        <Icon icon={collapsed ? UnfoldMoreIcon : UnfoldLessIcon} size={14} />
        {collapsed ? 'Expand' : 'Collapse'}
      </ContextMenu.Item>
    {/if}
    {#if !project.isSpace || project.hasOpenTabs || canCollapse}
      <ContextMenu.Separator />
    {/if}
    <ContextMenu.Item disabled={project.offline} onSelect={() => void openFolder(project.primaryFolderPath)}>
      <Icon icon={Add01Icon} size={14} /> New Chat Here
    </ContextMenu.Item>
    {#if project.doneCount > 0}
      <ContextMenu.Item onSelect={() => onShowDone(project)}>
        <Icon icon={CheckmarkCircle02Icon} size={14} /> Show Done Chats
        <ContextMenu.Shortcut>{project.doneCount}</ContextMenu.Shortcut>
      </ContextMenu.Item>
    {/if}
    <ContextMenu.Separator />
    <ContextMenu.Item onSelect={() => void copyToClipboard(project.path, 'Copy path failed')}>
      <Icon icon={CopyIcon} size={14} /> Copy Path
    </ContextMenu.Item>
  </ContextMenu.Content>
</ContextMenu.Root>
