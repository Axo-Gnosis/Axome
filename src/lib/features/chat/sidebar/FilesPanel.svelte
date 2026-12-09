<script lang="ts">
  import { backend } from '$lib/api/backend'
  import FileTreeItems from '$lib/components/file-tree/FileTreeItems.svelte'
  import { SidebarNote } from '$lib/components/ui/sidebar-row'
  import { InfoTooltip } from '$lib/components/ui/tooltip'
  import SidebarDivision from '$lib/components/layout/SidebarDivision.svelte'
  import SidebarPanel from '$lib/components/layout/SidebarPanel.svelte'
  import { changeDisplayPath, changeOpens, chatDiffFiles } from '$lib/features/chat/changes'
  import { ChangeNotes } from '$lib/features/chat/elements/change-notes'
  import GitChangeBadge from '$lib/features/git/GitChangeBadge.svelte'
  import GitStatusBadge from '$lib/features/git/GitStatusBadge.svelte'
  import { getGitSummary } from '$lib/features/git/state.svelte'
  import { openOwnedPath } from '$lib/features/workbench/links/openLink'
  import { openChatDiff } from '$lib/features/workbench/surfaces/diff/service.svelte'
  import type { ChatChanges, ChatFileChange, ChatLocalFiles, ChatState } from '$lib/types/backend'
  import { getErrorMessage } from '$lib/utils/client-error'
  import { buildFileTree, type FileTreeNode } from '$lib/utils/fileTree'
  import { splitRemotePath } from '$lib/utils/paths'
  import { SvelteSet } from 'svelte/reactivity'
  import { ledgerFiles } from './ledger'

  type SessionFile = {
    path: string
    openPath: string
    size?: number
    /** Git's current status of the file. */
    status?: string
    unfinished?: boolean
    /** What the chat did to the file; set on Edited rows. */
    edit?: ChatFileChange
  }

  let {
    state: chat,
    changes,
    owner
  }: {
    state: ChatState | null
    /** What the chat and its descendants changed on disk; null until loaded. */
    changes: ChatChanges | null
    owner: { folderPath: string; sessionId: string | null }
  } = $props()

  const folderPath = $derived(owner.folderPath)

  const sessionId = $derived(chat?.sessionId)
  const running = $derived(chat?.live.running ?? false)
  let loaded = $state<{ sessionId: string; folder: string; local: ChatLocalFiles } | null>(null)
  let error = $state<string | null>(null)
  let loading = $state(false)
  const local = $derived(loaded?.sessionId === sessionId && loaded?.folder === folderPath ? loaded.local : null)
  const localFiles = $derived(local?.files ?? [])

  $effect(() => {
    const id = sessionId
    const folder = folderPath
    void running
    error = null
    loading = false
    if (!id) return
    let stale = false
    loading = true
    backend.chat.localFiles(folder, id).then(
      (result) => {
        if (!stale) {
          loaded = { sessionId: id, folder, local: result }
          loading = false
        }
      },
      (reason) => {
        if (!stale) {
          error = getErrorMessage(reason)
          loading = false
        }
      }
    )
    return () => {
      stale = true
    }
  })

  const statuses = $derived.by(() => {
    const summary = getGitSummary(folderPath)
    const result = new Map<string, string>()
    if (summary?.is_repo) {
      for (const change of summary.changes) result.set(change.path, change.status)
      for (const conflict of summary.conflicts) result.set(conflict.path, conflict.kind)
    }
    return result
  })
  const prefix = $derived(`${(splitRemotePath(folderPath)?.path ?? folderPath).replace(/\/+$/, '')}/`)
  const editedChanges = $derived(changes?.session ?? [])
  const groups = $derived.by(() => {
    // Local files get their own group, but use the same absolute ledger paths.
    const localPrefix = local?.root ? `${local.root.replace(/\/+$/, '')}/` : null
    const isLocal = (path: string) => localPrefix !== null && path.startsWith(localPrefix)
    const relativeTo = (path: string) => (path.startsWith(prefix) ? path.slice(prefix.length) : null)
    // Everything the chat tree net-changed, with the chat's own A/M/D.
    const edited: SessionFile[] = editedChanges
      .filter((file) => !isLocal(file.path))
      .map((file) => ({ path: relativeTo(file.path) ?? file.path, openPath: file.path, edit: file }))
    const editedPaths = new Set(edited.map((file) => file.openPath))
    // This chat's own ledger: what it read, and which calls on a file were cut short.
    const recorded = new Map<string, { read: boolean; unfinished: boolean }>()
    for (const { path, access, unfinished } of ledgerFiles(chat?.entries ?? [])) {
      const file = recorded.get(path)
      if (file) {
        file.read ||= access === 'read'
        file.unfinished ||= unfinished
      } else {
        recorded.set(path, { read: access === 'read', unfinished })
      }
    }
    const read: SessionFile[] = []
    for (const [openPath, file] of recorded) {
      if (!file.read || isLocal(openPath) || editedPaths.has(openPath)) continue
      const relative = relativeTo(openPath)
      read.push({
        path: relative ?? openPath,
        openPath,
        status: relative === null ? undefined : statuses.get(relative),
        unfinished: file.unfinished
      })
    }
    const payloads: { name: string; files: SessionFile[] }[] = [
      {
        name: 'Local',
        files: localFiles.map((file) => ({
          path: file.path,
          openPath: `local://${file.path}`,
          size: file.size,
          unfinished: localPrefix ? recorded.get(localPrefix + file.path)?.unfinished : undefined
        }))
      },
      { name: 'Edited', files: edited },
      { name: 'Read', files: read }
    ]
    return payloads.map((group) => {
      const nodes = buildFileTree(group.files)
      // Absolute paths have an empty root segment; keep its key distinct from project-relative paths.
      for (const node of nodes) {
        if (node.type === 'directory' && node.name === '') {
          node.name = '/'
          node.lowerName = '/'
        }
      }
      return { name: group.name, count: group.files.length, nodes }
    })
  })
  const empty = $derived(groups.every((group) => group.count === 0))
  // Folders start collapsed: a long session touches too many files to show them all at once.
  const expandedDirs = new SvelteSet<string>()

  function directoryKey(group: string, path: string): string {
    return JSON.stringify([sessionId, folderPath, group, path])
  }

  function toggleDirectory(group: string, path: string): void {
    const key = directoryKey(group, path)
    if (expandedDirs.has(key)) expandedDirs.delete(key)
    else expandedDirs.add(key)
  }

  /** An Edited row opens the diff of what the chat did, or the file when there is nothing to diff. */
  function openFile(file: SessionFile): void {
    const edit = file.edit
    const opens = edit ? changeOpens(edit) : 'file'
    if (edit && sessionId && opens === 'diff') {
      openChatDiff(
        folderPath,
        sessionId,
        'session',
        'Session Changes',
        chatDiffFiles(editedChanges, folderPath, sessionId),
        changeDisplayPath(edit, folderPath, sessionId)
      )
    } else if (opens !== null) {
      void openOwnedPath(file.openPath, undefined, owner)
    }
  }

  function sizeLabel(bytes: number): string {
    if (bytes < 1024) return `${bytes} B`
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`
    return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`
  }
</script>

<SidebarPanel title="Files">
  {#snippet headerActions()}
    <InfoTooltip ariaLabel="About file status"
      >Edited shows what this chat changed. Read shows the file's current git status.</InfoTooltip
    >
  {/snippet}
  <div class="h-full overflow-y-auto">
    {#if empty && !loading && !error}
      <SidebarNote>No files yet.</SidebarNote>
    {:else}
      {#each groups as group (group.name)}
        <SidebarDivision title={group.name}>
          {#snippet headerActions()}
            <span class="font-mono text-xs text-subtle tabular-nums">({group.count})</span>
          {/snippet}
          {#if group.name === 'Local' && error}
            <SidebarNote>{error}</SidebarNote>
          {:else if group.name === 'Local' && loading && !group.count}
            <SidebarNote>Loading local files…</SidebarNote>
          {/if}
          {#if group.count}
            <FileTreeItems
              nodes={group.nodes}
              isCollapsed={(node) => !expandedDirs.has(directoryKey(group.name, node.path))}
              onToggleDir={(path) => toggleDirectory(group.name, path)}
              onFileClick={(node) => {
                if (node.change) openFile(node.change)
              }}
            >
              {#snippet fileTrailing(node: FileTreeNode<SessionFile>)}
                {#if node.change?.size !== undefined}
                  <span class="font-mono text-xs text-muted tabular-nums">{sizeLabel(node.change.size)}</span>
                {/if}
                {#if node.change?.edit}
                  <span class="flex items-center gap-1.5">
                    <ChangeNotes file={node.change.edit} />
                    <GitChangeBadge
                      status={node.change.edit.status}
                      additions={node.change.edit.additions}
                      deletions={node.change.edit.deletions}
                    />
                  </span>
                {:else}
                  {#if node.change?.status}<GitStatusBadge status={node.change.status} />{/if}
                  {#if node.change?.unfinished}
                    <span class="shrink-0 text-2xs text-warning">unfinished call</span>
                  {/if}
                {/if}
              {/snippet}
            </FileTreeItems>
          {:else if group.name !== 'Local' || (!loading && !error)}
            <SidebarNote>
              {group.name === 'Local' ? 'No local:// files.' : `No ${group.name.toLowerCase()} files.`}
            </SidebarNote>
          {/if}
        </SidebarDivision>
      {/each}
    {/if}
  </div>
</SidebarPanel>
