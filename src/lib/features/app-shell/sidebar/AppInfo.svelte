<!--
  @component
  AppInfo — the Axome logo at the start of the sidebar header; a fastfetch-style runtime summary.
-->

<script lang="ts">
  import { Button } from '$lib/components/ui/button'
  import type { ToneStatus } from '$lib/components/ui/status-dot'
  import { backend } from '$lib/api/backend'
  import githubIconUrl from '$lib/assets/github.svg?url'
  import appIconUrl from '$lib/assets/axome.svg?url'
  import { getActiveChats, getActiveTerminals } from '$lib/features/active-work/state.svelte'
  import { notify } from '$lib/features/notifications/state.svelte'
  import { getErrorMessage } from '$lib/utils/client-error'
  import type { AppRuntimeInfo } from '$lib/types/backend'
  import { platform } from '$lib/platform'
  import MaskIcon from '$lib/icons/MaskIcon.svelte'
  import RailApplet, { type AppletSide } from './applets/RailApplet.svelte'

  const REPOSITORY_URL = 'https://github.com/tophc7/axome'
  const status: ToneStatus = { tone: 'idle', text: 'Agentic Development Environment' }

  let {
    open = $bindable(false),
    side,
    anchor = null
  }: { open?: boolean; side: AppletSide; anchor?: HTMLElement | null } = $props()
  type Sample = { info?: AppRuntimeInfo; cpuPercent?: number; error?: string }
  let app = $state<Sample>({})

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

  function sample(read: () => Promise<AppRuntimeInfo>, publish: (sample: Sample) => void) {
    let cancelled = false
    let timeout: number | undefined
    let previous: AppRuntimeInfo | undefined

    const refresh = async () => {
      try {
        const next = await read()
        if (cancelled) return
        let cpuPercent: number | undefined
        if (
          previous?.app_cpu_time_ticks != null &&
          previous.system_cpu_time_ticks != null &&
          next.app_cpu_time_ticks != null &&
          next.system_cpu_time_ticks != null
        ) {
          const appDelta = next.app_cpu_time_ticks - previous.app_cpu_time_ticks
          const systemDelta = next.system_cpu_time_ticks - previous.system_cpu_time_ticks
          if (appDelta >= 0 && systemDelta > 0) {
            cpuPercent = Math.min(100, (appDelta / systemDelta) * 100)
          }
        }
        previous = next
        publish({ info: next, cpuPercent })
      } catch (error) {
        if (!cancelled) publish({ error: getErrorMessage(error) })
      } finally {
        if (!cancelled) timeout = window.setTimeout(() => void refresh(), 1_500)
      }
    }

    void refresh()
    return () => {
      cancelled = true
      if (timeout !== undefined) window.clearTimeout(timeout)
    }
  }

  $effect(() => {
    if (open) return sample(backend.app.runtimeInfo, (next) => (app = next))
  })
</script>

{#snippet resources(data: Sample)}
  <div class="mt-3 mb-2 text-2xs tracking-widest text-subtle uppercase">Service Resources</div>
  {#if data.error}
    <p class="font-sans text-danger">{data.error}</p>
  {:else}
    <dl class="grid grid-cols-[5.5rem_1fr] gap-x-3 gap-y-1">
      <dt class="text-success">CPU</dt>
      <dd class="text-fg" title="Process tree as a share of total machine CPU capacity">
        {data.cpuPercent == null ? 'Sampling…' : formatCpuPercent(data.cpuPercent)}
      </dd>
      <dt class="text-success">Memory</dt>
      <dd class="text-fg">{formatBytes(data.info?.memory_bytes)}</dd>
      <dt class="text-success">Threads</dt>
      <dd class="text-fg">{data.info?.thread_count ?? 'Unavailable'}</dd>
      <dt class="text-success">Open FDs</dt>
      <dd class="text-fg">{data.info?.file_descriptor_count ?? 'Unavailable'}</dd>
    </dl>
  {/if}
{/snippet}

<RailApplet label={app.info?.name ?? 'Axome'} {status} {side} {anchor} bind:open>
  {#snippet icon()}
    <img src={appIconUrl} alt="" class="h-3.5 w-auto" />
  {/snippet}

  <div class="p-1 font-mono text-xs">
    <div class="mb-2 text-2xs tracking-widest text-subtle uppercase">App stats</div>
    <dl class="grid grid-cols-[5.5rem_1fr] gap-x-3 gap-y-1">
      <dt class="text-accent">Version</dt>
      <dd class="text-fg">v{app.info?.version ?? '…'}</dd>
      <dt class="text-accent">Chats</dt>
      <dd class="text-fg">{liveChatCount} live</dd>
      <dt class="text-accent">Terminals</dt>
      <dd class="text-fg">{liveTerminalCount} running</dd>
    </dl>

    {@render resources(app)}

    <div class="mt-3 flex h-1.5 overflow-hidden rounded-full" aria-hidden="true">
      <span class="flex-1 bg-danger"></span>
      <span class="flex-1 bg-warning"></span>
      <span class="flex-1 bg-success"></span>
      <span class="flex-1 bg-accent"></span>
      <span class="flex-1 bg-pink"></span>
      <span class="flex-1 bg-peach"></span>
    </div>
  </div>

  {#snippet actions()}
    <Button variant="ghost" size="xs" onclick={() => void openRepository()}>
      <MaskIcon src={githubIconUrl} width={14} />
      GitHub
    </Button>
  {/snippet}
</RailApplet>
