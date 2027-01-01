<!--
  @component
  SettingsDialog — settings in a WindowDialog over the app.

  Grouped sidebar on the left: page entries, and the open page's sections
  (tracked by SettingsSection, highlighted as they scroll past) when the page
  is long enough to scroll. Right: a title bar with Close, then the page as a
  centred column. Esc, a backdrop click or Close dismiss it.

  @param open - whether settings are shown
  @param onClose - dismiss settings
-->

<script lang="ts">
  import { getSettingsPages, loadIntegrationCatalog } from '$lib/features/integrations/catalog.svelte'
  import FileIcon from '$lib/icons/FileIcon.svelte'
  import { Button, IconButton } from '$lib/components/ui/button'
  import { WindowDialog } from '$lib/components/ui/dialog'
  import { ScrollArea } from '$lib/components/ui/scroll-area'
  import { Spinner } from '$lib/components/ui/progress'
  import * as Tooltip from '$lib/components/ui/tooltip'
  import {
    AppWindowIcon,
    ArrowLeft02Icon,
    BrainIcon,
    Cancel01Icon,
    CloudIcon,
    CommandLineIcon,
    KeyboardIcon,
    PackageIcon,
    PaintBoardIcon,
    SaveIcon,
    ServerStack01Icon,
    Share08Icon,
    ShieldKeyIcon,
    SlidersHorizontalIcon,
    SparklesIcon,
    Settings01Icon,
    Wrench01Icon
  } from '@hugeicons/core-free-icons'
  import Icon, { type IconData } from '$lib/icons/Icon.svelte'
  import { loadSettings } from '$lib/features/settings/state/settings.svelte'
  import { machineName } from '$lib/features/machines/state.svelte'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { hostOf, hostRootKey } from '$lib/utils/location'
  import { cn } from '$lib/utils/cn'
  import { registerBackHandler } from '$lib/utils/backNavigation.svelte'
  import { isMobile } from '$lib/utils/viewport.svelte'
  import { platform } from '$lib/platform'
  import { onMount, untrack, type Component } from 'svelte'

  import AppearanceView from '$lib/features/settings/views/AppearanceView.svelte'
  import KeyboardShortcutsView from '$lib/features/settings/views/KeyboardShortcutsView.svelte'
  import LanguageSettingsView from '$lib/features/settings/views/LanguageSettingsView.svelte'
  import NixView from '$lib/features/settings/views/NixView.svelte'
  import ShellView from '$lib/features/settings/views/ShellView.svelte'
  import WindowView from '$lib/features/settings/views/WindowView.svelte'
  import MachinesView from '$lib/features/settings/views/MachinesView.svelte'
  import SharingView from '$lib/features/settings/views/SharingView.svelte'
  import ProvidersView from '$lib/features/settings/views/ProvidersView.svelte'
  import RolesView from '$lib/features/settings/views/RolesView.svelte'
  import BehaviorView from '$lib/features/settings/views/BehaviorView.svelte'
  import ToolsView from '$lib/features/settings/views/ToolsView.svelte'
  import ExtensionsView from '$lib/features/settings/views/ExtensionsView.svelte'
  import MemoryView from '$lib/features/settings/views/MemoryView.svelte'
  import PredictView from '$lib/features/settings/views/PredictView.svelte'
  import ProjectAccessView from '$lib/features/settings/views/ProjectAccessView.svelte'
  import { getActiveFolderPath } from '$lib/features/workbench/focus.svelte'
  import { getSaveStatus } from '../views/autoSaver.svelte'
  import {
    closeArtifactDetail,
    closeExtensionDetail,
    closeProviderDetail,
    getArtifactDetail,
    getExtensionContextFolder,
    getExtensionDetail,
    getPageSections,
    getProviderDetail,
    getSettingsLoadFolder,
    getSettingsMobileView,
    getSettingsOpenRevision,
    getSettingsPage,
    isExtensionProjectScroll,
    setSettingsMobileView,
    setSettingsPage
  } from './state.svelte'

  let { open, onClose }: { open: boolean; onClose: () => void } = $props()

  // NAV //

  type NavIcon = { kind: 'icon'; icon: IconData } | { kind: 'file'; filename: string }
  type NavItem = {
    id: string
    label: string
    description: string
    icon: NavIcon
    native?: true
    host?: true
    view: Component<any>
    props?: Record<string, unknown>
  }
  type NavGroup = { title: string; items: NavItem[] }

  const AXO_NOTE = 'Changes apply to chats started or reopened afterwards.'
  const icon = (data: IconData): NavIcon => ({ kind: 'icon', icon: data })

  const STATIC_GROUPS: NavGroup[] = [
    {
      title: 'App',
      items: [
        {
          id: 'appearance',
          view: AppearanceView,
          label: 'Appearance',
          description: 'Theme, fonts and zoom.',
          icon: icon(PaintBoardIcon)
        },
        {
          id: 'window',
          view: WindowView,
          label: 'Window',
          description: 'System title bar and window controls.',
          icon: icon(AppWindowIcon),
          native: true
        },
        {
          id: 'keyboard-shortcuts',
          view: KeyboardShortcutsView,
          label: 'Keyboard Shortcuts',
          description: 'Rebind any command.',
          icon: icon(KeyboardIcon)
        },
        {
          id: 'machines',
          view: MachinesView,
          label: 'Machines',
          description: 'This computer, the machines it connects to and its paired devices.',
          icon: icon(ServerStack01Icon)
        },
        {
          id: 'sharing',
          view: SharingView,
          label: 'Sharing',
          description: 'Shared artifacts, share hosts and default publish rules.',
          icon: icon(Share08Icon)
        }
      ]
    },
    {
      title: 'Agent',
      items: [
        {
          id: 'providers',
          view: ProvidersView,
          host: true,
          label: 'Providers',
          description:
            'Accounts, API keys and custom model providers, which of their models are shown, and account usage. Open chats pick up changes right away.',
          icon: icon(CloudIcon)
        },
        {
          id: 'roles',
          view: RolesView,
          host: true,
          label: 'Roles',
          description: `The default model and the models behind each role. ${AXO_NOTE}`,
          icon: icon(SparklesIcon)
        },
        {
          id: 'behavior',
          view: BehaviorView,
          host: true,
          label: 'Behavior',
          description: `Message queues, context files, keywords, compaction and retries. ${AXO_NOTE}`,
          icon: icon(SlidersHorizontalIcon)
        },
        {
          id: 'tools',
          view: ToolsView,
          host: true,
          label: 'Tools',
          description: `Bash, subagents, web search and docs cache. ${AXO_NOTE}`,
          icon: icon(Wrench01Icon)
        },
        {
          id: 'extensions',
          view: ExtensionsView,
          host: true,
          label: 'Extensions',
          description:
            'Packages that add tools, commands and model providers to chats. They run as your account on {host}. Changes also update open root chats.',
          icon: icon(PackageIcon)
        },
        {
          id: 'memory',
          view: MemoryView,
          host: true,
          label: 'Memory',
          description: 'Long-term notes the agent keeps across sessions. Off by default.',
          icon: icon(BrainIcon)
        },
        {
          id: 'predictive-text',
          view: PredictView,
          label: 'Predictive Text',
          description: 'Inline ghost-text completions learned locally on this device.',
          icon: icon(SparklesIcon)
        },
        {
          id: 'project-access',
          view: ProjectAccessView,
          host: true,
          label: 'Project Access',
          description: `What agents load and may touch in opened projects. ${AXO_NOTE}`,
          icon: icon(ShieldKeyIcon)
        }
      ]
    },
    {
      title: 'Workspace',
      items: [
        {
          id: 'shell',
          view: ShellView,
          host: true,
          label: 'Shell',
          description: 'Terminal shell and presets.',
          icon: icon(CommandLineIcon)
        }
      ]
    }
  ]

  const loadFolder = $derived(getSettingsLoadFolder(getActiveFolderPath()))
  const host = $derived(hostOf(loadFolder))
  const hostRoot = $derived(hostRootKey(loadFolder))
  const hostLabel = $derived(host ? machineName(host) : machineName(null).toLowerCase())
  let languagePages = $derived(getSettingsPages(hostRoot))
  let groups = $derived<NavGroup[]>([
    ...STATIC_GROUPS.map((group) => ({
      ...group,
      items: group.items.filter((item) => !item.native || platform.native !== null)
    })),
    {
      title: 'Languages',
      items: languagePages.map((definition) => ({
        id: definition.id,
        host: true,
        view: definition.kind === 'nix' ? NixView : LanguageSettingsView,
        props: { definition },
        label: definition.label,
        description: `Formatting and language servers for ${definition.label}.`,
        icon: { kind: 'file', filename: definition.icon_filename }
      }))
    }
  ])
  let items = $derived(groups.flatMap((group) => group.items))

  let activeItem = $derived(items.find((item) => item.id === getSettingsPage()) ?? items[0])

  const remoteSettingsHost = $derived(activeItem.host ? host : null)
  const extensionDetail = $derived(activeItem.id === 'extensions' ? getExtensionDetail() : null)
  const providerDetail = $derived(activeItem.id === 'providers' ? getProviderDetail() : null)
  const artifactDetail = $derived(activeItem.id === 'sharing' ? getArtifactDetail() : null)
  // The open page's detail view; the page label leads its breadcrumb and Back returns to the page.
  const detailBreadcrumb = $derived(
    extensionDetail
      ? { title: extensionDetail.id, onBack: closeExtensionDetail }
      : providerDetail
        ? { title: providerDetail.label, onBack: closeProviderDetail }
        : artifactDetail
          ? { title: artifactDetail.title, onBack: closeArtifactDetail }
          : null
  )
  const extensionFolder = $derived(getExtensionContextFolder())

  // SECTIONS //

  let viewport = $state<HTMLElement | null>(null)
  let sections = $derived(getPageSections())
  let currentSection = $state<string | null>(null)
  // A clicked sub-entry stays current while its smooth scroll runs, even when
  // the page bottoms out before that section reaches the top.
  let pinnedUntil = 0
  let content = $state<HTMLElement | null>(null)
  // Sub-entries only help when there is something to scroll to.
  let overflowing = $state(false)

  // Scroll-spy: the last section whose top has passed the viewport's top
  // edge, or the last one once the page is scrolled to the bottom.
  function spy() {
    if (!viewport || sections.length === 0 || performance.now() < pinnedUntil) return
    const edge = viewport.getBoundingClientRect().top + 48
    let current = sections[0].id
    for (const section of sections) {
      if (section.element.getBoundingClientRect().top <= edge) current = section.id
    }
    if (overflowing && viewport.scrollTop + viewport.clientHeight >= viewport.scrollHeight - 2) {
      current = sections.at(-1)!.id
    }
    currentSection = current
  }

  $effect(() => {
    const element = viewport
    if (!element || !content) return
    const measure = () => {
      overflowing = element.scrollHeight > element.clientHeight + 1
      spy()
    }
    const observer = new ResizeObserver(measure)
    observer.observe(element)
    observer.observe(content)
    element.addEventListener('scroll', spy, { passive: true })
    return () => {
      observer.disconnect()
      element.removeEventListener('scroll', spy)
    }
  })

  $effect(() => {
    void sections
    spy()
  })

  const mobile = $derived(isMobile())
  const mobileView = $derived(getSettingsMobileView())

  $effect(() =>
    registerBackHandler({
      priority: 'subview',
      isActive: () => open && mobile && mobileView === 'detail',
      onBack: () => {
        if (detailBreadcrumb) detailBreadcrumb.onBack()
        else setSettingsMobileView('index')
      }
    })
  )

  function openPage(id: string) {
    if (id === activeItem.id && detailBreadcrumb) {
      detailBreadcrumb.onBack()
      setSettingsMobileView('detail')
      return
    }
    setSettingsPage(id)
    viewport?.scrollTo({ top: 0 })
  }

  function jumpTo(id: string) {
    const section = sections.find((entry) => entry.id === id)
    if (!section) return
    currentSection = id
    pinnedUntil = performance.now() + 800
    section.element.scrollIntoView({ behavior: 'smooth', block: 'start' })
  }

  // SAVE STATUS //

  let saveStatus = $derived(getSaveStatus())
  let saveTooltip = $derived(
    saveStatus === 'saving'
      ? 'Saving changes…'
      : saveStatus === 'saved'
        ? 'All changes saved'
        : 'Changes autosave 400ms after you stop typing.'
  )

  // SETTINGS LOAD //

  let load = $state<{ folder: string | null; error: string | null } | null>(null)
  let attempt = $state(0)
  $effect(() => {
    if (!open) return
    const folder = hostRoot
    void attempt
    void getSettingsOpenRevision()
    let active = true
    load = null
    void untrack(() => loadSettings(folder)).then(
      () => {
        if (active) load = { folder, error: null }
      },
      (error: unknown) => {
        if (active) load = { folder, error: getErrorMessage(error) }
      }
    )
    void untrack(() => loadIntegrationCatalog(folder)).catch(() => {})
    return () => {
      active = false
      load = null
    }
  })

  // Opening or leaving a detail starts at the top, except returning from a project extension,
  // where ExtensionsView scrolls to the project list itself.
  $effect(() => {
    void extensionDetail?.id
    void providerDetail?.id
    void artifactDetail?.id
    untrack(() => {
      if (extensionDetail || !isExtensionProjectScroll()) viewport?.scrollTo({ top: 0 })
    })
  })

  // VERSION //

  let version = $state<string | null>(null)

  onMount(() => {
    void platform.app
      .version()
      .then((v) => (version = v.split('+')[1] ?? (v === '0.0.0' ? 'dev' : v)))
      .catch(() => {})
  })
</script>

<WindowDialog
  {open}
  onOpenChange={(next) => {
    if (!next) onClose()
  }}
  label="Settings"
  onModalClose={onClose}
>
  <aside
    class={cn(
      'flex shrink-0 flex-col border-r border-edge bg-surface',
      mobile ? (mobileView === 'index' ? 'w-full border-r-0 pb-[env(safe-area-inset-bottom)]' : 'hidden') : 'w-60'
    )}
  >
    <header
      class="flex h-12 shrink-0 items-center justify-between gap-2 border-b border-edge px-4 text-md font-semibold text-bright"
    >
      <div class="flex items-center gap-2">
        <Icon icon={Settings01Icon} size={14} class="text-accent" />
        Settings
      </div>
      {#if mobile}
        <IconButton tooltip="Close" onclick={onClose}><Icon icon={Cancel01Icon} size={14} /></IconButton>
      {/if}
    </header>
    <nav class="flex min-h-0 flex-1 flex-col gap-0.5 overflow-y-auto px-2 pb-3" aria-label="Settings pages">
      {#each groups as group (group.title)}
        {#if group.items.length}
          <div
            class="mt-3 border-edge px-2 pt-3 pb-1 text-xs font-medium tracking-wide text-subtle uppercase not-first:border-t"
          >
            {group.title}
          </div>
          {#each group.items as item (item.id)}
            {@const selected = item.id === activeItem.id}
            <button
              type="button"
              aria-current={selected ? 'page' : undefined}
              class="flex w-full cursor-pointer items-center gap-2.5 rounded-md px-2 py-1.5 text-left text-base max-md:py-2.5 {selected &&
              !mobile
                ? 'bg-accent-bg text-bright [&_svg]:text-accent'
                : 'text-muted hover:bg-raised hover:text-fg'}"
              onclick={() => openPage(item.id)}
            >
              {#if item.icon.kind === 'icon'}
                <Icon icon={item.icon.icon} size={14} class="shrink-0" />
              {:else}
                <FileIcon filename={item.icon.filename} size={14} />
              {/if}
              <span class="truncate">{item.label}</span>
            </button>
            {#if !mobile && selected && overflowing && sections.length > 1}
              <ul class="my-1 ml-4 border-l border-edge">
                {#each sections as section (section.id)}
                  {@const current = section.id === currentSection}
                  <li>
                    <button
                      type="button"
                      class="-ml-px w-full cursor-pointer border-l py-1 pr-2 pl-3 text-left text-sm
                             {current ? 'border-accent text-bright' : 'border-transparent text-muted hover:text-fg'}"
                      onclick={() => jumpTo(section.id)}>{section.title}</button
                    >
                  </li>
                {/each}
              </ul>
            {/if}
          {/each}
        {/if}
      {/each}
    </nav>

    <footer class="flex h-10 shrink-0 items-center justify-between border-t border-edge px-4">
      <span class="font-mono text-xs text-subtle"
        >{#if version}Axome {version}{/if}</span
      >
      <Tooltip.Root>
        <Tooltip.Trigger class="flex items-center rounded-md px-1.5 py-0.5" aria-label={saveTooltip}>
          {#if saveStatus === 'saving'}
            <Spinner size={12} class="text-muted" />
          {:else}
            <Icon icon={SaveIcon} size={12} class={saveStatus === 'saved' ? 'text-success' : 'text-subtle'} />
          {/if}
        </Tooltip.Trigger>
        <Tooltip.Content side="top">{saveTooltip}</Tooltip.Content>
      </Tooltip.Root>
    </footer>
  </aside>

  <main class={cn('flex min-w-0 flex-1 flex-col', mobile && mobileView === 'index' && 'hidden')}>
    <header class="flex h-12 shrink-0 items-center justify-between gap-2 border-b border-edge px-5 max-md:px-3">
      <div class="flex min-w-0 items-center gap-1.5">
        {#if mobile}
          <IconButton
            size="md"
            tooltip="Back to Settings"
            onclick={() => {
              if (detailBreadcrumb) detailBreadcrumb.onBack()
              else setSettingsMobileView('index')
            }}
          >
            <Icon icon={ArrowLeft02Icon} size={16} />
          </IconButton>
        {/if}
        {#if detailBreadcrumb}
          <nav aria-label="Breadcrumb" class="flex min-w-0 items-center gap-2 text-md font-semibold">
            <Button
              type="button"
              variant="text"
              class="rounded-sm p-0 text-md font-semibold"
              onclick={detailBreadcrumb.onBack}>{activeItem.label}</Button
            >
            <span aria-hidden="true" class="shrink-0 font-normal text-subtle">/</span>
            <h1 class="truncate text-bright">{detailBreadcrumb.title}</h1>
          </nav>
        {:else}
          <h1 class="truncate text-md font-semibold text-bright">{activeItem.label}</h1>
        {/if}
      </div>
      <IconButton tooltip="Close" onclick={onClose}><Icon icon={Cancel01Icon} size={14} /></IconButton>
    </header>

    <ScrollArea class="min-h-0 flex-1" bind:viewportRef={viewport}>
      <div
        bind:this={content}
        class="mx-auto flex w-full max-w-4xl flex-col px-10 py-10 max-md:px-4 max-md:py-5 max-md:pb-[calc(1.25rem+env(safe-area-inset-bottom))]"
      >
        {#if !detailBreadcrumb || remoteSettingsHost}
          <div class="mb-8 flex flex-col gap-1.5 border-b border-edge pb-6">
            {#if !detailBreadcrumb}
              <p class="text-base text-muted">{activeItem.description.replace('{host}', hostLabel)}</p>
            {/if}
            {#if remoteSettingsHost}
              <p class="text-xs text-subtle">
                These settings live on <span class="font-mono text-fg">{machineName(remoteSettingsHost)}</span>
              </p>
            {/if}
          </div>
        {/if}

        <!-- Own container so the view's first section is a first child (no top hairline). -->
        <div class="flex flex-col">
          {#if open}
            {#if activeItem.host && (load === null || load.folder !== hostRoot)}
              <p class="flex items-center gap-2 text-sm text-muted"><Spinner /> Loading settings…</p>
            {:else if activeItem.host && load?.error}
              <p role="alert" class="mb-2 text-sm text-danger-bright">{load.error}</p>
              <Button class="self-start" size="sm" onclick={() => attempt++}>Try Again</Button>
            {:else if activeItem.id === 'extensions'}
              {#key JSON.stringify([host, extensionFolder])}
                <ExtensionsView host={hostRoot} folderPath={extensionFolder} {hostLabel} />
              {/key}
            {:else}
              {#key activeItem.host ? `${hostRoot ?? 'local'}/${activeItem.id}` : activeItem.id}
                <activeItem.view {...activeItem.props} />
              {/key}
            {/if}
          {/if}
        </div>
      </div></ScrollArea
    >
  </main>
</WindowDialog>
