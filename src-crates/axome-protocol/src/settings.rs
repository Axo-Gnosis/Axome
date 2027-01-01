use crate::{axo_settings::AxoSettings, share::ArtifactExpiry};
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

/// One directly paired machine, keyed by its display name.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct MachineSettings {
    /// Machine id: 64 lowercase hex.
    pub id: String,
    /// `host:port` hints tried directly. May be empty when a relay is shared.
    pub addresses: Vec<String>,
}

/// One subscription usage limit pinned to the Subscriptions rail applet for a host.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PinnedUsageLimit {
    pub provider_id: String,
    pub limit_id: String,
}

/// Desktop theme polarity preference stored in `settings.jsonc`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

pub const DEFAULT_LIGHT_BG: &str = "#f4efeb";
pub const DEFAULT_LIGHT_FG: &str = "#1e1815";
pub const DEFAULT_LIGHT_ACCENT: &str = "#a64b2a";

pub const DEFAULT_DARK_BG: &str = "#131313";
pub const DEFAULT_DARK_FG: &str = "#e2e2e2";
pub const DEFAULT_DARK_ACCENT: &str = "#ffb59f";

/// Three-color seed palette for one polarity (light or dark).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ThemePalette {
    /// Base canvas background color (`#rrggbb`).
    pub background: String,
    /// Primary text foreground color (`#rrggbb`).
    pub foreground: String,
    /// Primary accent color (`#rrggbb`).
    pub accent: String,
}

impl ThemePalette {
    pub fn default_light() -> Self {
        Self {
            background: DEFAULT_LIGHT_BG.to_string(),
            foreground: DEFAULT_LIGHT_FG.to_string(),
            accent: DEFAULT_LIGHT_ACCENT.to_string(),
        }
    }

    pub fn default_dark() -> Self {
        Self {
            background: DEFAULT_DARK_BG.to_string(),
            foreground: DEFAULT_DARK_FG.to_string(),
            accent: DEFAULT_DARK_ACCENT.to_string(),
        }
    }
}

/// Contents of `~/.config/axome/theme.jsonc`. Separate from `settings.jsonc` so
/// Nix, Home Manager, Stylix, or Matugen can manage colors without clobbering
/// user settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ThemeFile {
    #[serde(default = "ThemePalette::default_light")]
    pub light: ThemePalette,
    #[serde(default = "ThemePalette::default_dark")]
    pub dark: ThemePalette,
}

impl Default for ThemeFile {
    fn default() -> Self {
        Self {
            light: ThemePalette::default_light(),
            dark: ThemePalette::default_dark(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ThemeFilePayload {
    pub path: String,
    pub loaded: bool,
    pub read_only: bool,
    pub theme: ThemeFile,
}

pub const DEFAULT_BACKGROUND: &str = "tidal-stipple";
pub const DEFAULT_BACKGROUND_OPACITY: u8 = 100;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundEntry {
    pub id: String,
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundContent {
    pub id: String,
    pub html: String,
}

pub fn is_valid_background_id(id: &str) -> bool {
    if id.is_empty()
        || id.starts_with('.')
        || id.contains('/')
        || id.contains('\\')
        || id.contains('\0')
    {
        return false;
    }
    let Some(stem) = id.strip_suffix(".html") else {
        return false;
    };
    !stem.is_empty() && stem != "." && stem != ".."
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct WindowSettings {
    /// Theme polarity preference (`system`, `light`, or `dark`).
    pub theme: ThemeMode,
    /// Chat background effect: a bundled ID (`"tidal-stipple"`, `"alpine-firewatch"`, `"botanical-glasshouse"`, `"harbor-lanterns"`, `"rain-koi-pond"`, `"starfall-astrolabe"`), `"none"`, `"random"`, or `<name>.html` under `~/.config/axome/backgrounds/`.
    pub background: String,
    /// Chat background opacity percentage (`10..=100`).
    #[schemars(range(min = 10, max = 100))]
    pub background_opacity: u8,
    /// Show the Subscriptions usage applet at the foot of the sidebar rail.
    pub show_subscriptions_applet: bool,
    /// Usage percentage (1..=99) at which the Subscriptions applet warns; null disables warnings.
    #[schemars(range(min = 1, max = 99))]
    pub subscriptions_warn_at: Option<u8>,
    /// Per-host pinned limit for the Subscriptions rail applet (`""` for local, server id for paired hosts).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub subscriptions_pinned_limits: BTreeMap<String, PinnedUsageLimit>,
}

impl Default for WindowSettings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::System,
            background: DEFAULT_BACKGROUND.to_string(),
            background_opacity: DEFAULT_BACKGROUND_OPACITY,
            show_subscriptions_applet: true,
            subscriptions_warn_at: Some(80),
            subscriptions_pinned_limits: BTreeMap::new(),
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
/// freedesktop per-mount trash dirs, which appear when a folder sits at a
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
    /// Globs hidden from the file explorer, matched against folder-relative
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

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct LspServerSettings {
    pub enabled: bool,
    /// Optional language server executable override. Folder settings can change what Axome executes.
    pub binary_path_override: Option<String>,
    /// Additional language server args. Folder settings can change what Axome executes.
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

/// How secret-scan findings affect artifact publishing.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SecretPolicy {
    #[default]
    WarnConfirm,
    HardBlock,
}

/// Global defaults for publishing artifacts via `axome-share`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ShareSettings {
    pub default_expiry: ArtifactExpiry,
    pub scrub_local_paths: bool,
    pub secret_policy: SecretPolicy,
    pub allow_auto_approve: bool,
}

impl Default for ShareSettings {
    fn default() -> Self {
        Self {
            default_expiry: ArtifactExpiry::Days30,
            scrub_local_paths: true,
            secret_policy: SecretPolicy::WarnConfirm,
            allow_auto_approve: true,
        }
    }
}

/// # Axome settings
///
/// Folder settings can override executable paths and args for LSP servers. Only trust settings from repositories you trust.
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
    pub shell: ShellSettings,
    pub lsp: LspSettings,
    pub machines: BTreeMap<String, MachineSettings>,
    pub sharing: ShareSettings,
}

impl EffectiveSettings {
    /// Builds default effective settings with LSP server IDs and formatting defaults
    /// supplied by the integration catalog (`IntegrationService`).
    pub fn with_catalog_defaults<I, S>(
        server_definition_ids: I,
        formatting_defaults: &BTreeMap<String, String>,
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
    /// An unknown property, formatting language, or LSP server ID.
    UnknownKey,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SettingsDiagnosticSeverity {
    Warning,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SettingsDiagnostic {
    pub layer: SettingsLayerKind,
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
pub struct SettingsPayload {
    pub axo: AxoSettings,
    pub memory: MemorySettings,
    pub predict: PredictSettings,
    pub window: WindowSettings,
    pub typography: TypographySettings,
    pub nix: NixSettings,
    pub formatting: FormattingSettings,
    pub lsp: LspSettings,
    pub shell: ShellSettings,
    pub sharing: ShareSettings,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EffectiveSettingsPayload {
    pub settings: EffectiveSettings,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_defaults_seed_lsp_servers_and_formatting() {
        let settings = EffectiveSettings::with_catalog_defaults(
            ["dev.axome.vtsls::vtsls"],
            &BTreeMap::from([(
                "typescript".to_string(),
                "dev.axome.biome::biome".to_string(),
            )]),
        );

        assert_eq!(
            settings.lsp.servers["dev.axome.vtsls::vtsls"],
            LspServerSettings::default()
        );
        assert_eq!(
            settings.formatting["typescript"].formatter,
            "dev.axome.biome::biome"
        );
    }

    #[test]
    fn settings_payload_round_trips_global_lsp_defaults_and_overrides() {
        let mut settings = EffectiveSettings::with_catalog_defaults(
            [
                "dev.axome.vtsls::vtsls",
                "dev.axome.rust-analyzer::rust-analyzer",
            ],
            &BTreeMap::new(),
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
            shell: settings.shell,
            sharing: settings.sharing,
        };

        let value = serde_json::to_value(&payload).unwrap();
        assert_eq!(
            value["lsp"]["servers"]["dev.axome.rust-analyzer::rust-analyzer"],
            serde_json::to_value(LspServerSettings::default()).unwrap()
        );
        let restored: SettingsPayload = serde_json::from_value(value).unwrap();
        assert_eq!(restored.lsp, payload.lsp);
    }

    #[test]
    fn validates_background_ids_strictly() {
        assert!(is_valid_background_id("rain-ripples.html"));
        assert!(is_valid_background_id("StarField_2.html"));
        assert!(!is_valid_background_id(""));
        assert!(!is_valid_background_id(".hidden.html"));
        assert!(!is_valid_background_id(".html"));
        assert!(!is_valid_background_id("../escape.html"));
        assert!(!is_valid_background_id("sub/dir.html"));
        assert!(!is_valid_background_id("sub\\dir.html"));
        assert!(!is_valid_background_id("style.css"));
        assert!(!is_valid_background_id("rain.HTML"));
    }
}
