use crate::axo_settings::AxoSettings;
use crate::harness::HarnessStatus;
use indexmap::IndexMap;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Default timeout for `nix develop --command env -0` evaluations, in seconds.
/// 120s was too aggressive for cold stores pulling GUI deps (webkitgtk, gtk3,
/// rust toolchain); 600s leaves headroom while still catching true hangs.
pub const DEFAULT_NIX_EVAL_TIMEOUT_SECS: u64 = 600;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HarnessConfigRecord {
    pub harness_id: String,
    pub enabled: bool,
    pub binary_path_override: Option<String>,
    pub extra_args: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ShellConfigRecord {
    pub binary_path_override: Option<String>,
    pub extra_args: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum LspTraceLevel {
    #[default]
    Off,
    Messages,
    Verbose,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct FormattingLanguageSettings {
    pub formatter: String,
}

/// Keyed by language id. Values: `<integration_id>::<formatter_id>`, `lsp`, or `disabled`.
pub type FormattingSettings = BTreeMap<String, FormattingLanguageSettings>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LspServerConfigRecord {
    pub server_definition_id: String,
    pub enabled: bool,
    pub binary_path_override: Option<String>,
    pub extra_args: Vec<String>,
    pub trace: LspTraceLevel,
    pub settings: Option<Value>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum ExternalFolderOpenMode {
    #[default]
    NewWindow,
    FocusedWindow,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum ExternalFileOpenMode {
    #[default]
    PreferFolder,
    FocusedWindow,
    NewWindow,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum TabBeamPosition {
    #[default]
    Top,
    Bottom,
}

/// One paired `axome-server`, keyed by the `<server>` segment of `axome://<server>/…`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct RemoteSettings {
    /// `host:port` the daemon listens on.
    pub address: String,
    /// Pinned server certificate fingerprint, `SHA256:<64 lowercase hex>`.
    pub fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct WindowSettings {
    /// Theme preference. Current built-in value is system.
    pub theme: String,
    pub external_folder_open_mode: ExternalFolderOpenMode,
    pub external_file_open_mode: ExternalFileOpenMode,
    pub tab_beam_position: TabBeamPosition,
    /// Folder a new window or workbench opens on.
    pub home_folder: Option<String>,
    /// Show the Subscriptions usage applet at the foot of the sidebar rail.
    pub show_subscriptions_applet: bool,
    /// Usage percentage (1..=99) at which the Subscriptions applet warns; null disables warnings.
    #[schemars(range(min = 1, max = 99))]
    pub subscriptions_warn_at: Option<u8>,
}

impl Default for WindowSettings {
    fn default() -> Self {
        Self {
            theme: "system".to_string(),
            external_folder_open_mode: ExternalFolderOpenMode::default(),
            external_file_open_mode: ExternalFileOpenMode::default(),
            tab_beam_position: TabBeamPosition::default(),
            home_folder: None,
            show_subscriptions_applet: true,
            subscriptions_warn_at: Some(80),
        }
    }
}

/// Fonts for this desktop. Family names are freeform and go ahead of the
/// bundled fonts, which still cover names that are not installed.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct TypographySettings {
    /// Interface font family. Bundled default: Paper Mono UI.
    pub ui_font_family: String,
    /// Font family for the editor, diffs and monospace interface text. Bundled default: Paper Mono.
    pub code_font_family: String,
    /// Editor and diff font size in pixels.
    #[schemars(range(min = 6, max = 72))]
    pub code_font_size: u16,
    /// Terminal font family. Unset follows `codeFontFamily`.
    pub terminal_font_family: Option<String>,
    /// Terminal font size in pixels. Unset follows `codeFontSize`.
    #[schemars(range(min = 6, max = 72))]
    pub terminal_font_size: Option<u16>,
}

impl Default for TypographySettings {
    fn default() -> Self {
        Self {
            ui_font_family: "Paper Mono UI".to_string(),
            code_font_family: "Paper Mono".to_string(),
            code_font_size: 13,
            terminal_font_family: None,
            terminal_font_size: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NixSettings {
    #[schemars(range(min = 1))]
    pub eval_timeout_secs: u64,
}

impl Default for NixSettings {
    fn default() -> Self {
        Self {
            eval_timeout_secs: DEFAULT_NIX_EVAL_TIMEOUT_SECS,
        }
    }
}

/// VS Code's `files.exclude` defaults (files.contribution.ts) plus the
/// freedesktop per-mount trash dirs, which appear when a project sits at a
/// mount root. `.git` is never a useful explorer row; the rest are droppings.
pub const DEFAULT_EXPLORER_EXCLUDES: &[&str] = &[
    "**/.git",
    "**/.svn",
    "**/.hg",
    "**/.DS_Store",
    "**/Thumbs.db",
    "**/.Trash",
    "**/.Trash-*",
];

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ExplorerSettings {
    /// Globs hidden from the file explorer, matched against project-relative
    /// paths. Layers merge key by key; map a glob to false to keep it listed.
    pub exclude: BTreeMap<String, bool>,
    /// Hide entries matched by `.gitignore`. VS Code parity: off by default,
    /// so ignored entries are merely dimmed until the user opts in.
    pub exclude_gitignore: bool,
    /// Collapse single-child directory chains into one row ("src/lib").
    pub compact_folders: bool,
}

impl Default for ExplorerSettings {
    fn default() -> Self {
        Self {
            exclude: DEFAULT_EXPLORER_EXCLUDES
                .iter()
                .map(|glob| ((*glob).to_string(), true))
                .collect(),
            exclude_gitignore: false,
            compact_folders: true,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct GitSettings {
    /// Untracked files copied into new worktrees. Matching false entries veto
    /// matching true entries, including overlapping directory patterns.
    pub worktree_copy: BTreeMap<String, bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct HarnessSettings {
    pub enabled: bool,
    /// Optional harness executable override. Project settings can change what Axome executes.
    pub binary_path_override: Option<String>,
    /// Additional harness CLI args. Project settings can change what Axome executes.
    pub extra_args: Vec<String>,
    /// Keyed by preset name ([A-Za-z0-9_-]+).
    pub presets: BTreeMap<String, PresetSettings>,
}

impl Default for HarnessSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            binary_path_override: None,
            extra_args: Vec::new(),
            presets: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Default)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct PresetSettings {
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Default)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ShellSettings {
    pub binary_path_override: Option<String>,
    pub extra_args: Vec<String>,
    /// Preset launched by New Terminal (Ctrl+T); unset launches the bare shell.
    pub default_preset: Option<String>,
    /// Keyed by preset name ([A-Za-z0-9_-]+).
    pub presets: BTreeMap<String, ShellPresetSettings>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Default)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ShellPresetSettings {
    /// Shell program; bare names resolve on the folder PATH. Defaults to the base shell.
    pub command: Option<String>,
    /// Appended after `shell.extraArgs`.
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// Typed into the shell after every start, followed by a newline.
    pub startup: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Default)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct SessionsSettings {
    /// `<harness_id>` or `<harness_id>/<preset>`; launched by New Session and listed first.
    pub default_preset: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct LspServerSettings {
    pub enabled: bool,
    /// Optional language server executable override. Project settings can change what Axome executes.
    pub binary_path_override: Option<String>,
    /// Additional language server args. Project settings can change what Axome executes.
    pub extra_args: Vec<String>,
    pub trace: LspTraceLevel,
    /// Native LSP settings object/value sent to the language server.
    pub settings: Option<Value>,
}

impl Default for LspServerSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            binary_path_override: None,
            extra_args: Vec::new(),
            trace: LspTraceLevel::Off,
            settings: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Default, PartialEq)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct LspSettings {
    /// Keyed by integration catalog (`IntegrationService`) server_definition_id, formatted as
    /// `${integration_id}::${server_id}`.
    pub servers: BTreeMap<String, LspServerSettings>,
}

pub const MEMORY_BANK_NAME_PATTERN: &str = "^[a-z][a-z0-9-]*$";

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct MemorySettings {
    pub enabled: bool,
    pub semantic: bool,
    pub bank: String,
    pub exclude: bool,
    pub banks: IndexMap<String, MemoryBank>,
    pub capture: MemoryCapture,
}

impl Default for MemorySettings {
    fn default() -> Self {
        Self {
            enabled: false,
            semantic: true,
            bank: "main".to_string(),
            exclude: false,
            banks: IndexMap::new(),
            capture: MemoryCapture::default(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct MemoryBank {
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct MemoryCapture {
    pub compaction: bool,
    pub close: bool,
    pub notify: bool,
}

impl Default for MemoryCapture {
    fn default() -> Self {
        Self {
            compaction: true,
            close: true,
            notify: true,
        }
    }
}

/// Ghost-text suggestions while typing a prompt. Learned from prompts you submit; stays on this machine.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct PredictSettings {
    pub enabled: bool,
    /// Adds a small language model (145 MB download, runs on the CPU) for better completions and next-word suggestions.
    pub model: bool,
    /// Words suggested beyond the current one. Needs `model`.
    #[schemars(range(min = 0, max = 2))]
    pub next_words: u8,
    /// Minimum confidence (0.05..=0.95) to show a next-word suggestion. Lower shows more often.
    #[schemars(range(min = 0.05, max = 0.95))]
    pub next_word_threshold: f32,
}

impl Default for PredictSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            model: false,
            next_words: 1,
            next_word_threshold: 0.25,
        }
    }
}

/// # Axome settings
///
/// Project settings can override executable paths and args for harnesses and LSP servers. Only trust settings from repositories you trust.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Default)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct EffectiveSettings {
    pub axo: AxoSettings,
    pub memory: MemorySettings,
    pub predict: PredictSettings,
    pub window: WindowSettings,
    pub typography: TypographySettings,
    pub nix: NixSettings,
    pub explorer: ExplorerSettings,
    pub git: GitSettings,
    pub formatting: FormattingSettings,
    pub sessions: SessionsSettings,
    pub shell: ShellSettings,
    /// Keyed by harness id.
    pub harnesses: BTreeMap<String, HarnessSettings>,
    pub lsp: LspSettings,
    pub remotes: BTreeMap<String, RemoteSettings>,
}

impl EffectiveSettings {
    /// Builds default effective settings with LSP server IDs, formatting defaults,
    /// and harness IDs supplied by the integration catalog (`IntegrationService`).
    pub fn with_catalog_defaults<I, S>(
        server_definition_ids: I,
        formatting_defaults: &BTreeMap<String, String>,
        harness_ids: &[String],
    ) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut settings = Self::default();
        settings.lsp.servers = server_definition_ids
            .into_iter()
            .map(|id| (id.as_ref().to_string(), LspServerSettings::default()))
            .collect();
        settings.formatting = formatting_defaults
            .iter()
            .map(|(language, formatter)| {
                (
                    language.clone(),
                    FormattingLanguageSettings {
                        formatter: formatter.clone(),
                    },
                )
            })
            .collect();
        settings.harnesses = harness_ids
            .iter()
            .map(|id| (id.clone(), HarnessSettings::default()))
            .collect();
        settings
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SettingsLayerKind {
    Global,
    Folder,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum SettingsDiagnosticCode {
    /// The layer file could not be read or parsed.
    ParseError,
    /// A value was rejected: wrong type, out of range, bad enum, or null.
    InvalidValue,
    /// An unknown property, harness id, or LSP server id.
    UnknownKey,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SettingsDiagnosticSeverity {
    Warning,
    Error,
}

/// Which machine resolved the layer a diagnostic came from. A remote workspace
/// shows both at once: the daemon's layers plus this desktop's.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SettingsOrigin {
    /// Resolved by the process that produced the payload. For a remote
    /// workspace the desktop router retags the daemon's own as `Host`.
    Desktop,
    /// Resolved on the paired daemon that hosts the folder.
    Host,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SettingsDiagnostic {
    pub layer: SettingsLayerKind,
    pub origin: SettingsOrigin,
    pub path: String,
    pub pointer: String,
    pub code: SettingsDiagnosticCode,
    pub severity: SettingsDiagnosticSeverity,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SettingsChangedEvent {
    pub layer: SettingsLayerKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder_path: Option<String>,
    pub generation: u64,
    pub diagnostics: Vec<SettingsDiagnostic>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessSettingsEntry {
    pub harness: HarnessStatus,
    pub config: HarnessConfigRecord,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingsPayload {
    pub axo: AxoSettings,
    pub memory: MemorySettings,
    pub predict: PredictSettings,
    pub window: WindowSettings,
    pub typography: TypographySettings,
    pub nix: NixSettings,
    pub formatting: FormattingSettings,
    pub lsp: LspSettings,
    pub harnesses: Vec<HarnessSettingsEntry>,
    pub shell: ShellSettings,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EffectiveSettingsPayload {
    pub settings: EffectiveSettings,
    pub diagnostics: Vec<SettingsDiagnostic>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingsLayerPayload {
    pub path: String,
    pub loaded: bool,
    pub value: Value,
    pub diagnostics: Vec<SettingsDiagnostic>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShortcutsFilePayload {
    pub path: String,
    pub loaded: bool,
    pub value: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingsFileResult {
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchSettingsSectionInput {
    pub section: String,
    pub value: Value,
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_defaults_seed_lsp_servers_formatting_and_harnesses() {
        let settings = EffectiveSettings::with_catalog_defaults(
            ["dev.axome.vtsls::vtsls"],
            &BTreeMap::from([(
                "typescript".to_string(),
                "dev.axome.biome::biome".to_string(),
            )]),
            &["omp".into()],
        );

        assert_eq!(
            settings.lsp.servers["dev.axome.vtsls::vtsls"],
            LspServerSettings::default()
        );
        assert_eq!(
            settings.formatting["typescript"].formatter,
            "dev.axome.biome::biome"
        );
        assert!(settings.harnesses["omp"].enabled);
    }

    #[test]
    fn settings_payload_round_trips_global_lsp_defaults_and_overrides() {
        let mut settings = EffectiveSettings::with_catalog_defaults(
            [
                "dev.axome.vtsls::vtsls",
                "dev.axome.rust-analyzer::rust-analyzer",
            ],
            &BTreeMap::new(),
            &[],
        );
        settings
            .lsp
            .servers
            .get_mut("dev.axome.vtsls::vtsls")
            .unwrap()
            .extra_args = vec!["--stdio".to_string()];
        let payload = SettingsPayload {
            axo: settings.axo,
            memory: settings.memory,
            predict: settings.predict,
            window: settings.window,
            typography: settings.typography,
            nix: settings.nix,
            formatting: settings.formatting,
            lsp: settings.lsp,
            harnesses: Vec::new(),
            shell: settings.shell,
        };

        let value = serde_json::to_value(&payload).unwrap();
        assert_eq!(
            value["lsp"]["servers"]["dev.axome.rust-analyzer::rust-analyzer"],
            serde_json::to_value(LspServerSettings::default()).unwrap()
        );
        let restored: SettingsPayload = serde_json::from_value(value).unwrap();
        assert_eq!(restored.lsp, payload.lsp);
    }
}
