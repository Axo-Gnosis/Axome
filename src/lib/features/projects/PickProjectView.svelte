<!--
  @component
  PickProjectView — entry state when saved projects exist but none is focused.
-->
<script lang="ts">
  import { onMount } from 'svelte'
  import { SvelteMap } from 'svelte/reactivity'
  import { backend } from '$lib/api/backend'
  import StageView from '$lib/components/layout/StageView.svelte'
  import { BlurFade } from '$lib/components/ui/blur-fade'
  import { Button, IconButton } from '$lib/components/ui/button'
  import { Spinner } from '$lib/components/ui/progress'
  import { StatusDot, type StatusTone } from '$lib/components/ui/status-dot'
  import { InfoTooltip } from '$lib/components/ui/tooltip'
  import { getActiveWork } from '$lib/features/active-work/state.svelte'
  import { openBrowser } from '$lib/features/browser/state.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'
  import { getServers, watchServers } from '$lib/features/remotes/servers.svelte'
  import { buildLiveChatItem, buildLiveTerminalItem, type SessionItem } from '$lib/features/sessions/items'
  import SessionRow from '$lib/features/sessions/SessionRow.svelte'
  import { terminalItemKey } from '$lib/features/terminal/identity'
  import { getOpenChatForSession, getOpenItem } from '$lib/features/workbench/openItems.svelte'
  import { openFolder } from '$lib/features/workbench/state.svelte'
  import Icon from '$lib/icons/Icon.svelte'
  import appIconUrl from '$lib/assets/axome.svg?url'
  import type { GitBrief, SavedProject } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { timeAgo } from '$lib/utils/date'
  import { normalizeAbsolutePath, splitRemotePath } from '$lib/utils/paths'
  import { FolderOpenIcon, RefreshCwIcon } from '@hugeicons/core-free-icons'
  import { getProjectActivity, isActivityMapLoading, loadActivityMap, refreshActivityMap } from './activity.svelte'
  import { buildProjectCards } from './cards'
  import { projectName } from './paths'
  import ProjectCard from './ProjectCard.svelte'
  import { getSavedProjects } from './state.svelte'

  const MAX_BRIEF_REQUESTS = 4
  const COLLAPSED_PROJECTS = 9

  let nowMs = $state(Date.now())
  let savedProjects = $derived(getSavedProjects())
  let activeWork = $derived(getActiveWork())
  let scanning = $derived(isActivityMapLoading())

  const activeItems = $derived.by(() => {
    // Group before filtering so an idle chat can still establish its folder's tie order.
    const folders = Map.groupBy([...activeWork.chats, ...activeWork.terminals], ({ folderPath }) =>
      normalizeAbsolutePath(folderPath)
    )
    const items: SessionItem[] = []
    for (const [folderPath, work] of folders) {
      for (const entry of work) {
        let item: SessionItem
        if ('sessionId' in entry) {
          const retained = getOpenChatForSession(folderPath, entry.sessionId)
          item = buildLiveChatItem(entry, retained)
        } else {
          const retained = getOpenItem(terminalItemKey(folderPath, entry.runId))
          item = buildLiveTerminalItem(
            entry,
            retained?.kind === 'terminal' && retained.folderPath === folderPath ? retained : undefined
          )
        }
        if (item.isActive) items.push(item)
      }
    }
    return items.sort((a, b) => b.updatedMs - a.updatedMs)
  })

  let localProjects = $derived(
    buildProjectCards(savedProjects, getProjectActivity(), activeWork.chats, activeWork.terminals)
  )
  let showAllProjects = $state(false)
  let visibleProjects = $derived(showAllProjects ? localProjects : localProjects.slice(0, COLLAPSED_PROJECTS))

  let serverStates = $derived.by(() => {
    const map = new Map<string, StatusTone>()
    for (const server of getServers()) {
      map.set(server.name, server.state === 'connected' ? 'success' : 'idle')
    }
    return map
  })

  let remoteGroups = $derived.by(() => {
    const byServer = new Map<string, { project: SavedProject; displayPath: string }[]>()
    for (const project of savedProjects) {
      const remote = splitRemotePath(project.path)
      if (!remote) continue
      const list = byServer.get(remote.server) ?? []
      list.push({ project, displayPath: remote.path })
      byServer.set(remote.server, list)
    }
    return [...byServer.entries()].map(([server, projects]) => ({
      server,
      tone: serverStates.get(server) ?? ('idle' as StatusTone),
      projects: projects.sort((a, b) => b.project.addedAt - a.project.addedAt)
    }))
  })

  const briefs = new SvelteMap<string, GitBrief | null>()
  const requested = new Set<string>()
  const queue: string[] = []
  let inFlight = 0

  function drainQueue(): void {
    while (inFlight < MAX_BRIEF_REQUESTS) {
      const path = queue.shift()
      if (path === undefined) return
      inFlight++
      backend.git
        .getBrief(path)
        .then(
          (brief) => briefs.set(path, brief),
          () => briefs.set(path, null)
        )
        .finally(() => {
          inFlight--
          drainQueue()
        })
    }
  }

  $effect(() => {
    for (const { path } of localProjects) {
      if (requested.has(path)) continue
      requested.add(path)
      queue.push(path)
    }
    drainQueue()
  })

  onMount(() => {
    const stopServers = watchServers()
    void loadActivityMap()
    const timer = setInterval(() => (nowMs = Date.now()), 60_000)
    return () => {
      clearInterval(timer)
      stopServers()
      queue.length = 0
    }
  })

  async function rescan(): Promise<void> {
    try {
      await refreshActivityMap()
    } catch (error) {
      notify.error('Rescan activity failed', getErrorMessage(error))
    }
  }
</script>

<StageView>
  <div class="flex flex-col gap-8">
    <BlurFade delay={0.05} duration={0.5} offset={10}>
      <header class="flex items-center gap-3">
        <img src={appIconUrl} alt="" class="size-7.5 shrink-0" />
        <div class="min-w-0 flex-1">
          <h1 class="m-0 text-2xl font-medium text-bright">Axome</h1>
          <p class="m-0 text-base text-muted">Agentic Development Environment</p>
        </div>
        <Button size="sm" onclick={() => openBrowser()}>
          <Icon icon={FolderOpenIcon} size={14} />
          Open Folder
        </Button>
      </header>
    </BlurFade>

    {#if activeItems.length > 0}
      <BlurFade delay={0.12}>
        <section class="flex flex-col gap-2">
          <h2 class="m-0 text-xs tracking-widest text-muted uppercase">Running and Waiting</h2>
          <div class="divide-y divide-edge overflow-hidden rounded-lg border border-edge bg-surface">
            {#each activeItems as item (item.key)}
              <SessionRow {item} variant="active" projectLabel={projectName(item.target.folderPath)} {nowMs} />
            {/each}
          </div>
        </section>
      </BlurFade>
    {/if}

    {#if localProjects.length > 0}
      <BlurFade delay={0.18}>
        <section class="flex flex-col gap-3">
          <div class="flex items-center justify-between gap-2">
            <div class="flex items-center gap-2">
              <h2 class="m-0 text-xs tracking-widest text-muted uppercase">Projects</h2>
              <InfoTooltip ariaLabel="About project activity" contentClass="max-w-60">
                The heatmap shows seven days of cached axo chat activity. Rescan reloads that cache, not other coding
                agents' history.
              </InfoTooltip>
              <IconButton tooltip="Rescan agent history" onclick={rescan} disabled={scanning}>
                {#if scanning}
                  <Spinner size={11} />
                {:else}
                  <Icon icon={RefreshCwIcon} size={11} />
                {/if}
              </IconButton>
            </div>
            {#if localProjects.length > COLLAPSED_PROJECTS}
              <Button
                type="button"
                variant="text"
                size="xs"
                class="block shrink p-0 font-mono font-normal whitespace-normal transition-none"
                onclick={() => (showAllProjects = !showAllProjects)}
              >
                {showAllProjects ? 'Show Less' : `Show All ${localProjects.length}`}
              </Button>
            {/if}
          </div>
          <div class="grid grid-cols-2 gap-2.5 sm:grid-cols-3">
            {#each visibleProjects as project (project.path)}
              <ProjectCard {project} git={briefs.get(project.path)} onOpen={() => void openFolder(project.path)} />
            {/each}
          </div>
        </section>
      </BlurFade>
    {/if}

    {#each remoteGroups as group (group.server)}
      <BlurFade delay={0.22}>
        <section class="flex flex-col gap-2">
          <h2 class="m-0 text-xs tracking-widest text-muted uppercase">On {group.server}</h2>
          <div class="flex flex-col">
            {#each group.projects as { project, displayPath } (project.path)}
              <Button
                type="button"
                variant="ghost"
                size="xs"
                class="flex w-full shrink justify-start gap-2.5 rounded-sm py-2 text-left text-[length:inherit] font-normal whitespace-normal text-inherit transition-none hover:text-inherit"
                onclick={() => void openFolder(project.path)}
              >
                <StatusDot tone={group.tone} size="sm" />
                <span class="min-w-0 flex-1 truncate font-mono text-sm text-fg">{displayPath}</span>
                {#if project.addedAt > 0}
                  <span class="shrink-0 font-mono text-xs text-subtle">{timeAgo(project.addedAt)}</span>
                {/if}
              </Button>
            {/each}
          </div>
        </section>
      </BlurFade>
    {/each}
  </div>
</StageView>
