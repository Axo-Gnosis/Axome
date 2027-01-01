// Typed host API shared by the desktop and web transports.

import { getHostClient, type Unsubscribe } from './client'
import type { FileBytes } from './client.files'
import type {
  ChatAttachParams,
  ChatSinks,
  LspSinks,
  PtyAttachParams,
  PtySinks,
  PtyStreamHandle,
  ShellStartParams,
  StreamHandle,
  TaskStartParams
} from './client.streams'
import { hostOf, locationKey, splitLocation } from '$lib/utils/location'
import type {
  ActiveWorkSnapshot,
  ArtifactApproveInput,
  ArtifactDetail,
  ArtifactExpiry,
  ArtifactSummary,
  Machine,
  ShareHost,
  ShareHostStatus,
  ShareSettings,
  MachineStatus,
  MachineStatusEvent,
  Member,
  Membership,
  PairedDevice,
  CompletedTerminalItem,
  AxoSettings,
  AxoExtensions,
  AxoEnabledExtension,
  AxoExtensionProblem,
  AxoExtensionSource,
  AxoExtensionStage,
  AxoInstallOutcome,
  AxoRunnerMemory,
  AxoAccountUsage,
  AxoAgyStatus,
  AxoProvidersPayload,
  AxoProviderModel,
  AxoModelRuleOp,
  AxoModelRulePreview,
  AxoModelRuleSide,
  AxoWebToolsStatusPayload,
  AxoLoginStarted,
  AxoPiMethod,
  AxoPiSignInOption,
  AxoLoginStatus,
  AxoKeywordInfo,
  AppRuntimeInfo,
  BackgroundContent,
  BackgroundEntry,
  BrowserPresentedEvent,
  BrowserThemeSync,
  RelayConfig,
  RelayProbe,
  ServerConfigView,
  BranchSummary,
  ChatAnswer,
  ChatBoardEvent,
  ChatBoardPage,
  ChatBlob,
  ChatChangeGroup,
  ChatChanges,
  ChatContextDetails,
  ChatMoved,
  ChatList,
  ChatForkInfo,
  ChatJobOutput,
  ChatLinkTarget,
  ChatKeywordMatch,
  ChatLocalFiles,
  ChatModelCatalog,
  ChatModel,
  ChatPart,
  ChatPlanThen,
  ChatNestedToolCall,
  ChatServiceTier,
  ChatThinking,
  IntegrationCatalog,
  IntegrationGrammar,
  FormatterStatus,
  CommitDetail,
  ConfigSchemaEntry,
  DiffFileContent,
  DiffFilePatch,
  DiffSource,
  EffectiveSettingsPayload,
  ExplorerDirEntry,
  ExplorerPathList,
  FileContent,
  FileStat,
  FileReadProgress,
  FileDiff,
  FilePasteMapping,
  FilePasteCollision,
  FileDeletedPayload,
  FilePathChangedPayload,
  FilesChangedEvent,
  FormattingSettings,
  NixSettings,
  MemoryCaptureQuery,
  MemoryCaptureRun,
  MemorySettings,
  MemoryStatus,
  PredictSettings,
  PredictStatus,
  PredictSuggestion,
  ProjectRow,
  TypographySettings,
  WindowSettings,
  GitBranchOp,
  GitBrief,
  GitCommitOptions,
  GitConflictsOp,
  GitHistoryOp,
  GitOperationKind,
  GitPathsOp,
  GitChangedEvent,
  GitQuickDiffData,
  GitRemote,
  GitRemoteOp,
  GitRemoteConfigOp,
  GitSequencerAction,
  GitStashOp,
  GitSummary,
  GitTag,
  GitTagOp,
  GitWorktreeCheckout,
  GitWorktreeList,
  GitWorktreeOp,
  GitWorktreeResult,
  GraphCommit,
  LspEvent,
  LspServerConfig,
  LspServerSettingsEntry,
  NixDetection,
  NixDiagnostic,
  NixEnvRecord,
  Note,
  NoteDeleted,
  NoteInput,
  NoteSaved,
  FolderEntry,
  FolderInfo,
  PathRoot,
  ShellConfig,
  ShellListing,
  SettingsChangedEvent,
  SettingsFileResult,
  SettingsPayload,
  ShortcutsFilePayload,
  StashEntry,
  TaskDefinition,
  TerminalIdentity,
  ThemeFile,
  ThemeFilePayload
} from '$lib/types/backend'

// Keep the command names and argument shapes at the host facade boundary.
// Location arguments select the machine.
function call<T>(method: string, params: object = {}): Promise<T> {
  return getHostClient().rpc<T>(method, params)
}

// Host selection belongs to the client, not to the daemon RPC payload: `hostFolder` is any
// location on the machine (none means this one), and location arguments must agree with it.
function callOnHost<T>(method: string, hostFolder: string | null | undefined, params: object = {}): Promise<T> {
  return getHostClient().rpc<T>(method, params, hostOf(hostFolder))
}

// Machine-wide calls name the machine by id; null is this one.
function callOnMachine<T>(method: string, host: string | null | undefined, params: object = {}): Promise<T> {
  return getHostClient().rpc<T>(method, params, host ?? null)
}

export const backend = {
  app: {
    runtimeInfo(): Promise<AppRuntimeInfo> {
      return call<AppRuntimeInfo>('app_runtime_info')
    },
    stateGet(key: string): Promise<string | null> {
      return call<string | null>('app_state_get', { key })
    },
    statePut(key: string, valueJson: string): Promise<void> {
      return call<void>('app_state_put', { key, valueJson })
    }
  },

  machines: {
    list(): Promise<Machine[]> {
      return call('machines_list')
    },
    pair(link: string, name: string, replace: boolean): Promise<Machine> {
      return call('machine_pair', { link, name, replace })
    },
    rename(id: string, name: string): Promise<void> {
      return call('machine_rename', { id, name })
    },
    remove(id: string): Promise<void> {
      return call('machine_remove', { id })
    },
    membership(): Promise<Membership | null> {
      return call('membership_get')
    },
    leave(): Promise<void> {
      return call('membership_leave')
    },
    onChanged(handler: () => void): Promise<Unsubscribe> {
      return getHostClient().subscribe('machines-changed', handler)
    },
    setInventory(ids: ReadonlySet<string>): void {
      getHostClient().setInventory(ids)
    },
    statuses(): Record<string, MachineStatus> {
      return getHostClient().statuses()
    },
    onStatus(handler: (event: MachineStatusEvent) => void): Promise<Unsubscribe> {
      return getHostClient().subscribe('machine-status', handler)
    },
    async reconnect(host: string): Promise<void> {
      await callOnMachine('app_runtime_info', host)
    }
  },

  members: {
    list(): Promise<Member[]> {
      return call('members_list')
    },
    remove(id: string): Promise<void> {
      return call('member_remove', { id })
    }
  },

  devices: {
    list(): Promise<PairedDevice[]> {
      return call('devices_list')
    },
    remove(id: string): Promise<void> {
      return call('device_remove', { id })
    }
  },

  serverConfig: {
    get(): Promise<ServerConfigView> {
      return call('server_config_get')
    },
    setNetwork(enabled: boolean): Promise<ServerConfigView> {
      return call('server_config_set_network', { enabled })
    },
    setCoordinator(enabled: boolean): Promise<ServerConfigView> {
      return call('server_config_set_coordinator', { enabled })
    },
    setRelay(relay: RelayConfig): Promise<ServerConfigView> {
      return call('server_config_set_relay', { relay })
    },
    removeRelay(url: string): Promise<ServerConfigView> {
      return call('server_config_remove_relay', { url })
    },
    probeRelay(url: string): Promise<RelayProbe> {
      return call('server_config_probe_relay', { url })
    },
    onChanged(handler: () => void): Promise<Unsubscribe> {
      return getHostClient().subscribe('service-config-changed', handler)
    }
  },

  service: {
    /** Ask this computer's service to quit. Its reply can be cut off by the quit itself. */
    quit(): Promise<void> {
      return call('service_quit')
    }
  },

  pairing: {
    create(host: string | null, join: boolean): Promise<string> {
      return call('pairing_create', { host, join })
    }
  },

  activeWork: {
    list(server: string | null): Promise<ActiveWorkSnapshot> {
      return callOnMachine<ActiveWorkSnapshot>('active_work_list', server)
    },
    onChanged(handler: (server: string | null) => void): Promise<Unsubscribe> {
      return getHostClient().subscribe<{ server: string | null }>('active-work-changed', ({ server }) =>
        handler(server)
      )
    }
  },

  folders: {
    env(folderPath: string): Promise<Record<string, string>> {
      return call('folder_env', { folderPath })
    },
    claim(folderPath: string): Promise<void> {
      return getHostClient().claimFolder(folderPath)
    },
    /** Canonicalize a folder path; rejects missing paths and non-directories. */
    resolve(path: string): Promise<FolderInfo> {
      return call<FolderInfo>('folder_resolve', { path })
    },
    listEntries(path: string, showHidden: boolean): Promise<FolderEntry[]> {
      return call<FolderEntry[]>('folder_list_entries', { path, showHidden })
    },
    /** Where the browser's path bar starts for a folder; remote roots come back as `axome://` paths. */
    pathRoot(path: string): Promise<PathRoot> {
      return call<PathRoot>('folder_path_root', { path })
    },
    /** Canonical home folder of `server`, or of this host when omitted. */
    home(server?: string | null): Promise<string> {
      return callOnMachine('folder_home', server)
    },
    /** Canonical process working folder of `server`, or of this host when omitted. */
    workingDirectory(server?: string | null): Promise<string> {
      return callOnMachine('folder_working_directory', server)
    },
    /** Drop this client's host resources scoped to a folder. */
    release(folderPath: string): Promise<void> {
      return getHostClient().releaseFolder(folderPath)
    }
  },

  projects: {
    list(server: string | null): Promise<ProjectRow[]> {
      return callOnMachine('projects_list', server)
    },
    opened(folderPath: string): Promise<void> {
      return call('project_opened', { folderPath })
    },
    setPinned(folderPath: string, pinned: boolean): Promise<void> {
      return call('project_set_pinned', { folderPath, pinned })
    },
    dismiss(folderPath: string): Promise<void> {
      return call('project_dismiss', { folderPath })
    },
    onChanged(handler: (server: string | null) => void): Promise<Unsubscribe> {
      return getHostClient().subscribe<{ server: string | null }>('projects-changed', ({ server }) => handler(server))
    }
  },

  chats: {
    list(server: string | null): Promise<ChatList> {
      return callOnMachine('chats_list', server)
    },
    home(server?: string | null): Promise<string> {
      return callOnMachine('chats_home', server)
    },
    done(host: string | null, sessionId: string): Promise<void> {
      return callOnMachine('chat_done', host, { sessionId })
    },
    seen(host: string | null, sessionId: string, runId: string): Promise<void> {
      return callOnMachine('chat_seen', host, { sessionId, runId })
    },
    /** Stops the chat, copies it to `target` and marks the original Done. */
    async moveTo(source: string, sessionId: string, target: string): Promise<ChatMoved> {
      const { host: sourceHost, path: folderPath } = splitLocation(source)
      const { host: targetHost, path: targetFolder } = splitLocation(target)
      const result = await call<ChatMoved>('chat_move', {
        sourceHost,
        folderPath,
        sessionId,
        targetHost,
        targetFolder
      })
      return { ...result, folderPath: locationKey(targetHost, result.folderPath) }
    },
    onChanged(handler: (server: string | null) => void): Promise<Unsubscribe> {
      return getHostClient().subscribe<{ server: string | null }>('chats-changed', ({ server }) => handler(server))
    }
  },

  chat: {
    models(folderPath: string): Promise<ChatModelCatalog> {
      return call<ChatModelCatalog>('chat_models', { folderPath })
    },
    create(folderPath: string, model: string, thinking: ChatThinking, serviceTier: ChatServiceTier): Promise<string> {
      return call<string>('chat_create', { folderPath, model, thinking, serviceTier })
    },
    prompt(folderPath: string, sessionId: string, requestId: string, parts: ChatPart[]): Promise<void> {
      return call<void>('chat_prompt', { folderPath, sessionId, requestId, parts })
    },
    steer(folderPath: string, sessionId: string, parts: ChatPart[]): Promise<void> {
      return call<void>('chat_steer', { folderPath, sessionId, parts })
    },
    followUp(folderPath: string, sessionId: string, parts: ChatPart[]): Promise<void> {
      return call<void>('chat_follow_up', { folderPath, sessionId, parts })
    },
    withdraw(folderPath: string, sessionId: string, submissionId: string): Promise<ChatPart[]> {
      return call<ChatPart[]>('chat_withdraw', { folderPath, sessionId, submissionId })
    },
    promote(folderPath: string, sessionId: string, submissionId: string): Promise<void> {
      return call<void>('chat_promote', { folderPath, sessionId, submissionId })
    },
    sendNow(folderPath: string, sessionId: string): Promise<void> {
      return call<void>('chat_send_now', { folderPath, sessionId })
    },
    abort(folderPath: string, sessionId: string): Promise<void> {
      return call<void>('chat_abort', { folderPath, sessionId })
    },
    close(folderPath: string, sessionId: string): Promise<void> {
      return call<void>('chat_close', { folderPath, sessionId })
    },
    answer(folderPath: string, sessionId: string, callId: string, answers: ChatAnswer[]): Promise<void> {
      return call<void>('chat_answer', { folderPath, sessionId, callId, answers })
    },
    dismiss(folderPath: string, sessionId: string, callId: string): Promise<void> {
      return call<void>('chat_dismiss', { folderPath, sessionId, callId })
    },
    approveArtifact(folderPath: string, sessionId: string, callId: string, input: ArtifactApproveInput): Promise<void> {
      return call<void>('chat_artifact_approve', { folderPath, sessionId, callId, input })
    },
    declineArtifact(folderPath: string, sessionId: string, callId: string, reason?: string | null): Promise<void> {
      return call<void>('chat_artifact_decline', { folderPath, sessionId, callId, reason: reason ?? null })
    },
    setArtifactAutoApprove(folderPath: string, sessionId: string, artifactId: string, enabled: boolean): Promise<void> {
      return call<void>('chat_artifact_set_auto_approve', { folderPath, sessionId, artifactId, enabled })
    },
    /** Runs a catalog command with its accepted JSON arguments. */
    runCommand(folderPath: string, sessionId: string, name: string, args: Record<string, unknown>): Promise<void> {
      return call<void>('chat_run_command', { folderPath, sessionId, name, args })
    },
    resolveLink(folderPath: string, sessionId: string, url: string): Promise<ChatLinkTarget> {
      return call<ChatLinkTarget>('chat_resolve_link', { folderPath, sessionId, url })
    },
    navigate(folderPath: string, sessionId: string, entryId: string | null): Promise<void> {
      return call<void>('chat_navigate', { folderPath, sessionId, entryId })
    },
    selectBranch(folderPath: string, sessionId: string, entryId: string): Promise<void> {
      return call<void>('chat_select_branch', { folderPath, sessionId, entryId })
    },
    fork(folderPath: string, sessionId: string, entryId: string): Promise<ChatForkInfo> {
      return call<ChatForkInfo>('chat_fork', { folderPath, sessionId, entryId })
    },
    background(folderPath: string, sessionId: string, callId: string): Promise<boolean> {
      return call<boolean>('chat_background', { folderPath, sessionId, callId })
    },
    killJob(folderPath: string, sessionId: string, jobId: string): Promise<boolean> {
      return call<boolean>('chat_kill_job', { folderPath, sessionId, jobId })
    },
    boardPost(folderPath: string, rootSessionId: string, text: string, wake: string[] | null = null): Promise<void> {
      return call<void>('chat_board_post', { folderPath, rootSessionId, text, wake })
    },
    boardHistory(
      folderPath: string,
      rootSessionId: string,
      beforeSeq: number | null = null,
      limit = 50
    ): Promise<ChatBoardPage> {
      return call<ChatBoardPage>('chat_board_history', {
        folderPath,
        rootSessionId,
        beforeSeq,
        limit
      })
    },
    resumeWakes(folderPath: string, sessionId: string): Promise<void> {
      return call<void>('chat_resume_wakes', { folderPath, sessionId })
    },
    resume(folderPath: string, sessionId: string): Promise<void> {
      return call<void>('chat_resume', { folderPath, sessionId })
    },
    watchJob(
      folderPath: string,
      sessionId: string,
      attachId: string,
      jobId: string | null
    ): Promise<ChatJobOutput | null> {
      return call<ChatJobOutput | null>('chat_watch_job', { folderPath, sessionId, attachId, jobId })
    },
    contextDetails(folderPath: string, sessionId: string): Promise<ChatContextDetails> {
      return call<ChatContextDetails>('chat_context_details', { folderPath, sessionId })
    },
    localFiles(folderPath: string, sessionId: string): Promise<ChatLocalFiles> {
      return call<ChatLocalFiles>('chat_local_files', { folderPath, sessionId })
    },
    /** The chat tree's file changes: net per file overall, and per group of root entries. */
    changes(folderPath: string, sessionId: string, groups: ChatChangeGroup[]): Promise<ChatChanges> {
      return call<ChatChanges>('chat_changes', { folderPath, sessionId, groups })
    },
    changeDiff(folderPath: string, before: ChatBlob | null, after: ChatBlob | null): Promise<DiffFileContent> {
      return call<DiffFileContent>('chat_change_diff', { folderPath, before, after })
    },
    nestedCalls(folderPath: string, sessionId: string, rootCallId: string): Promise<ChatNestedToolCall[]> {
      return call<ChatNestedToolCall[]>('chat_nested_calls', { folderPath, sessionId, rootCallId })
    },
    /** Switches the persona; null selects Default. */
    setAgent(folderPath: string, sessionId: string, agent: string | null): Promise<void> {
      return call<void>('chat_set_agent', { folderPath, sessionId, agent })
    },
    /** Enters a mode (null exits), then submits `parts` when non-empty. */
    setMode(folderPath: string, sessionId: string, mode: string | null, parts: ChatPart[]): Promise<void> {
      return call<void>('chat_set_mode', { folderPath, sessionId, mode, parts })
    },
    /** Names the session as the user's choice, keeping its icon; null or a blank name clears both. */
    setTitle(folderPath: string, sessionId: string, title: string | null): Promise<void> {
      return call<void>('chat_set_title', { folderPath, sessionId, title })
    },
    setIcon(folderPath: string, sessionId: string, icon: string | null): Promise<void> {
      return call<void>('chat_set_icon', { folderPath, sessionId, icon })
    },
    /** Asks the session's model for a new title and icon, replacing the current ones. */
    regenerateTitle(folderPath: string, sessionId: string): Promise<void> {
      return call<void>('chat_regenerate_title', { folderPath, sessionId })
    },
    /** Keyword occurrences per text, in UTF-16 offsets. */
    keywordMatches(folderPath: string, sessionId: string, texts: string[]): Promise<ChatKeywordMatch[][]> {
      return call<ChatKeywordMatch[][]>('chat_keyword_matches', { folderPath, sessionId, texts })
    },
    acceptResult(folderPath: string, sessionId: string, callId: string): Promise<void> {
      return call<void>('chat_accept_result', { folderPath, sessionId, callId })
    },
    reviseResult(folderPath: string, sessionId: string, callId: string, feedback: string): Promise<void> {
      return call<void>('chat_revise_result', { folderPath, sessionId, callId, feedback })
    },
    /** Saves a reviewed plan under `plansDir` and accepts it; resolves to the saved path. */
    acceptPlan(
      folderPath: string,
      sessionId: string,
      callId: string,
      saveAs: string,
      then: ChatPlanThen
    ): Promise<string> {
      return call<string>('chat_accept_plan', { folderPath, sessionId, callId, saveAs, then })
    },
    attach(params: ChatAttachParams, sinks: ChatSinks): StreamHandle<void> {
      return getHostClient().attachChat(params, sinks)
    },
    attachBoard(folderPath: string, rootSessionId: string, onEvent: (event: ChatBoardEvent) => void): () => void {
      const handle = getHostClient().attachBoard(
        { attachId: crypto.randomUUID(), folderPath, rootSessionId },
        { onEvent }
      )
      return () => handle.dispose()
    }
  },

  shells: {
    list(): Promise<ShellListing> {
      return call<ShellListing>('shell_list')
    },
    listForFolder(folderPath: string): Promise<ShellListing> {
      return call<ShellListing>('shell_list_for_folder', { folderPath })
    },
    /** The folder's presets, read without claiming it. */
    preview(folderPath: string): Promise<ShellListing> {
      return call<ShellListing>('shell_list_preview', { folderPath })
    },
    start(params: ShellStartParams, sinks: PtySinks): PtyStreamHandle {
      return getHostClient().startShell(params, sinks)
    }
  },

  pty: {
    /** Subscribe to an existing terminal without launching a process. */
    attach(params: PtyAttachParams, sinks: PtySinks): PtyStreamHandle {
      return getHostClient().attachPty(params, sinks)
    },
    /** End the process; the run stays listed as finished with its exit code and output tail. */
    stop(folderPath: string, runId: string, identity: TerminalIdentity): Promise<void> {
      return call<void>('terminal_action', { folderPath, runId, terminal: identity, action: 'stop' })
    },
    /** Kill if live and discard the run. Closing a missing run succeeds. */
    close(folderPath: string, runId: string, identity: TerminalIdentity): Promise<void> {
      return call<void>('terminal_action', { folderPath, runId, terminal: identity, action: 'close' })
    },
    /** Finished runs on one machine, newest first. */
    listCompleted(server: string | null): Promise<CompletedTerminalItem[]> {
      return callOnMachine('list_completed_terminals', server)
    }
  },

  git: {
    listWorktrees(path: string): Promise<GitWorktreeList> {
      return call<GitWorktreeList>('git_worktree_list', { path })
    },
    defaultWorktreePath(path: string, checkout: GitWorktreeCheckout, root: string | null = null): Promise<string> {
      return call<string>('git_worktree_default_path', { path, checkout, root })
    },
    worktree(path: string, op: GitWorktreeOp): Promise<GitWorktreeResult> {
      return call<GitWorktreeResult>('git_worktree', { path, op })
    },
    getSummary(path: string): Promise<GitSummary> {
      return call<GitSummary>('git_get_summary', { path })
    },
    getBrief(path: string): Promise<GitBrief> {
      return call<GitBrief>('git_get_brief', { path })
    },
    /** Arm or repair the folder's git watcher; idempotent and silent on non-repos. */
    watch(folderPath: string): Promise<void> {
      return call<void>('git_watch', { folderPath })
    },
    onChanged(handler: (event: GitChangedEvent) => void): Promise<Unsubscribe> {
      return getHostClient().subscribe('git-changed', handler)
    },
    getGraph(path: string, limit = 100): Promise<GraphCommit[]> {
      return call<GraphCommit[]>('git_get_graph', { path, limit })
    },
    getCommitDetail(path: string, hash: string): Promise<CommitDetail | null> {
      return call<CommitDetail | null>('git_get_commit_detail', {
        path,
        hash
      })
    },
    /** Return file content at a git revision (ref and path validated server-side). */
    showFile(folderPath: string, gitRef: string, filePath: string): Promise<string> {
      return call<string>('git_show_file', { folderPath, gitRef, filePath })
    },
    /**
     * Load one file's contents for a working-tree, commit or stash diff.
     */
    getDiffFile(
      path: string,
      source: DiffSource,
      filePath: string,
      oldPath: string | null,
      status: FileDiff['status']
    ): Promise<DiffFileContent> {
      return call<DiffFileContent>('diff_get_file', { path, source, filePath, oldPath, status })
    },
    /** Per-file patches for a whole diff source, in one git call. Untracked working files are not included. */
    getDiffPatch(path: string, source: DiffSource, pathspecs: string[] = []): Promise<DiffFilePatch[]> {
      return call<DiffFilePatch[]>('diff_get_patch', { path, source, pathspecs })
    },

    // Write operations
    paths(path: string, op: GitPathsOp): Promise<void> {
      return call<void>('git_paths', { path, op })
    },
    getFullPatch(path: string): Promise<string | null> {
      return call<string | null>('git_get_full_patch', { path })
    },
    getPathPatch(path: string, files: string[], staged: boolean | null = null): Promise<string | null> {
      return call<string | null>('git_get_path_patch', {
        path,
        files,
        staged
      })
    },
    getQuickDiffData(folderPath: string, filePath: string): Promise<GitQuickDiffData> {
      return call<GitQuickDiffData>('git_get_quick_diff_data', {
        folderPath,
        filePath
      })
    },
    stageFileContent(folderPath: string, filePath: string, content: string | null): Promise<void> {
      return call<void>('git_stage_file_content', {
        folderPath,
        filePath,
        content
      })
    },
    commit(path: string, message: string, options: Partial<GitCommitOptions> = {}): Promise<string> {
      return call<string>('git_commit', {
        path,
        message,
        options: { amend: false, all: false, signOff: false, noVerify: false, ...options }
      })
    },
    undoLastCommit(path: string): Promise<string> {
      return call<string>('git_undo_last_commit', { path })
    },
    remote(path: string, op: GitRemoteOp): Promise<void> {
      return call<void>('git_remote', { path, op })
    },
    stash(path: string, op: GitStashOp): Promise<void> {
      return call<void>('git_stash', { path, op })
    },
    stashCount(path: string): Promise<number> {
      return call<number>('git_stash_count', { path })
    },
    stashList(path: string): Promise<StashEntry[]> {
      return call<StashEntry[]>('git_stash_list', { path })
    },
    stashFiles(path: string, index: number): Promise<FileDiff[]> {
      return call<FileDiff[]>('git_stash_files', { path, index })
    },
    init(path: string): Promise<void> {
      return call<void>('git_init', { path })
    },
    cloneInPlace(path: string, url: string): Promise<void> {
      return call<void>('git_clone_in_place', { path, url })
    },

    listBranches(path: string): Promise<BranchSummary[]> {
      return call<BranchSummary[]>('git_list_branches', { path })
    },
    listRemotes(path: string): Promise<GitRemote[]> {
      return call<GitRemote[]>('git_list_remotes', { path })
    },
    getBranchCommits(path: string, branch: string, limit = 5): Promise<GraphCommit[]> {
      return call<GraphCommit[]>('git_get_branch_commits', { path, branch, limit })
    },
    listTags(path: string): Promise<GitTag[]> {
      return call<GitTag[]>('git_list_tags', { path })
    },
    tag(path: string, op: GitTagOp): Promise<void> {
      return call<void>('git_tag', { path, op })
    },
    remoteConfig(path: string, op: GitRemoteConfigOp): Promise<void> {
      return call<void>('git_remote_config', { path, op })
    },
    history(path: string, op: GitHistoryOp): Promise<void> {
      return call<void>('git_history', { path, op })
    },
    diffRange(path: string, base: string, target: string | null): Promise<FileDiff[]> {
      return call<FileDiff[]>('git_diff_range', { path, base, target })
    },
    mergedBranches(path: string): Promise<string[]> {
      return call<string[]>('git_merged_branches', { path })
    },
    branch(path: string, op: GitBranchOp): Promise<void> {
      return call<void>('git_branch', { path, op })
    },
    sequencer(path: string, operation: GitOperationKind, action: GitSequencerAction): Promise<void> {
      return call<void>('git_sequencer', { path, operation, action })
    },
    conflicts(path: string, op: GitConflictsOp): Promise<void> {
      return call<void>('git_conflicts', { path, op })
    }
  },

  files: {
    stat(folderPath: string, filePath: string): Promise<FileStat> {
      return call<FileStat>('file_stat', { folderPath, filePath })
    },
    /** `version` and `size` are the approved stat; the open re-checks that identity once. */
    readStream(
      requestId: string,
      folderPath: string,
      filePath: string,
      version: string,
      size: number
    ): Promise<FileContent> {
      return getHostClient().readFile({ requestId, folderPath, filePath, version, size })
    },
    /** Binary-safe `readStream`, sharing its queue, slots and cancellation. */
    readStreamBytes(
      requestId: string,
      folderPath: string,
      filePath: string,
      version: string,
      size: number
    ): Promise<FileBytes> {
      return getHostClient().readFileBytes({ requestId, folderPath, filePath, version, size })
    },
    cancelReadStream(requestId: string): void {
      getHostClient().cancelFileRead(requestId)
    },
    onReadProgress(handler: (event: FileReadProgress) => void): Promise<Unsubscribe> {
      return getHostClient().subscribe('file-read-progress', handler)
    },
    /** One directory as the explorer renders it. `dirPath` '' is the folder root. */
    readDir(folderPath: string, dirPath: string, showHidden: boolean): Promise<ExplorerDirEntry[]> {
      return call<ExplorerDirEntry[]>('files_read_dir', { folderPath, dirPath, showHidden })
    },
    /** Flat searchable path list for Quick Open and the sidebar filter. */
    listPaths(folderPath: string, showHidden: boolean): Promise<ExplorerPathList> {
      return call<ExplorerPathList>('files_list_paths', { folderPath, showHidden })
    },
    /** This stream watches one entry without claiming, focusing, or saving its parent. */
    async watch(folderPath: string, filePath: string, signal: AbortSignal, onChanged: () => void): Promise<void> {
      signal.throwIfAborted()
      const watch = getHostClient().watchFile({ folderPath, filePath }, { onChanged })
      const stop = () => watch.dispose()
      signal.addEventListener('abort', stop, { once: true })
      try {
        await watch.ready
      } catch (error) {
        signal.removeEventListener('abort', stop)
        stop()
        throw error
      }
    },
    /** Watch exactly the directories currently rendered. */
    watchDirs(folderPath: string, dirs: string[]): Promise<void> {
      return getHostClient().watchDirs(folderPath, dirs)
    },
    onChanged(handler: (event: FilesChangedEvent) => void): Promise<Unsubscribe> {
      return getHostClient().subscribe('files-changed', handler)
    },
    onPathChanged(handler: (event: FilePathChangedPayload) => void): Promise<Unsubscribe> {
      return getHostClient().subscribe('file-path-changed', handler)
    },
    onDeleted(handler: (event: FileDeletedPayload) => void): Promise<Unsubscribe> {
      return getHostClient().subscribe('file-deleted', handler)
    },
    /**
     * File text plus the version of the bytes read, for conflict-checked writes.
     * Files over 16 MiB reject with `{ kind: 'tooLarge', size, limit }`; those stream.
     */
    read(folderPath: string, filePath: string): Promise<FileContent> {
      return call<FileContent>('file_read', { folderPath, filePath })
    },
    /**
     * `expectedVersion` is the version the caller last read; a mismatch rejects
     * the write with a `conflict` error carrying the on-disk version. `null`
     * overwrites whatever is there. Resolves with the written content's version.
     */
    write(
      folderPath: string,
      filePath: string,
      content: string,
      expectedVersion: string | null = null
    ): Promise<string> {
      return call<string>('file_write', { folderPath, filePath, content, expectedVersion })
    },
    createDir(folderPath: string, dirPath: string): Promise<void> {
      return call<void>('file_create_dir', { folderPath, dirPath })
    },
    rename(folderPath: string, oldPath: string, newPath: string): Promise<void> {
      return call<void>('file_rename', { folderPath, oldPath, newPath })
    },
    delete(folderPath: string, filePath: string, permanent = false): Promise<void> {
      return call<void>('file_delete', { folderPath, filePath, permanent })
    },
    paste(
      folderPath: string,
      targetDir: string,
      op: 'copy' | 'cut',
      sources: string[],
      collisionPolicy: 'auto_rename' | 'replace' | 'skip' | 'rename' | 'error' = 'auto_rename',
      renameMap?: Record<string, string>,
      permanent = false
    ): Promise<FilePasteMapping[]> {
      return call<FilePasteMapping[]>('file_paste', {
        folderPath,
        targetDir,
        op,
        sources,
        collisionPolicy,
        renameMap: renameMap ?? null,
        permanent
      })
    },
    pasteCollisions(folderPath: string, targetDir: string, sources: string[]): Promise<FilePasteCollision[]> {
      return call<FilePasteCollision[]>('file_paste_collisions', {
        folderPath,
        targetDir,
        sources
      })
    }
  },

  nix: {
    onChanged(handler: (event: { folderPath: string }) => void): Promise<Unsubscribe> {
      return getHostClient().subscribe('nix-changed', handler)
    },
    detect(folderPath: string): Promise<NixDetection> {
      return call<NixDetection>('nix_detect', { folderPath })
    },
    select(folderPath: string, nixFile: string): Promise<NixEnvRecord> {
      return call<NixEnvRecord>('nix_select', { folderPath, nixFile })
    },
    evaluate(folderPath: string): Promise<NixEnvRecord> {
      return call<NixEnvRecord>('nix_evaluate', { folderPath })
    },
    clear(folderPath: string): Promise<void> {
      return call<void>('nix_clear', { folderPath })
    },
    lint(folderPath: string, filePath: string): Promise<NixDiagnostic[]> {
      return call<NixDiagnostic[]>('nix_lint', { folderPath, filePath })
    }
  },

  axo: {
    models(folderPath?: string | null): Promise<ChatModel[]> {
      return callOnHost('axo_models', folderPath)
    },
    providers(scopeFolder: string | null = null, folderPath?: string | null): Promise<AxoProvidersPayload> {
      return callOnHost('axo_providers', folderPath, { scopeFolder })
    },
    setProviderKey(
      provider: string,
      key: string,
      scopeFolder: string | null = null,
      folderPath?: string | null
    ): Promise<void> {
      return callOnHost('axo_provider_set_key', folderPath, { provider, key, scopeFolder })
    },
    removeProvider(provider: string, scopeFolder: string | null = null, folderPath?: string | null): Promise<void> {
      return callOnHost('axo_provider_remove', folderPath, { provider, scopeFolder })
    },
    refreshModels(folderPath?: string | null): Promise<void> {
      return callOnHost('axo_models_refresh', folderPath)
    },
    /** Lists `provider`'s models again. */
    relistProvider(provider: string, folderPath?: string | null): Promise<void> {
      return callOnHost('axo_provider_relist', folderPath, { provider })
    },
    /** Every model of each provider, blocked or not, by provider id. */
    providerModels(providers: string[], folderPath?: string | null): Promise<Record<string, AxoProviderModel[]>> {
      return callOnHost('axo_provider_models', folderPath, { providers })
    },
    /** Ticks or unticks `target`, a provider id or a `provider/model` selector, in the global policy. */
    setModelPolicy(target: string, enabled: boolean, folderPath?: string | null): Promise<void> {
      return callOnHost('axo_model_policy_set', folderPath, { target, enabled })
    },
    /**
     * Adds or removes one regex in the global (`provider` null) or a provider's rules. Resolves
     * once saved and applied.
     */
    editModelPolicy(
      provider: string | null,
      side: AxoModelRuleSide,
      op: AxoModelRuleOp,
      pattern: string,
      folderPath?: string | null
    ): Promise<void> {
      return callOnHost('axo_model_policy_edit', folderPath, { provider, side, op, pattern })
    },
    /** Validates and counts `patterns` over `provider`'s model ids, or with `provider` null over the selectors of `providers`. */
    previewModelPolicy(
      provider: string | null,
      providers: string[],
      patterns: string[],
      folderPath?: string | null
    ): Promise<AxoModelRulePreview> {
      return callOnHost('axo_model_policy_preview', folderPath, { provider, providers, patterns })
    },
    usage(folderPath?: string | null): Promise<Record<string, AxoAccountUsage>> {
      return callOnHost('axo_usage', folderPath)
    },
    /** Asks the host for fresh usage reports from `providers`; resolves to the failures by provider id. */
    refreshUsage(providers: string[], folderPath?: string | null): Promise<Record<string, string>> {
      return callOnHost('axo_usage_refresh', folderPath, { providers })
    },
    onModelsChanged(handler: (event: { server: string | null }) => void): Promise<Unsubscribe> {
      return getHostClient().subscribe('models-changed', handler)
    },
    onUsageChanged(handler: (event: { server: string | null }) => void): Promise<Unsubscribe> {
      return getHostClient().subscribe('usage-changed', handler)
    },
    extensions(scopeFolder: string | null, folderPath?: string | null): Promise<AxoExtensions> {
      return callOnHost('axo_extensions_get', folderPath, { scopeFolder })
    },
    setExtensionsEnabled(enabled: AxoEnabledExtension[], folderPath?: string | null): Promise<void> {
      return callOnHost('axo_extensions_set_enabled', folderPath, { enabled })
    },
    setProjectExtensionsEnabled(
      scopeFolder: string,
      enabled: AxoEnabledExtension[],
      folderPath?: string | null
    ): Promise<void> {
      return callOnHost('axo_project_extensions_set_enabled', folderPath, { scopeFolder, enabled })
    },
    retryExtension(id: string, scopeFolder: string | null, folderPath?: string | null): Promise<void> {
      return callOnHost('axo_extension_retry', folderPath, { id, scopeFolder })
    },
    reloadExtension(id: string, scopeFolder: string | null, folderPath?: string | null): Promise<void> {
      return callOnHost('axo_extension_reload', folderPath, { id, scopeFolder })
    },
    installExtensionDependencies(id: string, scopeFolder: string | null, folderPath?: string | null): Promise<void> {
      return callOnHost('axo_extension_install_dependencies', folderPath, { id, scopeFolder })
    },
    inspectExtension(source: AxoExtensionSource, folderPath?: string | null): Promise<AxoExtensionStage> {
      return callOnHost('axo_extension_inspect', folderPath, { source })
    },
    discardExtensionStage(stageId: string, folderPath?: string | null): Promise<void> {
      return callOnHost('axo_extension_stage_discard', folderPath, { stageId })
    },
    installExtension(stageId: string, replaceOrigin: boolean, folderPath?: string | null): Promise<AxoInstallOutcome> {
      return callOnHost('axo_extension_install', folderPath, { stageId, replaceOrigin })
    },
    rollbackExtension(id: string, folderPath?: string | null): Promise<void> {
      return callOnHost('axo_extension_rollback', folderPath, { id })
    },
    uninstallExtension(id: string, deleteData: boolean, folderPath?: string | null): Promise<void> {
      return callOnHost('axo_extension_uninstall', folderPath, { id, deleteData })
    },
    extensionsMemory(scopeFolder: string | null, folderPath?: string | null): Promise<AxoRunnerMemory[]> {
      return callOnHost('axo_extensions_memory', folderPath, { scopeFolder })
    },
    checkExtensionsBun(folderPath?: string | null): Promise<void> {
      return callOnHost('axo_extensions_check_bun', folderPath)
    },
    onExtensionsChanged(handler: (event: { server: string | null }) => void): Promise<Unsubscribe> {
      return getHostClient().subscribe('extensions-changed', handler)
    },
    onExtensionStopped(
      handler: (event: {
        server: string | null
        id: string
        folder: string | null
        problem: AxoExtensionProblem
      }) => void
    ): Promise<Unsubscribe> {
      return getHostClient().subscribe('extension-stopped', handler)
    },
    loginStart(
      provider: string,
      scopeFolder: string | null = null,
      folderPath?: string | null
    ): Promise<AxoLoginStarted> {
      return callOnHost('axo_login_start', folderPath, { provider, scopeFolder })
    },
    piSignInOptions(folderPath?: string | null): Promise<AxoPiSignInOption[]> {
      return callOnHost('axo_pi_sign_in_options', folderPath)
    },
    piSignInStart(provider: string, method: AxoPiMethod, folderPath?: string | null): Promise<AxoLoginStarted> {
      return callOnHost('axo_pi_sign_in_start', folderPath, { provider, method })
    },
    updateAgy(folderPath?: string | null): Promise<AxoAgyStatus> {
      return callOnHost('axo_agy_update', folderPath)
    },
    loginSubmit(loginId: string, questionId: number, answer: string, folderPath?: string | null): Promise<void> {
      return callOnHost('axo_login_submit', folderPath, { loginId, questionId, answer })
    },
    loginStatus(loginId: string, folderPath?: string | null): Promise<AxoLoginStatus> {
      return callOnHost('axo_login_status', folderPath, { loginId })
    },
    loginCancel(loginId: string, folderPath?: string | null): Promise<void> {
      return callOnHost('axo_login_cancel', folderPath, { loginId })
    },
    keywords(folderPath?: string | null): Promise<AxoKeywordInfo[]> {
      return callOnHost('axo_keywords', folderPath)
    },
    webToolsStatus(folderPath?: string | null): Promise<AxoWebToolsStatusPayload> {
      return callOnHost('axo_web_tools_status', folderPath)
    },
    setSearchKey(provider: string, key: string, folderPath?: string | null): Promise<void> {
      return callOnHost('axo_search_key_set', folderPath, { provider, key })
    },
    removeSearchKey(provider: string, folderPath?: string | null): Promise<void> {
      return callOnHost('axo_search_key_remove', folderPath, { provider })
    },
    refreshDocs(source: string | null, folderPath?: string | null): Promise<void> {
      return callOnHost('axo_docs_refresh', folderPath, { source })
    },
    removeDocs(source: string | null, folderPath?: string | null): Promise<void> {
      return callOnHost('axo_docs_remove', folderPath, { source })
    }
  },

  memory: {
    status(folderPath?: string | null): Promise<MemoryStatus> {
      return callOnHost('memory_status', folderPath)
    },
    retryDownload(folderPath?: string | null): Promise<void> {
      return callOnHost('memory_retry_download', folderPath)
    },
    ensureBank(name: string, folderPath?: string | null): Promise<string> {
      return callOnHost('memory_ensure_bank', folderPath, { name })
    },
    captures(query: MemoryCaptureQuery, folderPath?: string | null): Promise<MemoryCaptureRun[]> {
      return callOnHost('memory_captures', folderPath, { query })
    },
    revertFact(factId: number, folderPath?: string | null): Promise<MemoryCaptureRun> {
      return callOnHost('memory_capture_revert', folderPath, { factId })
    },
    /** The active bank name for a folder; `null` when memory is off for it. */
    folder(folderPath: string): Promise<string | null> {
      return call('memory_folder', { scopeFolder: folderPath })
    },
    onCaptureChanged(
      handler: (event: { server: string | null; capture: MemoryCaptureRun; notify: boolean }) => void
    ): Promise<Unsubscribe> {
      return getHostClient().subscribe('memory-capture-changed', handler)
    }
  },

  /** Always this desktop's predictor: typed text never leaves the machine. */
  predict: {
    /** `before` and `after` come from the one run of typed text holding the caret. */
    complete(before: string, after: string): Promise<PredictSuggestion | null> {
      return call('predict_complete', { before, after })
    },
    status(): Promise<PredictStatus> {
      return call('predict_status')
    },
    /** Forgets everything learned. */
    reset(): Promise<void> {
      return call('predict_reset')
    },
    /** Imports past user prompts from local Axo chat history; returns prompt count. */
    seed(): Promise<number> {
      return call('predict_seed')
    }
  },

  settings: {
    setMemory(settings: MemorySettings, folderPath?: string): Promise<MemorySettings> {
      return callOnHost<MemorySettings>('settings_set_memory', folderPath, { settings })
    },
    setPredict(settings: PredictSettings): Promise<PredictSettings> {
      return call('settings_set_predict', { settings })
    },
    setSharing(settings: ShareSettings): Promise<ShareSettings> {
      return call('settings_set_sharing', { settings })
    },
    setAxo(patch: Record<string, unknown>, folderPath?: string): Promise<AxoSettings> {
      return callOnHost('settings_set_axo', folderPath, { patch })
    },
    // Resolved global settings for the host that owns `folderPath`, without project overrides.
    get(folderPath?: string): Promise<SettingsPayload> {
      return callOnHost<SettingsPayload>('settings_get', folderPath)
    },
    getEffective(folderPath?: string): Promise<EffectiveSettingsPayload> {
      return call<EffectiveSettingsPayload>('settings_get_effective', { folderPath: folderPath ?? null })
    },
    createGlobalFile(): Promise<SettingsFileResult> {
      return call('settings_create_global_file')
    },
    createModelsFile(): Promise<SettingsFileResult> {
      return call('axo_create_models_file')
    },
    openFolderFile(folderPath: string): Promise<SettingsFileResult> {
      return call<SettingsFileResult>('settings_open_folder_file', { folderPath })
    },
    onChanged(handler: (event: SettingsChangedEvent) => void): Promise<Unsubscribe> {
      return getHostClient().subscribe('settings-changed', handler)
    },
    setWindow(settings: WindowSettings): Promise<WindowSettings> {
      return call<WindowSettings>('settings_set_window', { settings })
    },
    setTypography(settings: TypographySettings): Promise<TypographySettings> {
      return call<TypographySettings>('settings_set_typography', { settings })
    },
    setNix(settings: NixSettings, folderPath?: string): Promise<NixSettings> {
      return callOnHost<NixSettings>('settings_set_nix', folderPath, { settings })
    },
    setFormatting(formatting: FormattingSettings, folderPath?: string): Promise<FormattingSettings> {
      return callOnHost<FormattingSettings>('settings_set_formatting', folderPath, { formatting })
    },
    setShellConfig(config: ShellConfig, folderPath?: string): Promise<ShellConfig> {
      return callOnHost<ShellConfig>('settings_set_shell_config', folderPath, { config })
    }
  },

  shortcuts: {
    createGlobalFile(): Promise<SettingsFileResult> {
      return call('shortcuts_create_global_file')
    },
    getGlobal(): Promise<ShortcutsFilePayload> {
      return call<ShortcutsFilePayload>('shortcuts_get_global')
    },
    setGlobal(value: unknown): Promise<ShortcutsFilePayload> {
      return call<ShortcutsFilePayload>('shortcuts_set_global', { value })
    }
  },

  theme: {
    createGlobalFile(): Promise<SettingsFileResult> {
      return call('theme_create_global_file')
    },
    getGlobal(): Promise<ThemeFilePayload> {
      return call<ThemeFilePayload>('theme_get_global')
    },
    setGlobal(theme: ThemeFile): Promise<ThemeFilePayload> {
      return call<ThemeFilePayload>('theme_set_global', { theme })
    },
    onChanged(handler: (payload: ThemeFilePayload) => void): Promise<Unsubscribe> {
      return getHostClient().subscribe('theme-changed', handler)
    }
  },

  backgrounds: {
    list(): Promise<BackgroundEntry[]> {
      return call<BackgroundEntry[]>('backgrounds_list')
    },
    read(id: string): Promise<BackgroundContent> {
      return call<BackgroundContent>('backgrounds_read', { id })
    },
    ensureDir(): Promise<SettingsFileResult> {
      return call<SettingsFileResult>('backgrounds_ensure_dir')
    },
    onChanged(handler: () => void): Promise<Unsubscribe> {
      return getHostClient().subscribe('backgrounds-changed', handler)
    }
  },

  integrations: {
    getCatalog(folderPath?: string | null): Promise<IntegrationCatalog> {
      return callOnHost<IntegrationCatalog>('integrations_get_catalog', folderPath)
    },
    getGrammars(folderPath?: string | null): Promise<IntegrationGrammar[]> {
      return callOnHost<IntegrationGrammar[]>('integrations_get_grammars', folderPath)
    },
    reload(folderPath?: string | null): Promise<void> {
      return callOnHost<void>('integrations_reload', folderPath)
    }
  },

  environment: {
    reload(folderPath?: string | null): Promise<void> {
      return callOnHost<void>('environment_reload', folderPath)
    }
  },

  configSchemas: {
    list(folderPath?: string | null): Promise<ConfigSchemaEntry[]> {
      return callOnHost<ConfigSchemaEntry[]>('config_schemas_list', folderPath)
    }
  },

  notes: {
    onChanged(handler: (event: { folderPath: string }) => void): Promise<Unsubscribe> {
      return getHostClient().subscribe('notes-changed', handler)
    },
    list(folderPath: string): Promise<Note[]> {
      return call<Note[]>('notes_list', { folderPath })
    },
    save(folderPath: string, input: NoteInput): Promise<NoteSaved> {
      return call<NoteSaved>('notes_save', { folderPath, input })
    },
    archive(folderPath: string, noteId: string, archived: boolean): Promise<void> {
      return call<void>('notes_archive', { folderPath, noteId, archived })
    },
    delete(folderPath: string, noteId: string): Promise<NoteDeleted> {
      return call<NoteDeleted>('notes_delete', { folderPath, noteId })
    },
    /** The checked project-relative path of an existing note's attachment file. */
    resolveAttachment(folderPath: string, noteId: string, name: string): Promise<string> {
      return call<string>('notes_resolve_attachment', { folderPath, noteId, name })
    },
    renameTag(folderPath: string, from: string, to: string | null): Promise<void> {
      return call<void>('notes_rename_tag', { folderPath, from, to })
    }
  },

  tasks: {
    onChanged(handler: (folderPath: string) => void): Promise<Unsubscribe> {
      return getHostClient().subscribe('tasks-changed', handler)
    },
    /** Return the parsed task list for a folder. Empty array when no `.axome/tasks.jsonc` exists. */
    list(folderPath: string): Promise<TaskDefinition[]> {
      return call<TaskDefinition[]>('tasks_list', { folderPath })
    },
    start(params: TaskStartParams, sinks: PtySinks): PtyStreamHandle {
      return getHostClient().startTask(params, sinks)
    }
  },

  formatting: {
    format(folderPath: string, filePath: string, formatterId: string, content: string): Promise<string> {
      return call<string>('formatting_format', { folderPath, filePath, formatterId, content })
    },
    listFormatters(folderPath?: string | null): Promise<FormatterStatus[]> {
      return call<FormatterStatus[]>('formatting_list_formatters', { folderPath: folderPath ?? null })
    }
  },

  lsp: {
    listServers(folderPath?: string): Promise<LspServerSettingsEntry[]> {
      return call<LspServerSettingsEntry[]>('lsp_list_servers', {
        folderPath: folderPath ?? null
      })
    },
    setServerConfig(config: LspServerConfig, folderPath?: string): Promise<LspServerConfig> {
      return callOnHost<LspServerConfig>('lsp_set_server_config', folderPath, { config })
    },
    start(
      sessionId: string,
      folderPath: string,
      serverDefinitionId: string,
      rootPath: string,
      sinks: LspSinks
    ): StreamHandle<void> {
      return getHostClient().startLsp({ sessionId, folderPath, serverDefinitionId, rootPath }, sinks)
    },
    send(sessionId: string, messageJson: string): Promise<void> {
      return getHostClient().sendLsp(sessionId, messageJson)
    },
    stop(sessionId: string): Promise<void> {
      return getHostClient().stopLsp(sessionId)
    }
  },

  share: {
    onChanged(handler: (server: string | null) => void): Promise<Unsubscribe> {
      return getHostClient().subscribe<{ server: string | null }>('shares-changed', ({ server }) => handler(server))
    },
    hosts(machineHost?: string | null): Promise<ShareHost[]> {
      return callOnMachine<ShareHost[]>('share_hosts_list', machineHost)
    },
    hostsStatus(machineHost?: string | null): Promise<ShareHostStatus[]> {
      return callOnMachine<ShareHostStatus[]>('share_hosts_status', machineHost)
    },
    pairHost(link: string, name: string, shareWithFleet: boolean): Promise<ShareHost> {
      return call<ShareHost>('share_host_pair', { link, name, shareWithFleet })
    },
    removeHost(id: string): Promise<void> {
      return call<void>('share_host_remove', { id })
    },
    setDefaultHost(id: string): Promise<void> {
      return call<void>('share_host_set_default', { id })
    },
    testHost(id: string): Promise<ShareHostStatus> {
      return call<ShareHostStatus>('share_host_test', { id })
    },
    list(hostId?: string | null, machineHost?: string | null): Promise<ArtifactSummary[]> {
      return callOnMachine<ArtifactSummary[]>('share_artifacts_list', machineHost, { hostId: hostId ?? null })
    },
    inspect(hostId: string, id: string, machineHost?: string | null): Promise<ArtifactDetail> {
      return callOnMachine<ArtifactDetail>('share_artifact_inspect', machineHost, { hostId, id })
    },
    download(hostId: string, id: string, destination: string, machineHost?: string | null): Promise<string> {
      return callOnMachine<string>('share_artifact_download', machineHost, { hostId, id, destination })
    },
    update(
      hostId: string,
      id: string,
      patch: {
        title?: string | null
        newSlug?: string | null
        expiry?: ArtifactExpiry | null
        lockCspSelfContained?: boolean
      },
      machineHost?: string | null
    ): Promise<ArtifactDetail> {
      return callOnMachine<ArtifactDetail>('share_artifact_update', machineHost, {
        hostId,
        id,
        title: patch.title ?? null,
        newSlug: patch.newSlug ?? null,
        expiry: patch.expiry ?? null,
        lockCspSelfContained: patch.lockCspSelfContained ?? false
      })
    },
    setPassword(
      hostId: string,
      id: string,
      password: string | null,
      machineHost?: string | null
    ): Promise<ArtifactDetail> {
      return callOnMachine<ArtifactDetail>('share_artifact_set_password', machineHost, { hostId, id, password })
    },
    rollback(hostId: string, id: string, version: number, machineHost?: string | null): Promise<ArtifactDetail> {
      return callOnMachine<ArtifactDetail>('share_artifact_rollback', machineHost, { hostId, id, version })
    },
    dropVersion(hostId: string, id: string, version: number, machineHost?: string | null): Promise<ArtifactDetail> {
      return callOnMachine<ArtifactDetail>('share_artifact_drop_version', machineHost, { hostId, id, version })
    },
    revoke(hostId: string, id: string, machineHost?: string | null): Promise<void> {
      return callOnMachine<void>('share_artifact_revoke', machineHost, { hostId, id })
    },
    revokeAll(hostId: string, machineHost?: string | null): Promise<number> {
      return callOnMachine<number>('share_artifact_revoke_all', machineHost, { hostId })
    }
  },

  browser: {
    syncTheme(theme: BrowserThemeSync, host: string | null = null): Promise<void> {
      return getHostClient().rpc<void>('browser_sync_theme', { theme }, host)
    },
    onPresented(handler: (event: BrowserPresentedEvent) => void): Promise<Unsubscribe> {
      return getHostClient().subscribe('browser-presented', handler)
    }
  }
}
