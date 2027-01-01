use serde::{Deserialize, Serialize};

/// Protocol version selected during the QUIC TLS handshake. Bump on any
/// wire-incompatible change once released; there is no negotiation.
pub const ALPN: &[u8] = b"axome/2";
/// Maximum encoded `Open` frame body accepted before a connection is paired,
/// and the ceiling every non-RPC open is written with: pairing metadata,
/// stream ids, and cursors are tiny, so an unauthenticated peer can never
/// make the daemon allocate more than this.
pub const MAX_REQUEST_FRAME_BYTES: usize = 64 * 1024;
/// Maximum JSON or raw frame body.
pub const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;
/// Whole-file read/write ceiling, local and remote alike, well below the
/// response frame ceiling; larger files stream in chunks after approval.
pub const MAX_WHOLE_FILE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_STREAM_FILE_BYTES: usize = 256 * 1024 * 1024;
pub const MAX_FILE_CHUNK_BYTES: usize = 1024 * 1024;
pub const MAX_CHAT_ARCHIVE_BYTES: u64 = 1 << 30;
/// One events stream, PTY streams, and concurrent RPC streams.
pub const MAX_STREAMS_PER_CONNECTION: u32 = 256;

/// Cursor for independently replaying terminal bytes and lifecycle events.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PtyCursor {
    /// Identifies one process's transcript, even when a client reuses its run ID.
    pub incarnation: Option<uuid::Uuid>,
    /// Total output bytes already consumed.
    pub output_offset: u64,
    /// Highest lifecycle event sequence already consumed.
    pub event_sequence: u64,
}

impl PtyCursor {
    /// Reset to the retained window if the renderer cannot continue from its cursor.
    pub fn resync(self, end: Self, output_start: u64) -> Option<(Self, u64)> {
        let same_history = self.incarnation == end.incarnation
            && self.output_offset <= end.output_offset
            && self.event_sequence <= end.event_sequence;
        if same_history && self.output_offset >= output_start {
            return None;
        }
        let lost_bytes = if same_history {
            output_start - self.output_offset
        } else {
            output_start
        };
        Some((
            Self {
                output_offset: output_start,
                event_sequence: 0,
                ..end
            },
            lost_bytes,
        ))
    }
}

/// Whether a run can still be attached, and its exit state when known.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct RunStatus {
    pub live: bool,
    /// `None` means no completed run is retained; `Some(None)` means it exited
    /// without a code; `Some(Some(code))` carries its exit code.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_exit"
    )]
    pub exited: Option<Option<i32>>,
}

fn deserialize_exit<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<i32>>, D::Error> {
    Option::<i32>::deserialize(deserializer).map(Some)
}

/// Invoke a callback macro with every RPC operation.
///
/// Callback rows have this grammar:
/// `#[route(key)] [#[authority(level)]] Variant => method(arg: Type, ...) -> ReturnType;`.
///
/// The optional authority names who may call the row; without it, any paired
/// client may. `local`: only clients on the destination's computer.
/// `unpaired`: also a machine that has not paired yet.
/// `share_host`: only a paired `axome-share` host syncing coordinator policy.
///
/// The envelope selects the destination. The route key says which handler
/// the destination's dispatch generates; it supports exactly these:
/// - `host`: runs on the host as is, claiming nothing.
/// - `folder_path`, `path`: claims the folder that argument names for the
///   call, then runs on the host.
/// - `opt_folder_path`: claims `folder_path` when present; `None` means host-wide.
/// - `document`: document I/O under `folder_path`, admitted without a claim.
/// - `unclaimed`: checks the first argument is an absolute path, then runs
///   on the host without claiming a folder (e.g. browsing or stopping a chat).
/// - `manual`: the handler is written by hand.
#[macro_export]
macro_rules! axome_rpc_ops {
    ($callback:ident) => {
        $callback! {
            #[route(host)]
            AppStateGet => app_state_get(key: String) -> Option<String>;
            #[route(host)]
            AppStatePut => app_state_put(key: String, value_json: String) -> ();
            #[route(manual)]
            AppRuntimeInfo => app_runtime_info() -> $crate::app::AppRuntimeInfo;
            #[route(unclaimed)]
            ShellListPreview => shell_list_preview(folder_path: String) -> $crate::shell::ShellListing;
            #[route(host)]
            ActiveWorkList => active_work_list() -> $crate::active_work::ActiveWorkSnapshot;
            #[route(manual)]
            FolderClaim => folder_claim(folder_path: String) -> ();
            #[route(manual)]
            FolderRelease => folder_release(folder_path: String) -> ();
            #[route(unclaimed)]
            FolderEnv => folder_env(folder_path: String) -> std::collections::HashMap<String, String>;
            #[route(unclaimed)]
            FolderPathRoot => folder_path_root(path: String) -> $crate::folder::PathRoot;
            #[route(host)]
            FolderHome => folder_home() -> String;
            #[route(host)]
            FolderWorkingDirectory => folder_working_directory() -> String;
            #[route(host)]
            ShellList => shell_list() -> $crate::shell::ShellListing;
            #[route(host)]
            IntegrationsGetCatalog => integrations_get_catalog() -> $crate::integrations::IntegrationCatalog;
            #[route(host)]
            IntegrationsGetGrammars => integrations_get_grammars() -> Vec<$crate::integrations::IntegrationGrammar>;
            #[route(host)]
            IntegrationsReload => integrations_reload() -> ();
            #[route(host)]
            EnvironmentReload => environment_reload() -> ();
            #[route(host)] #[authority(local)]
            EnvironmentAdopt => environment_adopt(vars: std::collections::HashMap<String, String>) -> ();
            #[route(manual)]
            MachinesList => machines_list() -> Vec<$crate::machines::Machine>;
            #[route(manual)] #[authority(local)]
            MachinePair => machine_pair(link: String, name: String, replace: bool) -> $crate::machines::Machine;
            #[route(manual)] #[authority(local)]
            MachineRename => machine_rename(id: String, name: String) -> ();
            #[route(manual)] #[authority(local)]
            MachineRemove => machine_remove(id: String) -> ();
            #[route(manual)] #[authority(local)]
            DevicesList => devices_list() -> Vec<$crate::machines::PairedDevice>;
            #[route(manual)] #[authority(local)]
            DeviceRemove => device_remove(id: String) -> ();
            #[route(manual)] #[authority(local)]
            ServiceQuit => service_quit() -> ();
            #[route(manual)] #[authority(local)]
            ServerConfigGet => server_config_get() -> $crate::server_config::ServerConfigView;
            #[route(manual)] #[authority(local)]
            ServerConfigSetNetwork => server_config_set_network(enabled: bool) -> $crate::server_config::ServerConfigView;
            #[route(manual)] #[authority(local)]
            ServerConfigSetCoordinator => server_config_set_coordinator(enabled: bool) -> $crate::server_config::ServerConfigView;
            #[route(manual)] #[authority(local)]
            ServerConfigSetRelay => server_config_set_relay(relay: $crate::server_config::RelayConfig) -> $crate::server_config::ServerConfigView;
            #[route(manual)] #[authority(local)]
            ServerConfigRemoveRelay => server_config_remove_relay(url: String) -> $crate::server_config::ServerConfigView;
            #[route(manual)] #[authority(local)]
            ServerConfigProbeRelay => server_config_probe_relay(url: String) -> $crate::server_config::RelayProbe;
            #[route(manual)] #[authority(local)]
            PairingCreate => pairing_create(host: Option<String>, join: bool) -> String;
            #[route(manual)] #[authority(local)]
            MembershipGet => membership_get() -> Option<$crate::machines::Membership>;
            #[route(manual)] #[authority(local)]
            MembershipLeave => membership_leave() -> ();
            #[route(manual)] #[authority(local)]
            MembersList => members_list() -> Vec<$crate::machines::Member>;
            #[route(manual)] #[authority(local)]
            MemberRemove => member_remove(id: String) -> ();
            #[route(manual)] #[authority(share_host)]
            SharePublishersSync => share_publishers_sync() -> Vec<String>;
            #[route(manual)] #[authority(local)]
            ShareHostPair => share_host_pair(link: String, name: String, share_with_fleet: bool) -> $crate::share::ShareHost;
            #[route(manual)] #[authority(local)]
            ShareHostRemove => share_host_remove(id: String) -> ();
            #[route(manual)] #[authority(local)]
            ShareHostSetDefault => share_host_set_default(id: String) -> ();
            #[route(host)]
            ShareHostsList => share_hosts_list() -> Vec<$crate::share::ShareHost>;
            #[route(host)]
            ShareHostsStatus => share_hosts_status() -> Vec<$crate::share::ShareHostStatus>;
            #[route(host)]
            ShareHostTest => share_host_test(id: String) -> $crate::share::ShareHostStatus;
            #[route(host)]
            ShareArtifactsList => share_artifacts_list(host_id: Option<String>) -> Vec<$crate::share::ArtifactSummary>;
            #[route(host)]
            ShareArtifactInspect => share_artifact_inspect(host_id: String, id: String) -> $crate::share::ArtifactDetail;
            #[route(manual)] #[authority(local)]
            ShareArtifactDownload => share_artifact_download(host_id: String, id: String, destination: String) -> String;
            #[route(host)]
            ShareArtifactUpdate => share_artifact_update(
                host_id: String,
                id: String,
                title: Option<String>,
                new_slug: Option<String>,
                expiry: Option<$crate::share::ArtifactExpiry>,
                lock_csp_self_contained: bool,
            ) -> $crate::share::ArtifactDetail;
            #[route(host)]
            ShareArtifactSetPassword => share_artifact_set_password(
                host_id: String,
                id: String,
                password: Option<String>,
            ) -> $crate::share::ArtifactDetail;
            #[route(host)]
            ShareArtifactRollback => share_artifact_rollback(
                host_id: String,
                id: String,
                version: u32,
            ) -> $crate::share::ArtifactDetail;
            #[route(host)]
            ShareArtifactDropVersion => share_artifact_drop_version(
                host_id: String,
                id: String,
                version: u32,
            ) -> $crate::share::ArtifactDetail;
            #[route(host)]
            ShareArtifactRevoke => share_artifact_revoke(host_id: String, id: String) -> ();
            #[route(host)]
            ShareArtifactRevokeAll => share_artifact_revoke_all(host_id: String) -> u32;
            #[route(host)]
            SettingsCreateGlobalFile => settings_create_global_file() -> $crate::settings::SettingsFileResult;
            #[route(host)]
            AxoCreateModelsFile => axo_create_models_file() -> $crate::settings::SettingsFileResult;
            #[route(host)]
            ShortcutsCreateGlobalFile => shortcuts_create_global_file() -> $crate::settings::SettingsFileResult;
            #[route(host)]
            ThemeCreateGlobalFile => theme_create_global_file() -> $crate::settings::SettingsFileResult;
            #[route(host)]
            ConfigSchemasList => config_schemas_list() -> Vec<$crate::config_schemas::ConfigSchemaEntry>;
            #[route(host)]
            SettingsSetWindow => settings_set_window(settings: $crate::settings::WindowSettings) -> $crate::settings::WindowSettings;
            #[route(host)]
            SettingsSetTypography => settings_set_typography(settings: $crate::settings::TypographySettings) -> $crate::settings::TypographySettings;
            #[route(host)]
            ShortcutsGetGlobal => shortcuts_get_global() -> $crate::settings::ShortcutsFilePayload;
            #[route(host)]
            ShortcutsSetGlobal => shortcuts_set_global(value: serde_json::Value) -> $crate::settings::ShortcutsFilePayload;
            #[route(host)]
            ThemeGetGlobal => theme_get_global() -> $crate::settings::ThemeFilePayload;
            #[route(host)]
            ThemeSetGlobal => theme_set_global(theme: $crate::settings::ThemeFile) -> $crate::settings::ThemeFilePayload;
            #[route(host)]
            BackgroundsList => backgrounds_list() -> Vec<$crate::settings::BackgroundEntry>;
            #[route(host)]
            BackgroundsRead => backgrounds_read(id: String) -> $crate::settings::BackgroundContent;
            #[route(host)]
            BackgroundsEnsureDir => backgrounds_ensure_dir() -> $crate::settings::SettingsFileResult;
            #[route(folder_path)]
            FilesReadDir => files_read_dir(
                folder_path: String,
                dir_path: String,
                show_hidden: bool,
            ) -> Vec<$crate::files::DirEntry>;
            #[route(document)]
            FileRead => file_read(
                folder_path: String,
                file_path: String,
            ) -> $crate::files::FileContent;
            #[route(document)]
            FileStat => file_stat(
                folder_path: String,
                file_path: String,
            ) -> $crate::files::FileStat;
            #[route(manual)]
            FileWrite => file_write(
                folder_path: String,
                file_path: String,
                content: String,
                expected_version: Option<String>,
            ) -> String;
            #[route(folder_path)]
            FileCreateDir => file_create_dir(
                folder_path: String,
                dir_path: String,
            ) -> ();
            #[route(folder_path)]
            FileRename => file_rename(
                folder_path: String,
                old_path: String,
                new_path: String,
            ) -> ();
            #[route(folder_path)]
            FilePaste => file_paste(
                folder_path: String,
                target_dir: String,
                op: String,
                sources: Vec<String>,
                collision_policy: String,
                rename_map: Option<std::collections::HashMap<String, String>>,
                permanent: bool,
            ) -> Vec<$crate::files::FilePasteMapping>;
            #[route(folder_path)]
            FilePasteCollisions => file_paste_collisions(
                folder_path: String,
                target_dir: String,
                sources: Vec<String>,
            ) -> Vec<$crate::files::FilePasteCollision>;
            #[route(folder_path)]
            FileDelete => file_delete(
                folder_path: String,
                file_path: String,
                permanent: bool,
            ) -> ();
            #[route(folder_path)]
            FilesListPaths => files_list_paths(
                folder_path: String,
                show_hidden: bool,
            ) -> $crate::files::PathList;
            #[route(path)]
            GitGetSummary => git_get_summary(
                path: String,
            ) -> $crate::git::GitSummary;
            #[route(unclaimed)]
            GitGetBrief => git_get_brief(
                path: String,
            ) -> $crate::git::GitBrief;
            #[route(unclaimed)]
            FolderResolve => folder_resolve(
                path: String,
            ) -> $crate::folder::FolderInfo;
            #[route(unclaimed)]
            FolderListEntries => folder_list_entries(
                path: String,
                show_hidden: bool,
            ) -> Vec<$crate::folder::FolderEntry>;
            #[route(manual)]
            FilesWatchDirs => files_watch_dirs(
                folder_path: String,
                dirs: Vec<String>,
            ) -> ();
            #[route(manual)]
            GitWatch => git_watch(
                folder_path: String,
            ) -> ();
            #[route(path)]
            GitGetCommitDetail => git_get_commit_detail(
                path: String,
                hash: String,
            ) -> Option<$crate::git::CommitDetail>;
            #[route(path)]
            DiffGetFile => diff_get_file(
                path: String,
                source: $crate::file_diff::DiffSource,
                file_path: String,
                old_path: Option<String>,
                status: $crate::file_diff::GitStatus,
            ) -> $crate::git::DiffFileContent;
            #[route(path)]
            DiffGetPatch => diff_get_patch(
                path: String,
                source: $crate::file_diff::DiffSource,
                pathspecs: Vec<String>,
            ) -> Vec<$crate::file_diff::DiffFilePatch>;
            #[route(path)]
            GitGetGraph => git_get_graph(
                path: String,
                limit: usize,
            ) -> Vec<$crate::git::GraphCommit>;
            #[route(path)]
            GitGetBranchCommits => git_get_branch_commits(
                path: String,
                branch: String,
                limit: usize,
            ) -> Vec<$crate::git::GraphCommit>;
            #[route(path)]
            GitPaths => git_paths(
                path: String,
                op: $crate::git::GitPathsOp,
            ) -> ();
            #[route(path)]
            GitGetFullPatch => git_get_full_patch(
                path: String,
            ) -> Option<String>;
            #[route(path)]
            GitGetPathPatch => git_get_path_patch(
                path: String,
                files: Vec<String>,
                staged: Option<bool>,
            ) -> Option<String>;
            #[route(folder_path)]
            GitGetQuickDiffData => git_get_quick_diff_data(
                folder_path: String,
                file_path: String,
            ) -> $crate::git::GitQuickDiffData;
            #[route(folder_path)]
            GitStageFileContent => git_stage_file_content(
                folder_path: String,
                file_path: String,
                content: Option<String>,
            ) -> ();
            #[route(path)]
            GitCommit => git_commit(
                path: String,
                message: String,
                options: $crate::git::GitCommitOptions,
            ) -> String;
            #[route(path)]
            GitUndoLastCommit => git_undo_last_commit(
                path: String,
            ) -> String;
            #[route(path)]
            GitRemote => git_remote(
                path: String,
                op: $crate::git::GitRemoteOp,
            ) -> ();
            #[route(path)]
            GitStash => git_stash(
                path: String,
                op: $crate::git::GitStashOp,
            ) -> ();
            #[route(path)]
            GitStashCount => git_stash_count(
                path: String,
            ) -> usize;
            #[route(path)]
            GitStashList => git_stash_list(
                path: String,
            ) -> Vec<$crate::git::StashEntry>;
            #[route(path)]
            GitStashFiles => git_stash_files(
                path: String,
                index: usize,
            ) -> Vec<$crate::file_diff::FileDiff>;
            #[route(folder_path)]
            GitShowFile => git_show_file(
                folder_path: String,
                git_ref: String,
                file_path: String,
            ) -> String;
            #[route(path)]
            GitInit => git_init(
                path: String,
            ) -> ();
            #[route(path)]
            GitCloneInPlace => git_clone_in_place(
                path: String,
                url: String,
            ) -> ();
            #[route(path)]
            GitListBranches => git_list_branches(
                path: String,
            ) -> Vec<$crate::branch::BranchSummary>;
            #[route(path)]
            GitListRemotes => git_list_remotes(
                path: String,
            ) -> Vec<$crate::git::GitRemote>;
            #[route(manual)]
            GitWorktreeList => git_worktree_list(
                path: String,
            ) -> $crate::git::GitWorktreeList;
            #[route(manual)]
            GitWorktreeDefaultPath => git_worktree_default_path(
                path: String,
                checkout: $crate::git::GitWorktreeCheckout,
                root: Option<String>,
            ) -> String;
            #[route(manual)]
            GitWorktree => git_worktree(
                path: String,
                op: $crate::git::GitWorktreeOp,
            ) -> $crate::git::GitWorktreeResult;
            #[route(path)]
            GitBranch => git_branch(
                path: String,
                op: $crate::git::GitBranchOp,
            ) -> ();
            #[route(path)]
            GitListTags => git_list_tags(path: String) -> Vec<$crate::git::GitTag>;
            #[route(path)]
            GitTag => git_tag(path: String, op: $crate::git::GitTagOp) -> ();
            #[route(path)]
            GitRemoteConfig => git_remote_config(path: String, op: $crate::git::GitRemoteConfigOp) -> ();
            #[route(path)]
            GitHistory => git_history(path: String, op: $crate::git::GitHistoryOp) -> ();
            #[route(path)]
            GitDiffRange => git_diff_range(
                path: String,
                base: String,
                target: Option<String>,
            ) -> Vec<$crate::file_diff::FileDiff>;
            #[route(path)]
            GitMergedBranches => git_merged_branches(path: String) -> Vec<String>;
            #[route(path)]
            GitSequencer => git_sequencer(
                path: String,
                operation: $crate::git::GitOperationKind,
                action: $crate::git::GitSequencerAction,
            ) -> ();
            #[route(path)]
            GitConflicts => git_conflicts(
                path: String,
                op: $crate::git::GitConflictsOp,
            ) -> ();
            #[route(folder_path)]
            NotesList => notes_list(folder_path: String) -> Vec<$crate::notes::Note>;
            #[route(folder_path)]
            NotesSave => notes_save(folder_path: String, input: $crate::notes::NoteInput) -> $crate::notes::NoteSaved;
            #[route(folder_path)]
            NotesArchive => notes_archive(folder_path: String, note_id: String, archived: bool) -> ();
            #[route(folder_path)]
            NotesDelete => notes_delete(folder_path: String, note_id: String) -> $crate::notes::NoteDeleted;
            #[route(folder_path)]
            NotesResolveAttachment => notes_resolve_attachment(folder_path: String, note_id: String, name: String) -> String;
            #[route(folder_path)]
            NotesRenameTag => notes_rename_tag(folder_path: String, from: String, to: Option<String>) -> ();
            #[route(folder_path)]
            NixDetect => nix_detect(
                folder_path: String,
            ) -> $crate::nix_env::NixDetection;
            #[route(folder_path)]
            NixSelect => nix_select(
                folder_path: String,
                nix_file: String,
            ) -> $crate::nix_env::NixEnvRecord;
            #[route(folder_path)]
            NixEvaluate => nix_evaluate(
                folder_path: String,
            ) -> $crate::nix_env::NixEnvRecord;
            #[route(folder_path)]
            NixClear => nix_clear(
                folder_path: String,
            ) -> ();
            #[route(folder_path)]
            NixLint => nix_lint(
                folder_path: String,
                file_path: String,
            ) -> Vec<$crate::nix_env::NixDiagnostic>;
            #[route(folder_path)]
            ShellListForFolder => shell_list_for_folder(
                folder_path: String,
            ) -> $crate::shell::ShellListing;
            #[route(folder_path)]
            FormattingFormat => formatting_format(
                folder_path: String,
                file_path: String,
                formatter_id: String,
                content: String,
            ) -> String;
            #[route(opt_folder_path)]
            FormattingListFormatters => formatting_list_formatters(
                folder_path: Option<String>,
            ) -> Vec<$crate::integrations::FormatterStatus>;
            #[route(opt_folder_path)]
            SettingsGetEffective => settings_get_effective(
                folder_path: Option<String>,
            ) -> $crate::settings::EffectiveSettingsPayload;
            #[route(host)]
            SettingsGet => settings_get() -> $crate::settings::SettingsPayload;
            #[route(host)]
            AxoProviders => axo_providers(scope_folder: Option<String>) -> $crate::axo::AxoProvidersPayload;
            #[route(host)]
            AxoModelPolicySet => axo_model_policy_set(target: String, enabled: bool) -> ();
            #[route(host)]
            AxoModelPolicyEdit => axo_model_policy_edit(
                provider: Option<String>,
                side: $crate::axo::AxoModelRuleSide,
                op: $crate::axo::AxoModelRuleOp,
                pattern: String,
            ) -> ();
            #[route(host)]
            AxoModelPolicyPreview => axo_model_policy_preview(
                provider: Option<String>,
                providers: Vec<String>,
                patterns: Vec<String>,
            ) -> $crate::axo::AxoModelRulePreview;
            #[route(host)]
            AxoProviderModels => axo_provider_models(providers: Vec<String>) -> std::collections::BTreeMap<String, Vec<$crate::axo::AxoProviderModel>>;
            #[route(host)]
            AxoProviderRelist => axo_provider_relist(provider: String) -> ();
            #[route(host)]
            AxoModels => axo_models() -> Vec<$crate::chat::ChatModel>;
            #[route(host)]
            AxoProviderSetKey => axo_provider_set_key(provider: String, key: String, scope_folder: Option<String>) -> ();
            #[route(host)]
            AxoProviderRemove => axo_provider_remove(provider: String, scope_folder: Option<String>) -> ();
            #[route(host)]
            AxoModelsRefresh => axo_models_refresh() -> ();
            #[route(host)]
            AxoUsage => axo_usage() -> std::collections::BTreeMap<String, $crate::axo::AxoAccountUsage>;
            #[route(host)]
            AxoUsageRefresh => axo_usage_refresh(providers: Option<Vec<String>>) -> std::collections::BTreeMap<String, String>;
            #[route(host)]
            AxoLoginStart => axo_login_start(provider: String, scope_folder: Option<String>) -> $crate::axo::AxoLoginStarted;
            #[route(host)]
            AxoPiSignInOptions => axo_pi_sign_in_options() -> Vec<$crate::axo::AxoPiSignInOption>;
            #[route(host)]
            AxoPiSignInStart => axo_pi_sign_in_start(provider: String, method: $crate::axo::AxoPiMethod) -> $crate::axo::AxoLoginStarted;
            #[route(host)]
            AxoAgyUpdate => axo_agy_update() -> $crate::axo::AxoAgyStatus;
            #[route(host)]
            AxoLoginSubmit => axo_login_submit(login_id: String, question_id: u32, answer: String) -> ();
            #[route(host)]
            AxoLoginStatus => axo_login_status(login_id: String) -> $crate::axo::AxoLoginStatus;
            #[route(host)]
            AxoLoginCancel => axo_login_cancel(login_id: String) -> ();
            #[route(host)]
            AxoExtensionsGet => axo_extensions_get(scope_folder: Option<String>) -> $crate::axo::AxoExtensions;
            #[route(host)]
            AxoExtensionsSetEnabled => axo_extensions_set_enabled(enabled: Vec<$crate::axo::AxoEnabledExtension>) -> ();
            #[route(host)]
            AxoProjectExtensionsSetEnabled => axo_project_extensions_set_enabled(scope_folder: String, enabled: Vec<$crate::axo::AxoEnabledExtension>) -> ();
            #[route(host)]
            AxoExtensionRetry => axo_extension_retry(id: String, scope_folder: Option<String>) -> ();
            #[route(host)]
            AxoExtensionReload => axo_extension_reload(id: String, scope_folder: Option<String>) -> ();
            #[route(host)]
            AxoExtensionInstallDependencies => axo_extension_install_dependencies(id: String, scope_folder: Option<String>) -> ();
            #[route(host)]
            AxoExtensionInspect => axo_extension_inspect(source: $crate::axo::AxoExtensionSource) -> $crate::axo::AxoExtensionStage;
            #[route(host)]
            AxoExtensionStageDiscard => axo_extension_stage_discard(stage_id: String) -> ();
            #[route(host)]
            AxoExtensionInstall => axo_extension_install(stage_id: String, replace_origin: bool) -> $crate::axo::AxoInstallOutcome;
            #[route(host)]
            AxoExtensionRollback => axo_extension_rollback(id: String) -> ();
            #[route(host)]
            AxoExtensionUninstall => axo_extension_uninstall(id: String, delete_data: bool) -> ();
            #[route(host)]
            AxoExtensionsMemory => axo_extensions_memory(scope_folder: Option<String>) -> Vec<$crate::axo::AxoRunnerMemory>;
            #[route(host)]
            AxoExtensionsCheckBun => axo_extensions_check_bun() -> ();
            #[route(host)]
            AxoKeywords => axo_keywords() -> Vec<$crate::axo::AxoKeywordInfo>;
            #[route(host)]
            AxoWebToolsStatus => axo_web_tools_status() -> $crate::axo::AxoWebToolsStatusPayload;
            #[route(host)]
            MemoryStatus => memory_status() -> $crate::memory::MemoryStatus;
            #[route(host)]
            MemoryCaptures => memory_captures(query: $crate::memory::MemoryCaptureQuery) -> Vec<$crate::memory::MemoryCaptureRun>;
            #[route(host)]
            MemoryCaptureRevert => memory_capture_revert(fact_id: i64) -> $crate::memory::MemoryCaptureRun;
            #[route(host)]
            MemoryFolder => memory_folder(scope_folder: String) -> Option<String>;
            #[route(host)]
            MemoryRetryDownload => memory_retry_download() -> ();
            #[route(host)]
            MemoryEnsureBank => memory_ensure_bank(name: String) -> String;
            #[route(host)]
            PredictComplete => predict_complete(before: String, after: String) -> Option<$crate::predict::PredictSuggestion>;
            #[route(host)]
            PredictStatus => predict_status() -> $crate::predict::PredictStatus;
            #[route(host)]
            PredictReset => predict_reset() -> ();
            #[route(host)]
            PredictSeed => predict_seed() -> u64;
            #[route(host)]
            SettingsSetPredict => settings_set_predict(
                settings: $crate::settings::PredictSettings,
            ) -> $crate::settings::PredictSettings;
            #[route(host)]
            SettingsSetSharing => settings_set_sharing(
                settings: $crate::settings::ShareSettings,
            ) -> $crate::settings::ShareSettings;
            #[route(host)]
            AxoSearchKeySet => axo_search_key_set(provider: String, key: String) -> ();
            #[route(host)]
            AxoSearchKeyRemove => axo_search_key_remove(provider: String) -> ();
            #[route(host)]
            AxoDocsRefresh => axo_docs_refresh(source: Option<String>) -> ();
            #[route(host)]
            AxoDocsRemove => axo_docs_remove(source: Option<String>) -> ();
            #[route(host)]
            SettingsSetAxo => settings_set_axo(patch: serde_json::Value) -> $crate::axo_settings::AxoSettings;
            #[route(host)]
            SettingsSetNix => settings_set_nix(
                settings: $crate::settings::NixSettings,
            ) -> $crate::settings::NixSettings;
            #[route(host)]
            SettingsSetMemory => settings_set_memory(
                settings: $crate::settings::MemorySettings,
            ) -> $crate::settings::MemorySettings;
            #[route(host)]
            SettingsSetFormatting => settings_set_formatting(
                formatting: $crate::settings::FormattingSettings,
            ) -> $crate::settings::FormattingSettings;
            #[route(host)]
            SettingsSetShellConfig => settings_set_shell_config(
                config: $crate::settings::ShellConfigRecord,
            ) -> $crate::settings::ShellConfigRecord;
            #[route(folder_path)]
            SettingsOpenFolderFile => settings_open_folder_file(
                folder_path: String,
            ) -> $crate::settings::SettingsFileResult;
            #[route(opt_folder_path)]
            LspListServers => lsp_list_servers(
                folder_path: Option<String>,
            ) -> Vec<$crate::lsp::LspServerSettingsEntry>;
            #[route(host)]
            LspSetServerConfig => lsp_set_server_config(
                config: $crate::settings::LspServerConfigRecord,
            ) -> $crate::settings::LspServerConfigRecord;
            #[route(manual)]
            LspStart => lsp_start(
                session_id: String,
                folder_path: String,
                server_definition_id: String,
                root_path: String,
            ) -> ();
            #[route(manual)]
            LspStop => lsp_stop(
                session_id: String,
            ) -> ();
            #[route(folder_path)]
            TasksList => tasks_list(
                folder_path: String,
            ) -> Vec<$crate::task::TaskDefinition>;
            #[route(host)]
            ChatsList => chats_list() -> $crate::session::ChatList;
            #[route(unclaimed)]
            ChatsFolderReady => chats_folder_ready(folder_path: String) -> bool;
            #[route(host)]
            ChatsHome => chats_home() -> String;
            #[route(host)]
            ChatDone => chat_done(session_id: String) -> ();
            #[route(host)]
            ChatSeen => chat_seen(session_id: String, run_id: String) -> ();
            #[route(host)]
            ProjectsList => projects_list() -> Vec<$crate::folder::ProjectRow>;
            #[route(unclaimed)]
            ProjectOpened => project_opened(folder_path: String) -> ();
            #[route(unclaimed)]
            ProjectSetPinned => project_set_pinned(folder_path: String, pinned: bool) -> ();
            #[route(unclaimed)]
            ProjectDismiss => project_dismiss(folder_path: String) -> ();
            // Stops the chat's run, subagents and jobs and waits for them.
            #[route(host)]
            ChatRelease => chat_release(session_id: String) -> ();
            // A hub operation with two machine operands, exempt from envelope routing: the service
            // that receives it moves the chat from `source_host` to `target_host` (None: itself).
            #[route(manual)]
            ChatMove => chat_move(source_host: Option<String>, folder_path: String, session_id: String,
                                      target_host: Option<String>, target_folder: String) -> $crate::session::ChatMoved;
            #[route(folder_path)]
            ChatModels => chat_models(folder_path: String) -> $crate::chat::ChatModelCatalog;
            #[route(folder_path)]
            ChatCreate => chat_create(
                folder_path: String,
                model: String,
                thinking: $crate::chat::ChatThinking,
                service_tier: $crate::chat::ChatServiceTier,
            ) -> String;
            #[route(folder_path)]
            ChatPrompt => chat_prompt(folder_path: String, session_id: String, request_id: String, parts: Vec<$crate::chat::ChatPart>) -> ();
            #[route(folder_path)]
            ChatSteer => chat_steer(folder_path: String, session_id: String, parts: Vec<$crate::chat::ChatPart>) -> ();
            #[route(folder_path)]
            ChatFollowUp => chat_follow_up(folder_path: String, session_id: String, parts: Vec<$crate::chat::ChatPart>) -> ();
            #[route(folder_path)]
            ChatWithdraw => chat_withdraw(folder_path: String, session_id: String, submission_id: String) -> Vec<$crate::chat::ChatPart>;
            #[route(folder_path)]
            ChatPromote => chat_promote(folder_path: String, session_id: String, submission_id: String) -> ();
            #[route(folder_path)]
            ChatSendNow => chat_send_now(folder_path: String, session_id: String) -> ();
            #[route(folder_path)]
            ChatAbort => chat_abort(folder_path: String, session_id: String) -> ();
            #[route(folder_path)]
            ChatTree => chat_tree(folder_path: String, session_id: String) -> Option<$crate::chat::ChatTreeJournal>;
            #[route(unclaimed)]
            ChatClose => chat_close(folder_path: String, session_id: String) -> ();
            #[route(unclaimed)]
            ChatResume => chat_resume(folder_path: String, session_id: String) -> ();
            #[route(folder_path)]
            ChatAnswer => chat_answer(folder_path: String, session_id: String, call_id: String, answers: Vec<$crate::chat::ChatAnswer>) -> ();
            #[route(folder_path)]
            ChatDismiss => chat_dismiss(folder_path: String, session_id: String, call_id: String) -> ();
            #[route(folder_path)]
            ChatRunCommand => chat_run_command(folder_path: String, session_id: String, name: String, args: serde_json::Value) -> ();
            #[route(folder_path)]
            ChatResolveLink => chat_resolve_link(folder_path: String, session_id: String, url: String) -> $crate::chat::ChatLinkTarget;
            #[route(folder_path)]
            ChatNavigate => chat_navigate(folder_path: String, session_id: String, entry_id: Option<String>) -> ();
            #[route(folder_path)]
            ChatSelectBranch => chat_select_branch(folder_path: String, session_id: String, entry_id: String) -> ();
            #[route(folder_path)]
            ChatFork => chat_fork(folder_path: String, session_id: String, entry_id: String) -> $crate::chat::ChatForkInfo;
            #[route(folder_path)]
            ChatBackground => chat_background(folder_path: String, session_id: String, call_id: String) -> bool;
            #[route(folder_path)]
            ChatKillJob => chat_kill_job(folder_path: String, session_id: String, job_id: String) -> bool;
            #[route(folder_path)]
            ChatBoardPost => chat_board_post(
                folder_path: String,
                root_session_id: String,
                text: String,
                wake: Option<Vec<String>>,
            ) -> ();
            #[route(unclaimed)]
            ChatBoardHistory => chat_board_history(
                folder_path: String,
                root_session_id: String,
                before_seq: Option<u64>,
                limit: u32,
            ) -> $crate::chat::ChatBoardPage;
            #[route(folder_path)]
            ChatResumeWakes => chat_resume_wakes(folder_path: String, session_id: String) -> ();
            #[route(folder_path)]
            ChatWatchJob => chat_watch_job(folder_path: String, session_id: String, attach_id: String, job_id: Option<String>) -> Option<$crate::chat::ChatJobOutput>;
            #[route(folder_path)]
            ChatContextDetails => chat_context_details(folder_path: String, session_id: String) -> $crate::chat::ChatContextDetails;
            #[route(folder_path)]
            ChatLocalFiles => chat_local_files(folder_path: String, session_id: String) -> $crate::chat::ChatLocalFiles;
            #[route(folder_path)]
            ChatSetAgent => chat_set_agent(folder_path: String, session_id: String, agent: Option<String>) -> ();
            #[route(folder_path)]
            ChatSetMode => chat_set_mode(folder_path: String, session_id: String, mode: Option<String>, parts: Vec<$crate::chat::ChatPart>) -> ();
            #[route(folder_path)]
            ChatSetTitle => chat_set_title(folder_path: String, session_id: String, title: Option<String>) -> ();
            #[route(folder_path)]
            ChatSetIcon => chat_set_icon(folder_path: String, session_id: String, icon: Option<String>) -> ();
            #[route(folder_path)]
            ChatRegenerateTitle => chat_regenerate_title(folder_path: String, session_id: String) -> ();
            #[route(folder_path)]
            ChatKeywordMatches => chat_keyword_matches(folder_path: String, session_id: String, texts: Vec<String>) -> Vec<Vec<$crate::chat::ChatKeywordMatch>>;
            #[route(folder_path)]
            ChatAcceptResult => chat_accept_result(folder_path: String, session_id: String, call_id: String) -> ();
            #[route(folder_path)]
            ChatReviseResult => chat_revise_result(folder_path: String, session_id: String, call_id: String, feedback: String) -> ();
            #[route(folder_path)]
            ChatAcceptPlan => chat_accept_plan(folder_path: String, session_id: String, call_id: String, save_as: String, then: $crate::chat::ChatPlanThen) -> String;
            #[route(folder_path)]
            ChatArtifactApprove => chat_artifact_approve(folder_path: String, session_id: String, call_id: String, input: $crate::share::ArtifactApproveInput) -> ();
            #[route(folder_path)]
            ChatArtifactDecline => chat_artifact_decline(folder_path: String, session_id: String, call_id: String, reason: Option<String>) -> ();
            #[route(folder_path)]
            ChatArtifactSetAutoApprove => chat_artifact_set_auto_approve(folder_path: String, session_id: String, artifact_id: String, enabled: bool) -> ();
            #[route(folder_path)]
            ChatChanges => chat_changes(folder_path: String, session_id: String, groups: Vec<$crate::chat::ChatChangeGroup>) -> $crate::chat::ChatChanges;
            #[route(folder_path)]
            ChatChangeDiff => chat_change_diff(folder_path: String, before: Option<$crate::chat::ChatBlob>, after: Option<$crate::chat::ChatBlob>) -> $crate::git::DiffFileContent;
            #[route(folder_path)]
            ChatNestedCalls => chat_nested_calls(
                folder_path: String,
                session_id: String,
                root_call_id: String,
            ) -> Vec<$crate::chat::ChatNestedToolCall>;
            #[route(host)]
            BrowserSyncTheme => browser_sync_theme(theme: $crate::browser::BrowserThemeSync) -> ();
            #[route(manual)]
            ShellStart => shell_start(
                run_id: String,
                folder_path: String,
                preset: Option<String>,
                cols: u16,
                rows: u16,
            ) -> ();
            #[route(manual)]
            TasksStart => tasks_start(
                run_id: String,
                folder_path: String,
                task_id: String,
                active_file_path: Option<String>,
                cols: u16,
                rows: u16,
            ) -> ();
            #[route(host)]
            ListCompletedTerminals => list_completed_terminals() -> Vec<$crate::pty::CompletedTerminalItem>;
            #[route(manual)]
            TerminalAction => terminal_action(
                folder_path: String,
                run_id: String,
                terminal: $crate::pty::PtyKind,
                action: $crate::pty::TerminalAction,
            ) -> ();
            #[route(manual)]
            RunStatus => run_status(
                run_id: String,
            ) -> $crate::rpc::RunStatus;
            #[route(manual)] #[authority(unpaired)]
            Pair => pair(token: String, name: String, join: bool) -> ();
            #[route(manual)] #[authority(unpaired)]
            MachinesSync => machines_sync(addresses: Option<Vec<String>>) -> $crate::machines::MemberSync;
            #[route(manual)]
            MachinesLeave => machines_leave() -> ();
        }
    };
}

macro_rules! define_rpc {
    (
        $(
            #[route($route:ident)] $(#[authority($authority:ident)])?
            $variant:ident => $method:ident(
                $($argument:ident: $argument_type:ty),* $(,)?
            ) -> $return_type:ty;
        )*
    ) => {
        /// Operation request. Path fields name absolute paths on the daemon.
        ///
        /// Argument types come from the whole workspace surface, so this
        /// derives no equality: comparing requests is not something the
        /// transport needs, and every payload type would have to opt in.
        #[derive(Debug, Clone, Serialize, Deserialize)]
        #[serde(tag = "method", content = "params", rename_all = "snake_case", deny_unknown_fields)]
        pub enum Request {
            $(
                $variant {
                    $($argument: $argument_type),*
                },
            )*
        }

        /// Typed operation result.
        #[derive(Debug, Clone, Serialize, Deserialize)]
        #[serde(tag = "method", content = "params", rename_all = "snake_case")]
        pub enum Reply {
            $(
                $variant($return_type),
            )*
        }

        impl Reply {
            $(
                /// Consume this reply and extract this operation's typed value.
                pub fn $method(self) -> Result<$return_type, WireError> {
                    match self {
                        Self::$variant(value) => Ok(value),
                        _ => Err(WireError::Internal {
                            message: concat!(
                                "unexpected reply variant for ",
                                stringify!($method),
                            )
                            .to_owned(),
                        }),
                    }
                }
            )*
        }
    };
}

axome_rpc_ops!(define_rpc);

pub type Response = Result<Reply, WireError>;

/// First JSON frame on every stream: where it goes and what it opens.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Routed<T> {
    /// Destination machine id. Absent: the service that received the frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub open: T,
}

/// Operation or lifetime stream to open.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Open {
    Rpc(Request),
    /// On QUIC the first response is a `Result<(), WireError>`. Success means
    /// both subscriptions are installed; only then do `EventFrame`s follow.
    /// The acknowledgement is transport-only, never a WebSocket message.
    Events,
    Pty {
        run_id: String,
        folder_path: String,
        terminal: crate::pty::PtyKind,
        cursor: PtyCursor,
    },
    Lsp {
        session_id: String,
    },
    Chat {
        attach_id: String,
        folder_path: String,
        session_id: String,
    },
    ChatBoard {
        attach_id: String,
        folder_path: String,
        root_session_id: String,
    },
    ChatExport {
        folder_path: String,
        session_id: String,
    },
    ChatImport {
        folder_path: String,
    },
    FileRead {
        folder_path: String,
        file_path: String,
        version: String,
    },
    FileWatch {
        folder_path: String,
        file_path: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FileWatchDown {
    Ready,
    Changed,
    Error { error: WireError },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatExportDown {
    Complete,
    Error { error: WireError },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatImportUp {
    End,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatImportDown {
    Complete { session_id: String },
    Error { error: WireError },
}

/// Raw file chunks precede exactly one terminal JSON frame.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FileReadDown {
    Complete { version: String },
    Error { error: WireError },
}

/// Desktop-to-daemon JSON frames on an LSP stream.
///
/// Messages are ordered like PTY input: a language server rejects requests
/// that arrive out of order.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LspUp {
    Message { payload_json: String },
}

/// Daemon-to-desktop JSON frames on an LSP stream.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LspDown {
    /// The daemon registered this session's sink; `lsp_start` may proceed.
    Ready,
    Event {
        event: crate::lsp::LspEvent,
    },
}

/// Daemon-to-client JSON frames on an event stream (chat or Agent Board).
/// The first event is always `Snapshot`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EventDown<E> {
    Event { event: Box<E> },
    Closed { error: WireError },
}

pub type ChatDown = EventDown<crate::chat::ChatEvent>;
pub type BoardDown = EventDown<crate::chat::ChatBoardEvent>;

/// Daemon-to-desktop JSON control frames on a PTY stream.
///
/// Terminal output uses a raw frame whose first eight body bytes are the
/// big-endian output offset of the first byte that follows.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PtyDown {
    Event {
        sequence: u64,
        event: crate::pty::PtyEvent,
    },
    Reset {
        cursor: PtyCursor,
        lost_bytes: u64,
    },
    /// Terminal frame: the daemon cannot serve this run, so the desktop must
    /// stop reattaching instead of retrying a request that can never succeed.
    Closed {
        error: WireError,
    },
}

/// Desktop-to-daemon JSON control frames on a PTY stream.
///
/// Terminal input uses raw frames.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PtyUp {
    Resize { cols: u16, rows: u16 },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventFrame {
    /// An event from `host` (absent: this service).
    Host {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
        event: HostEventWire,
    },
    /// This session's connection to another machine changed.
    HostStatus {
        host: String,
        status: crate::machines::MachineStatus,
    },
    /// Events may have been lost: re-read everything mirrored, as if every
    /// payload-less change notice had fired once. The current `HostStatus` of
    /// each machine this session reaches follows. Chat and PTY streams are not
    /// affected; they replay on their own.
    Resync,
}

/// Wire-safe mirror of `axome_core::events::HostEvent`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
pub enum HostEventWire {
    MachinesChanged(()),
    SharesChanged(()),
    ServiceConfigChanged(()),
    FilesChanged(crate::files::FilesChangedEvent),
    FileMoved {
        folder_path: String,
        old_path: String,
        new_path: String,
        replace_destination: bool,
    },
    FileDeleted(String),
    GitChanged(crate::git::GitChangedEvent),
    SettingsChanged(crate::settings::SettingsChangedEvent),
    /// `~/.config/axome/theme.jsonc` changed on disk or through RPC.
    ThemeChanged(crate::settings::ThemeFilePayload),
    /// `~/.config/axome/backgrounds/` changed on disk.
    BackgroundsChanged(()),
    TasksChanged(String),
    NixChanged(String),
    ChatsChanged(()),
    /// Project pins or opens changed; clients should refresh `projects_list`.
    ProjectsChanged(()),
    NotesChanged(String),
    BrowserPresented(crate::browser::BrowserPresentedEvent),
    /// Active chats or terminals changed; clients should refresh `active_work_list`.
    ActiveWorkChanged(()),
    /// The model registry changed: models, providers, or credentials.
    ModelsChanged(()),
    /// Account usage limits changed (refresh or observed response headers).
    UsageChanged(()),
    ExtensionsChanged(()),
    MemoryCaptureChanged(crate::memory::MemoryCaptureChangedEvent),
    ExtensionStopped {
        id: String,
        folder: Option<String>,
        problem: crate::axo::AxoExtensionProblem,
    },
}

/// Wire mirror of `crate::errors::ApiError` plus transport and pairing errors.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WireError {
    HostUnavailable {
        host: String,
        message: String,
    },
    Database {
        message: String,
    },
    Pty {
        message: String,
    },
    /// The host verified the run was not spawned.
    RunLaunchRejected {
        message: String,
    },
    Io {
        message: String,
    },
    NotFound {
        message: String,
    },
    /// The folder path does not exist (not unreadable, not on an unreachable machine).
    FolderMissing {
        path: String,
    },
    InvalidArgument {
        message: String,
    },
    Internal {
        message: String,
    },
    BranchUnmerged {
        branch: String,
        message: String,
    },
    DirtyWorktree {
        message: String,
    },
    /// The OS trash refused the item; the caller may retry as a permanent delete.
    TrashUnavailable {
        message: String,
    },
    /// Push/pull/sync needs an upstream the branch does not have; the UI offers Publish.
    NoUpstream {
        branch: String,
    },
    /// The remote refused the push (non-fast-forward or stale lease).
    PushRejected {
        message: String,
    },
    /// The command stopped on merge conflicts, or refused because unmerged paths remain.
    MergeConflicts {
        message: String,
    },
    /// The branch is checked out in another worktree.
    BranchInWorktree {
        branch: String,
        path: String,
    },
    /// A linked worktree refused removal because it has modified or untracked files.
    WorktreeHasChanges {
        path: String,
        message: String,
    },
    /// Staging would record files that still contain conflict markers.
    ConflictMarkers {
        paths: Vec<String>,
    },
    Unauthorized {
        message: String,
    },
    /// The coordinator committed the roster, but the joining machine failed
    /// to persist local settings or membership.
    JoinAccepted {
        message: String,
    },
    /// A write lost a race with another writer; `current_version` is what is
    /// on disk now, so the caller can reload or overwrite deliberately.
    Conflict {
        current_version: String,
    },
    /// A conditional write found nothing at `path`: it was deleted after the
    /// caller read it, so recreating it has to be asked for explicitly.
    Deleted {
        path: String,
    },
    /// A start was refused because the session id already has a live server on
    /// the host. Typed so only the id's owner replaces its own orphan.
    LspAlreadyActive {
        session_id: String,
    },
    /// A file exceeds a read ceiling. Typed so the editor can offer the
    /// streamed path instead of matching on message text.
    TooLarge {
        size: u64,
        limit: u64,
    },
    /// A custom artifact subdomain slug is already claimed on the share host.
    ShareSlugTaken {
        slug: String,
        message: String,
    },
    /// A configured share host could not be reached or rejected the request.
    ShareHostUnavailable {
        host: String,
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_status_preserves_unknown_and_completed_without_exit_code() {
        for exited in [None, Some(None), Some(Some(7))] {
            let status = RunStatus {
                live: false,
                exited,
            };
            let encoded = serde_json::to_vec(&status).unwrap();
            assert_eq!(
                serde_json::from_slice::<RunStatus>(&encoded).unwrap(),
                status
            );
        }
    }

    #[test]
    fn operation_variants_match_wire_method_names() {
        macro_rules! collect_methods {
            (
                $(
                    #[route($route:ident)] $(#[authority($authority:ident)])?
                    $variant:ident => $method:ident(
                        $($argument:ident: $argument_type:ty),* $(,)?
                    ) -> $return_type:ty;
                )*
            ) => {
                vec![$((stringify!($variant), stringify!($method))),*]
            };
        }

        let methods: Vec<(&str, &str)> = axome_rpc_ops!(collect_methods);
        for (variant, method) in methods {
            // Match serde's snake_case enum-variant tags, including acronym boundaries.
            let mut wire_method = String::new();
            for (index, ch) in variant.char_indices() {
                if index > 0 && ch.is_uppercase() {
                    wire_method.push('_');
                }
                wire_method.extend(ch.to_lowercase());
            }
            assert_eq!(wire_method, method, "wire method for {variant}");
        }
    }

    #[test]
    fn chats_changed_is_a_machine_wide_invalidation() {
        let encoded = serde_json::to_value(HostEventWire::ChatsChanged(())).unwrap();
        assert_eq!(
            encoded,
            serde_json::json!({ "kind": "chats_changed", "payload": null })
        );
        assert!(matches!(
            serde_json::from_value(encoded).unwrap(),
            HostEventWire::ChatsChanged(())
        ));
    }

    #[test]
    fn named_extractor_rejects_another_operation() {
        let error = Reply::FileRead(crate::files::FileContent {
            content: "contents".to_owned(),
            version: "0".to_owned(),
        })
        .files_read_dir()
        .unwrap_err();

        assert_eq!(
            error,
            WireError::Internal {
                message: "unexpected reply variant for files_read_dir".to_owned(),
            }
        );
    }

    #[test]
    fn pty_open_requires_a_folder_and_terminal_identity() {
        let open = Open::Pty {
            run_id: "saved-run".into(),
            folder_path: "/repo".into(),
            terminal: crate::pty::PtyKind::Task {
                task_id: "build".into(),
            },
            cursor: PtyCursor::default(),
        };
        let mut encoded = serde_json::to_value(&open).unwrap();
        assert_eq!(
            encoded["terminal"],
            serde_json::json!({ "type": "task", "taskId": "build" })
        );
        encoded.as_object_mut().unwrap().remove("folder_path");
        assert!(serde_json::from_value::<Open>(encoded).is_err());
    }

    #[test]
    fn routed_rpc_with_and_without_destination() {
        use serde_json::{from_value, json, to_value};
        for host in [Some("ab".repeat(32)), None] {
            let open = Open::Rpc(Request::FileStat {
                folder_path: "/repo".into(),
                file_path: "src/main.rs".into(),
            });
            let mut expected = json!({"open": {
                "kind": "rpc", "method": "file_stat",
                "params": {"folder_path": "/repo", "file_path": "src/main.rs"}
            }});
            if let Some(id) = &host {
                expected["host"] = json!(id);
            }
            let encoded = to_value(Routed { host, open }).unwrap();
            assert_eq!(encoded, expected);
            assert_eq!(
                to_value(from_value::<Routed<Open>>(encoded).unwrap()).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn extension_operations_round_trip_and_keep_scope_separate() {
        use serde_json::{from_value, json, to_value};
        let cases = [
            ("axo_extensions_get", json!({"scope_folder": "/project"})),
            (
                "axo_extensions_set_enabled",
                json!({"enabled": [{"id": "scratch", "group": null}]}),
            ),
            (
                "axo_project_extensions_set_enabled",
                json!({"scope_folder": "/project", "enabled": []}),
            ),
            (
                "axo_extension_retry",
                json!({"id": "scratch", "scope_folder": null}),
            ),
            (
                "axo_extension_reload",
                json!({"id": "scratch", "scope_folder": "/project"}),
            ),
            (
                "axo_extension_install_dependencies",
                json!({"id": "scratch", "scope_folder": null}),
            ),
            (
                "axo_extension_inspect",
                json!({"source": {"type": "git", "url": "https://example.test/repo", "gitRef": "main"}}),
            ),
            ("axo_extension_stage_discard", json!({"stage_id": "stage"})),
            (
                "axo_extension_install",
                json!({"stage_id": "stage", "replace_origin": true}),
            ),
            ("axo_extension_rollback", json!({"id": "lab/scratch"})),
            (
                "axo_extension_uninstall",
                json!({"id": "lab/scratch", "delete_data": false}),
            ),
            ("axo_extensions_memory", json!({"scope_folder": null})),
            ("axo_extensions_check_bun", json!({})),
            ("axo_pi_sign_in_options", json!({})),
            (
                "axo_pi_sign_in_start",
                json!({"provider": "openai-codex", "method": "apiKey"}),
            ),
        ];
        for (method, params) in cases {
            let request = json!({"method": method, "params": params});
            assert_eq!(
                to_value(from_value::<Request>(request.clone()).unwrap()).unwrap(),
                request
            );
        }
        for (method, mut params) in [
            ("axo_extensions_get", json!({})),
            ("axo_providers", json!({})),
            (
                "axo_provider_set_key",
                json!({"provider": "provider", "key": "key"}),
            ),
            ("axo_provider_remove", json!({"provider": "provider"})),
            ("axo_login_start", json!({"provider": "provider"})),
        ] {
            let request =
                from_value::<Request>(json!({"method": method, "params": params})).unwrap();
            params["scope_folder"] = serde_json::Value::Null;
            assert_eq!(
                to_value(request).unwrap(),
                json!({"method": method, "params": params})
            );
        }
    }

    #[test]
    fn extension_payloads_preserve_tags_and_nullable_fields() {
        use crate::axo::*;
        use serde_json::{from_value, json, to_value};
        let changed = json!({"kind": "extensions_changed", "payload": null});
        assert_eq!(
            to_value(HostEventWire::ExtensionsChanged(())).unwrap(),
            changed
        );
        let stopped = json!({"kind": "extension_stopped", "payload": {
            "id": "scratch", "folder": null, "problem": {"kind": "crash", "message": "runner stopped"}
        }});
        assert_eq!(
            to_value(from_value::<HostEventWire>(stopped.clone()).unwrap()).unwrap(),
            stopped
        );
        let folder = json!({"type": "folder", "path": "/project"});
        assert_eq!(
            to_value(from_value::<AxoExtensionSource>(folder.clone()).unwrap()).unwrap(),
            folder
        );
        let hidden = json!({"type": "extension", "id": "lab/scratch"});
        assert_eq!(
            to_value(from_value::<AxoHiddenProvider>(hidden.clone()).unwrap()).unwrap(),
            hidden
        );
        let origin = json!({"type": "originChanged", "installed": "old", "offered": "new"});
        assert_eq!(
            to_value(from_value::<AxoInstallOutcome>(origin.clone()).unwrap()).unwrap(),
            origin
        );
        let failed = json!({"type": "failed", "title": "broken", "output": null});
        assert_eq!(
            to_value(from_value::<AxoInstallOutcome>(failed.clone()).unwrap()).unwrap(),
            failed
        );
        let installed = json!({"type": "installed", "id": "lab/scratch"});
        assert_eq!(
            to_value(from_value::<AxoInstallOutcome>(installed.clone()).unwrap()).unwrap(),
            installed
        );
        let stage = json!({
            "stageId": "stage-1", "id": "lab/scratch",
            "adds": {"providers": [], "tools": [], "commands": [], "toolPolicy": [], "spawnHook": false},
            "origin": "example.test/repo", "revision": "abcdef", "subject": "feat: initial"
        });
        assert_eq!(
            to_value(from_value::<AxoExtensionStage>(stage.clone()).unwrap()).unwrap(),
            stage
        );
    }
}
