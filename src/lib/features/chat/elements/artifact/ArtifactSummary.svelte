<script lang="ts">
  import { backend } from '$lib/api/backend'
  import { Button, IconButton, iconButtonVariants } from '$lib/components/ui/button'
  import * as DropdownMenu from '$lib/components/ui/dropdown-menu'
  import { StatusDot } from '$lib/components/ui/status-dot'
  import type { ChatController } from '$lib/features/chat/controller.svelte'
  import { formatCount } from '$lib/features/chat/format'
  import type { ToolStep } from '$lib/features/chat/turns'
  import { notify } from '$lib/features/notifications/state.svelte'
  import { confirmRevokeArtifact, openSharedArtifact } from '$lib/features/sharing/actions'
  import { formatBytes } from '$lib/features/sharing/format'
  import { openLink } from '$lib/features/workbench/links/openLink'
  import Icon from '$lib/icons/Icon.svelte'
  import { platform } from '$lib/platform'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { hostOf } from '$lib/utils/location'
  import {
    CopyIcon,
    Delete02Icon,
    Layers01Icon,
    LockPasswordIcon,
    MoreHorizontalIcon,
    Settings01Icon,
    Tick02Icon
  } from '@hugeicons/core-free-icons'
  import { parsePublishResult } from './artifactCall'

  let {
    call,
    controller,
    folderPath,
    sessionId
  }: {
    call: ToolStep
    controller: ChatController
    folderPath: string
    sessionId: string | null
  } = $props()

  const result = $derived(parsePublishResult(call.details))
  const errorText = $derived(
    call.output
      .flatMap((part) => (part.type === 'text' ? [part.text] : []))
      .join('\n')
      .trim()
  )

  const displayHost = $derived.by(() => {
    const url = result?.url
    if (!url) return null
    try {
      return new URL(url).host
    } catch {
      return url.replace(/^https?:\/\//i, '')
    }
  })

  let copied = $state(false)
  let copyTimer: ReturnType<typeof setTimeout> | null = null
  let autoApprove = $state(false)
  let autoApproveTouched = $state(false)
  let togglingAutoApprove = $state(false)
  let revoking = $state(false)
  let revoked = $state(false)

  const machineHost = $derived(hostOf(folderPath))
  const canAutoApprove = $derived(Boolean(sessionId) && !controller.readOnly && controller.connection === 'live')
  const autoApproveActive = $derived(
    autoApproveTouched ? autoApprove : (result?.autoApproveEnabled ?? result?.autoApproved ?? false)
  )

  $effect(() => {
    return () => {
      if (copyTimer !== null) {
        clearTimeout(copyTimer)
        copyTimer = null
      }
    }
  })

  async function copyUrl(url: string) {
    try {
      await platform.clipboard.writeText(url)
      copied = true
      if (copyTimer !== null) clearTimeout(copyTimer)
      copyTimer = setTimeout(() => {
        copied = false
        copyTimer = null
      }, 1500)
    } catch (error) {
      notify.error('Copy URL failed', getErrorMessage(error))
    }
  }

  async function toggleAutoApprove(next: boolean) {
    if (!sessionId || !canAutoApprove || !result?.id || togglingAutoApprove) return
    togglingAutoApprove = true
    try {
      await backend.chat.setArtifactAutoApprove(folderPath, sessionId, result.id, next)
      autoApprove = next
      autoApproveTouched = true
    } catch (error) {
      notify.error('Could not update auto-approve', getErrorMessage(error))
    } finally {
      togglingAutoApprove = false
    }
  }

  async function revoke() {
    if (!result?.id || revoking) return
    const current = result
    const confirmed = await confirmRevokeArtifact(
      { id: current.id!, hostId: current.hostId, title: current.title, url: current.url },
      machineHost,
      { onBusyChange: (busy) => (revoking = busy) }
    )
    if (confirmed) revoked = true
  }
</script>

{#if !result}
  <div data-slot="artifact-summary" class="flex min-w-0 flex-col gap-1 text-sm text-muted">
    <div class="flex min-w-0 items-center gap-2">
      <StatusDot tone={call.status === 'error' ? 'danger' : 'idle'} size="sm" />
      <span class="font-medium text-fg">Artifact publish</span>
      <span>· {call.status === 'error' ? 'Failed' : 'Details unavailable'}</span>
    </div>
    {#if errorText}
      <p class="m-0 text-xs wrap-anywhere whitespace-pre-wrap text-danger-bright">{errorText}</p>
    {/if}
  </div>
{:else if result.status === 'declined'}
  <div data-slot="artifact-summary" class="flex min-w-0 items-center gap-2 text-sm text-muted">
    <span class="shrink-0">Publish declined</span>
    <span class="text-subtle" aria-hidden="true">·</span>
    <span class="min-w-0 truncate text-fg">{result.title}</span>
    {#if result.declineReason}
      <span class="min-w-0 truncate text-xs text-subtle" title={result.declineReason}>{result.declineReason}</span>
    {/if}
  </div>
{:else if revoked}
  <div data-slot="artifact-summary" class="flex min-w-0 items-center gap-2 text-sm text-muted">
    <span class="shrink-0">Artifact revoked</span>
    <span class="text-subtle" aria-hidden="true">·</span>
    <span class="min-w-0 truncate text-fg">{result.title}</span>
  </div>
{:else}
  <section
    data-slot="artifact-summary"
    aria-label={`Published artifact: ${result.title}`}
    class="flex min-w-0 items-center gap-3 overflow-hidden rounded-lg border border-edge bg-surface px-3 py-2.5"
  >
    <div
      class="flex size-9 shrink-0 items-center justify-center rounded-md border border-edge bg-ground text-accent"
      aria-hidden="true"
    >
      <Icon icon={Layers01Icon} size={16} />
    </div>

    <div class="flex min-w-0 flex-1 flex-col gap-0.5">
      <div class="flex min-w-0 items-center gap-2">
        <span class="min-w-0 truncate text-sm font-medium text-bright">{result.title}</span>
        {#if result.version !== null}
          <span class="shrink-0 font-mono text-2xs text-subtle">v{result.version}</span>
        {/if}
        {#if result.passwordProtected}
          <Icon icon={LockPasswordIcon} size={11} class="shrink-0 text-muted" aria-label="Password protected" />
        {/if}
        {#if result.csp.kind === 'external'}
          <span class="shrink-0 text-2xs text-warning">External CSP</span>
        {/if}
      </div>

      <div class="flex min-w-0 items-center gap-1.5 text-xs text-subtle">
        {#if result.url && displayHost}
          <Button
            variant="text"
            size="xs"
            class="min-w-0 shrink justify-start p-0 font-mono text-xs font-normal text-muted hover:text-fg"
            title={result.url}
            onclick={() => result.url && void openLink(result.url, { folderPath, sessionId })}
          >
            <span class="truncate">{displayHost}</span>
          </Button>
          <span aria-hidden="true">·</span>
        {/if}
        <span class="shrink-0 tabular-nums">
          {formatCount(result.fileCount, 'file')} · {formatBytes(result.totalBytes)}
        </span>
        {#if autoApproveActive}
          <span aria-hidden="true">·</span>
          <span class="shrink-0 text-accent">Auto-approve</span>
        {/if}
      </div>
    </div>

    <div class="flex shrink-0 items-center gap-1">
      {#if result.url}
        <Button
          variant="outline"
          size="xs"
          onclick={() => result.url && void openLink(result.url, { folderPath, sessionId })}
        >
          Open
        </Button>
        <IconButton
          size="sm"
          tooltip={copied ? 'Copied' : 'Copy link'}
          onclick={() => result.url && void copyUrl(result.url)}
        >
          <Icon icon={copied ? Tick02Icon : CopyIcon} size={13} class={copied ? 'text-success' : undefined} />
        </IconButton>
      {/if}

      {#if result.id}
        <DropdownMenu.Root>
          <DropdownMenu.Trigger class={iconButtonVariants({ size: 'sm' })} aria-label="Artifact actions">
            <Icon icon={MoreHorizontalIcon} size={14} />
          </DropdownMenu.Trigger>
          <DropdownMenu.Content align="end">
            <DropdownMenu.Item onSelect={() => result.id && openSharedArtifact(result.id, result.hostId, machineHost)}>
              <Icon icon={Settings01Icon} size={13} class="text-muted" />
              Manage in Settings
            </DropdownMenu.Item>
            {#if canAutoApprove}
              <DropdownMenu.CheckboxItem
                checked={autoApproveActive}
                disabled={togglingAutoApprove}
                onCheckedChange={(checked) => void toggleAutoApprove(checked)}
              >
                Auto-Approve Safe Updates
              </DropdownMenu.CheckboxItem>
            {/if}
            <DropdownMenu.Separator />
            <DropdownMenu.Item destructive disabled={revoking} onSelect={() => void revoke()}>
              <Icon icon={Delete02Icon} size={13} />
              Revoke Artifact
            </DropdownMenu.Item>
          </DropdownMenu.Content>
        </DropdownMenu.Root>
      {/if}
    </div>
  </section>
{/if}
