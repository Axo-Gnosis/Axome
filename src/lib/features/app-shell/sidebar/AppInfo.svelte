<!--
  @component
  AppInfo — the Axome mark in the title bar's corner; opens a fastfetch-style runtime summary.
-->

<script lang="ts">
  import * as Popover from '$lib/components/ui/popover'
  import { IconButton, iconButtonVariants } from '$lib/components/ui/button'
  import { backend } from '$lib/api/backend'
  import githubIconUrl from '$lib/assets/github.svg?url'
  import appIconUrl from '$lib/assets/axome.svg?url'
  import { getActiveChats, getActiveTerminals } from '$lib/features/active-work/state.svelte'
  import { getSavedProjects } from '$lib/features/projects/state.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'
  import { getErrorMessage } from '$lib/utils/client-error'
  import type { AppRuntimeInfo } from '$lib/types/backend'
  import { platform } from '$lib/platform'
  import MaskIcon from '$lib/icons/MaskIcon.svelte'

  const REPOSITORY_URL = 'https://github.com/tophc7/axome'

  let { open = $bindable(false) }: { open?: boolean } = $props()
  let info = $state<AppRuntimeInfo | null>(null)
  let cpuPercent = $state<number | null>(null)
  let loadError = $state<string | null>(null)

  let projectCount = $derived(getSavedProjects().length)
  let liveChatCount = $derived(getActiveChats().length)
  let liveTerminalCount = $derived(getActiveTerminals().length)

  function formatBytes(bytes: number | null | undefined): string {
    if (bytes == null) return 'Unavailable'
    const mebibytes = bytes / (1024 * 1024)
    return `${mebibytes.toFixed(mebibytes >= 100 ? 0 : 1)} MiB`
  }

  function formatCpuPercent(percent: number): string {
    return `${percent.toFixed(percent < 1 ? 2 : 1)}% total`
  }

  async function openRepository(): Promise<void> {
    try {
      await platform.links.openExternal(REPOSITORY_URL)
      open = false
    } catch (error) {
      notify.error('Open GitHub failed', getErrorMessage(error))
    }
  }

  $effect(() => {
    if (!open) return

    let cancelled = false
    let timeout: number | undefined
    let previousAppCpuTime: number | null = null
    let previousSystemCpuTime: number | null = null
    cpuPercent = null

    const refresh = async () => {
      try {
        const next = await backend.app.runtimeInfo()
        if (cancelled) return
        if (
          previousAppCpuTime != null &&
          previousSystemCpuTime != null &&
          next.app_cpu_time_ticks != null &&
          next.system_cpu_time_ticks != null
        ) {
          const appDelta = next.app_cpu_time_ticks - previousAppCpuTime
          const systemDelta = next.system_cpu_time_ticks - previousSystemCpuTime
          if (appDelta >= 0 && systemDelta > 0) {
            cpuPercent = Math.min(100, (appDelta / systemDelta) * 100)
          }
        }
        previousAppCpuTime = next.app_cpu_time_ticks
        previousSystemCpuTime = next.system_cpu_time_ticks
        info = next
        loadError = null
      } catch (error) {
        if (!cancelled) loadError = getErrorMessage(error)
      } finally {
        if (!cancelled) timeout = window.setTimeout(() => void refresh(), 1_500)
      }
    }

    void refresh()
    return () => {
      cancelled = true
      if (timeout !== undefined) window.clearTimeout(timeout)
    }
  })
</script>

<Popover.Root bind:open>
  <Popover.Trigger aria-label="App information" class={iconButtonVariants({ size: 'md', active: open })}>
    <img src={appIconUrl} alt="" class="size-4.5" />
  </Popover.Trigger>

  <Popover.Content class="w-80 overflow-hidden p-0" align="start" sideOffset={8}>
    <div class="flex items-center gap-3 border-b border-edge bg-surface/60 p-3">
      <div class="flex size-10 shrink-0 items-center justify-center rounded-xl border border-edge bg-ground">
        <img src={appIconUrl} alt="" class="size-8" />
      </div>
      <div class="min-w-0 flex-1">
        <div class="flex items-baseline gap-2">
          <span class="truncate text-md font-semibold text-bright">{info?.name ?? 'Axome'}</span>
          <span class="font-mono text-xs text-subtle">v{info?.version ?? '…'}</span>
        </div>
        <div class="text-xs text-muted">Agentic Development Environment</div>
      </div>
      <IconButton ariaLabel="Open Axome on GitHub" size="md" class="shrink-0" onclick={() => void openRepository()}>
        <MaskIcon src={githubIconUrl} width={20} />
      </IconButton>
    </div>

    <div class="p-3 font-mono text-xs">
      <div class="mb-2 text-2xs tracking-widest text-subtle uppercase">App stats</div>
      <dl class="grid grid-cols-[5.5rem_1fr] gap-x-3 gap-y-1">
        <dt class="text-accent">Projects</dt>
        <dd class="text-fg">{projectCount}</dd>
        <dt class="text-accent">Chats</dt>
        <dd class="text-fg">{liveChatCount} live</dd>
        <dt class="text-accent">Terminals</dt>
        <dd class="text-fg">{liveTerminalCount} running</dd>
      </dl>

      <div class="mt-3 mb-2 text-2xs tracking-widest text-subtle uppercase">Resources</div>
      <dl class="grid grid-cols-[5.5rem_1fr] gap-x-3 gap-y-1">
        <dt class="text-success">CPU</dt>
        <dd class="text-fg" title="Axome process tree as a share of total machine CPU capacity">
          {cpuPercent == null ? 'Sampling…' : formatCpuPercent(cpuPercent)}
        </dd>
        <dt class="text-success">Memory</dt>
        <dd class="text-fg">{formatBytes(info?.memory_bytes)}</dd>
        <dt class="text-success">Threads</dt>
        <dd class="text-fg">{info?.thread_count ?? 'Unavailable'}</dd>
        <dt class="text-success">Open FDs</dt>
        <dd class="text-fg">{info?.file_descriptor_count ?? 'Unavailable'}</dd>
      </dl>

      {#if loadError}
        <div class="mt-3 rounded-md border border-danger-border bg-danger-bg px-2 py-1.5 font-sans text-xs text-danger">
          {loadError}
        </div>
      {/if}

      <div class="mt-3 flex h-1.5 overflow-hidden rounded-full" aria-hidden="true">
        <span class="flex-1 bg-danger"></span>
        <span class="flex-1 bg-warning"></span>
        <span class="flex-1 bg-success"></span>
        <span class="flex-1 bg-accent"></span>
        <span class="flex-1 bg-pink"></span>
        <span class="flex-1 bg-peach"></span>
      </div>
    </div>
  </Popover.Content>
</Popover.Root>
