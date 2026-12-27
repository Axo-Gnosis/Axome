use crate::axo::AxoEnabledExtension;
use indexmap::IndexMap;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Where accepted plans are saved when `plansDir` is unset.
pub const DEFAULT_PLANS_DIR: &str = ".axome/plans";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AxoSettings {
    pub extensions: Vec<AxoEnabledExtension>,
    pub project_extensions: IndexMap<String, Vec<AxoEnabledExtension>>,
    pub default_model: Option<String>,
    /// Axome-owned: persona for new chats; axo ignores the key.
    pub default_agent: Option<String>,
    /// Axome-owned: folder for chats started without one, absolute or starting with `~/`.
    /// Unset means `~/Axome`; axo ignores the key.
    pub home_folder: Option<String>,
    /// Axome-owned: where accepted plans are saved, relative to the folder or absolute; axo ignores the key.
    pub plans_dir: String,
    /// Axome-owned: title and icon new chats from their first reply; axo ignores the key.
    pub generate_titles: bool,
    pub model_roles: IndexMap<String, String>,
    pub service_tier: AxoServiceTierSettings,
    pub cache_ttl: AxoCacheTtlSettings,
    pub cache_warming: AxoCacheWarming,
    pub home_agents_dir: bool,
    pub steering_mode: AxoQueueMode,
    pub follow_up_mode: AxoQueueMode,
    pub context_files: IndexMap<String, bool>,
    pub nested_context_files: bool,
    pub extended_context: bool,
    pub bash: AxoBashSettings,
    pub ask: AxoAskSettings,
    pub read: AxoReadSettings,
    pub codemode: AxoCodemodeSettings,
    pub project: AxoProjectSettings,
    pub compaction: AxoCompactionSettings,
    pub retry: AxoRetrySettings,
    pub subagents: AxoSubagentSettings,
    pub keywords: AxoKeywordSettings,
    pub web_search: AxoWebSearchSettings,
    pub docs: AxoDocsSettings,
    pub browser: AxoBrowserSettings,
    /// Axome-owned: the pi bridge; axo ignores the key.
    pub pi: AxoPiSettings,
    /// Axome-owned: the Antigravity (agy) ACP bridge; axo ignores the key.
    pub agy: AxoAgySettings,
    /// Axome-owned: the global model policy layer; axo ignores the key.
    pub model_policy: AxoModelPolicy,
}

impl Default for AxoSettings {
    fn default() -> Self {
        Self {
            extensions: Vec::new(),
            project_extensions: IndexMap::new(),
            default_model: None,
            default_agent: None,
            home_folder: None,
            plans_dir: DEFAULT_PLANS_DIR.to_owned(),
            generate_titles: true,
            model_roles: IndexMap::new(),
            service_tier: AxoServiceTierSettings::default(),
            cache_ttl: AxoCacheTtlSettings::default(),
            cache_warming: AxoCacheWarming::default(),
            home_agents_dir: false,
            steering_mode: AxoQueueMode::All,
            follow_up_mode: AxoQueueMode::OneAtATime,
            context_files: [
                "AGENTS.md",
                "AGENTS.local.md",
                "CLAUDE.md",
                "CLAUDE.local.md",
                ".agents/AGENTS.md",
            ]
            .into_iter()
            .map(|name| (name.to_owned(), true))
            .collect(),
            nested_context_files: true,
            extended_context: false,
            bash: AxoBashSettings::default(),
            ask: AxoAskSettings::default(),
            read: AxoReadSettings::default(),
            codemode: AxoCodemodeSettings::default(),
            project: AxoProjectSettings::default(),
            compaction: AxoCompactionSettings::default(),
            retry: AxoRetrySettings::default(),
            subagents: AxoSubagentSettings::default(),
            keywords: AxoKeywordSettings::default(),
            web_search: AxoWebSearchSettings::default(),
            docs: AxoDocsSettings::default(),
            browser: AxoBrowserSettings::default(),
            pi: AxoPiSettings::default(),
            agy: AxoAgySettings::default(),
            model_policy: AxoModelPolicy::default(),
        }
    }
}

/// A `block` entry: exact `provider` or `provider/model` (`*` is an ordinary character), as
/// axo validates it, for the settings schema.
pub const MODEL_POLICY_BLOCK_PATTERN: &str = "^[^/]+(/.+)?$";

/// Regex allow/block rules for one scope. Non-empty `allow` admits only matches;
/// `block` always hides matches.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AxoModelRuleList {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub block: Vec<String>,
}

impl AxoModelRuleList {
    pub fn is_empty(&self) -> bool {
        self.allow.is_empty() && self.block.is_empty()
    }
}

/// Independent global (`provider/model`) and per-provider (model id) regex rules.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AxoModelPolicyRules {
    /// Global regexes matched against `provider/model`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
    /// Global regexes matched against `provider/model`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub block: Vec<String>,
    /// Per-provider regexes matched against that provider's model ids only.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub providers: BTreeMap<String, AxoModelRuleList>,
}

impl AxoModelPolicyRules {
    pub fn is_empty(&self) -> bool {
        self.allow.is_empty()
            && self.block.is_empty()
            && self.providers.values().all(AxoModelRuleList::is_empty)
    }

    pub fn prune(&mut self) {
        self.providers.retain(|_, rules| !rules.is_empty());
    }
}

/// Which models Axome's global policy layer admits: everything except the unticked `block`
/// entries, further restricted by the regex `rules`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AxoModelPolicy {
    /// Exact `provider` or `provider/model` entries hidden from every view.
    pub block: Vec<String>,
    /// Independent global and per-provider regex allow/block rules.
    #[serde(default, skip_serializing_if = "AxoModelPolicyRules::is_empty")]
    pub rules: AxoModelPolicyRules,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AxoServiceTierSettings {
    pub on_model_change: AxoTierOnModelChange,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AxoCacheTtlSettings {
    /// `None` picks 1h on subscription Anthropic routes, 5m otherwise.
    pub root: Option<AxoCacheTtl>,
    pub child: AxoCacheTtl,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum AxoCacheTtl {
    #[default]
    #[serde(rename = "5m")]
    Short,
    #[serde(rename = "1h")]
    Long,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AxoCacheWarming {
    Off,
    Streaming,
    #[default]
    Idle,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AxoTierOnModelChange {
    #[default]
    Reset,
    Keep,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AxoSubagentTier {
    #[default]
    Standard,
    Inherit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum AxoQueueMode {
    All,
    OneAtATime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AxoDevShellMode {
    Off,
    Direnv,
    Nix,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AxoProjectAccess {
    Ignore,
    Read,
    Trust,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AxoSummaryRequest {
    Live,
    Separate,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum AxoContextFiles {
    Switch(bool),
    Names(IndexMap<String, bool>),
    Nested(AxoNestedTag),
}

/// The wire spelling of axo's `ContextFiles::Nested`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum AxoNestedTag {
    #[serde(rename = "nested")]
    Nested,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AxoBashSettings {
    pub dev_shell: AxoDevShellMode,
    pub dev_shell_ref: String,
    pub dev_shell_watch: Vec<String>,
    pub dev_shell_timeout_ms: u64,
    pub ci: bool,
    pub promote_after_ms: u64,
    pub block_tool_views: bool,
}

impl Default for AxoBashSettings {
    fn default() -> Self {
        Self {
            dev_shell: AxoDevShellMode::Off,
            dev_shell_ref: ".#default".to_owned(),
            dev_shell_watch: Vec::new(),
            dev_shell_timeout_ms: 600_000,
            ci: true,
            promote_after_ms: 60_000,
            block_tool_views: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AxoAskSettings {
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AxoReadSettings {
    pub outline_min_bytes: u64,
}

impl Default for AxoReadSettings {
    fn default() -> Self {
        Self {
            outline_min_bytes: 24_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AxoCodemodeSettings {
    /// Offer axo's `codemode` JavaScript sandbox tool; on by default (user-only setting).
    pub enabled: bool,
    pub promote_after_ms: u64,
    pub cpu_ms: u64,
    pub memory_mb: u32,
    pub max_calls: u32,
    pub max_in_flight: u32,
    pub max_output_tokens: u32,
}

impl Default for AxoCodemodeSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            promote_after_ms: 60_000,
            cpu_ms: 30_000,
            memory_mb: 256,
            max_calls: 1000,
            max_in_flight: 16,
            max_output_tokens: 10_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AxoProjectSettings {
    pub files: AxoProjectFiles,
    pub access: AxoProjectAccess,
    pub paths: IndexMap<String, AxoProjectAccess>,
}

impl Default for AxoProjectSettings {
    fn default() -> Self {
        Self {
            files: AxoProjectFiles::default(),
            access: AxoProjectAccess::Read,
            paths: IndexMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AxoProjectFiles {
    pub skills: bool,
    pub config: bool,
}

impl Default for AxoProjectFiles {
    fn default() -> Self {
        Self {
            skills: true,
            config: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AxoCompactionSettings {
    pub enabled: bool,
    pub max_context: Option<u64>,
    pub reserve_tokens: Option<u64>,
    pub keep_recent_tokens: Option<u64>,
    pub summary_request: AxoSummaryRequest,
}

impl Default for AxoCompactionSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            max_context: Some(400_000),
            reserve_tokens: None,
            keep_recent_tokens: None,
            summary_request: AxoSummaryRequest::Live,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AxoRetrySettings {
    pub max_retries: u32,
    pub base_delay_ms: u64,
    pub max_delay_ms: u64,
}

impl Default for AxoRetrySettings {
    fn default() -> Self {
        Self {
            max_retries: 3,
            base_delay_ms: 2_000,
            max_delay_ms: 60_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AxoSubagentSettings {
    pub max_depth: u32,
    pub max_concurrent: usize,
    pub max_turns: u32,
    pub default_model: Option<String>,
    pub models: IndexMap<String, String>,
    pub service_tier: AxoSubagentTier,
    pub context_files: AxoContextFiles,
}

impl Default for AxoSubagentSettings {
    fn default() -> Self {
        Self {
            max_depth: 1,
            max_concurrent: 8,
            max_turns: 200,
            default_model: None,
            models: IndexMap::new(),
            service_tier: AxoSubagentTier::default(),
            context_files: AxoContextFiles::Nested(AxoNestedTag::Nested),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AxoKeywordSettings {
    pub enabled: bool,
    pub disabled: Vec<String>,
}

impl Default for AxoKeywordSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            disabled: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AxoWebSearchSettings {
    pub enabled: bool,
    pub providers: Vec<String>,
    pub searxng_url: Option<String>,
    pub grounded_model: Option<String>,
}

impl Default for AxoWebSearchSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            providers: Vec::new(),
            searxng_url: None,
            grounded_model: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AxoDocsSettings {
    pub enabled: bool,
    pub ttl_hours: u32,
    pub retention_days: u32,
    pub sources: Vec<String>,
}

impl Default for AxoDocsSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            ttl_hours: 24,
            retention_days: 30,
            sources: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AxoPiSettings {
    /// Publish pi's signed-in accounts as providers. Default true.
    pub enabled: bool,
    /// Where pi keeps logins: shared with an installed pi, or separate files Axome owns.
    pub credentials: AxoPiCredentials,
}

impl Default for AxoPiSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            credentials: AxoPiCredentials::Shared,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum AxoPiCredentials {
    #[default]
    Shared,
    Separate,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AxoAgySettings {
    /// Publish Google Antigravity (`agy acp`) as a driver backend. Default false.
    pub enabled: bool,
    /// Which `agy` binary the bridge may run.
    pub binary: AxoAgyBinaryPolicy,
    /// Where `agy` keeps logins: shared with the system `agy` CLI, or separate files Axome owns.
    pub credentials: AxoAgyCredentials,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum AxoAgyCredentials {
    #[default]
    Shared,
    Separate,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AxoAgyBinaryPolicy {
    #[default]
    Auto,
    SystemOnly,
    ManagedOnly,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AxoBrowserSettings {
    pub enabled: bool,
    pub headless: bool,
    pub cdp_url: Option<String>,
    pub executable_path: Option<String>,
    pub idle_close_secs: u64,
}

impl Default for AxoBrowserSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            headless: true,
            cdp_url: None,
            executable_path: None,
            idle_close_secs: 1800,
        }
    }
}
