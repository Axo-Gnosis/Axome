use crate::axo_settings::{
    AxoAgyBinaryPolicy, AxoAgyCredentials, AxoModelPolicyRules, AxoPiCredentials, AxoProjectAccess,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoProvidersPayload {
    pub providers: Vec<AxoProvider>,
    #[serde(default)]
    pub policy_rules: AxoModelPolicyRules,
    pub models_file: AxoModelsFile,
    /// The host's pi bridge; project views share it.
    pub pi: AxoPiStatus,
    /// The host's Antigravity (`agy acp`) bridge; project views share it.
    pub agy: AxoAgyStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoAgyStatus {
    pub enabled: bool,
    pub binary: AxoAgyBinaryPolicy,
    pub credentials: AxoAgyCredentials,
    pub state: AxoAgyState,
    pub version: Option<String>,
    pub source: Option<AxoAgyBinarySource>,
    pub path: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AxoAgyState {
    Off,
    Installing,
    Ready,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AxoAgyBinarySource {
    System,
    Managed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoPiStatus {
    pub enabled: bool,
    pub credentials: AxoPiCredentials,
    pub state: AxoPiState,
    /// pi's credential directory exists (not proof of a login).
    pub set_up: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AxoPiState {
    Off,
    Starting,
    Running,
    Failed,
}

/// How pi signs in to a provider from Axome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AxoPiMethod {
    Oauth,
    ApiKey,
}

/// A provider pi can sign in to.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoPiSignInOption {
    /// pi's id, without the `pi-` prefix.
    pub provider: String,
    pub name: String,
    pub methods: Vec<AxoPiSignInMethod>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoPiSignInMethod {
    pub method: AxoPiMethod,
    pub label: String,
}

/// The `blocked_by` origin of Axome's own policy layer, which Settings edits; any other origin
/// blocks from outside it.
pub const POLICY_ORIGIN: &str = "Axome settings";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoProvider {
    pub id: String,
    /// Display name; the id when the provider has none.
    pub name: String,
    /// The service this provider reaches the models through, when it is not the provider itself.
    pub via: Option<String>,
    pub origin: Option<String>,
    pub origin_project: bool,
    pub hides: Option<AxoHiddenProvider>,
    /// How the provider can sign in; all absent means it needs no credential.
    pub methods: AxoAuthMethods,
    pub state: AxoAuthState,
    /// Where the credential a request would use comes from; `None` unless signed in.
    pub source: Option<AxoCredentialSource>,
    /// What the host may offer now.
    pub actions: AxoAuthActions,
    /// The local credential resolution failure, if any. Never proof a server refused a token.
    pub problem: Option<String>,
    pub supports_usage: bool,
    /// The row is an external driver backend, not a native provider.
    pub driver: bool,
    /// All known models, including those blocked by policy.
    pub models: u32,
    pub shown: u32,
    pub blocked_by: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoProviderModel {
    pub selector: String,
    pub id: String,
    pub name: String,
    pub context_window: u64,
    pub blocked_by: Vec<String>,
    /// Why a tick cannot show this model; `None` when its tick decides.
    pub lock: Option<AxoModelLock>,
}

/// Why a tick cannot show a model: it stays hidden whether it is ticked or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AxoModelLock {
    /// A policy layer other than Axome's settings blocks it (`blocked_by` names it).
    Foreign,
    /// A global or provider block regex matches it.
    Blocked,
    /// A global or provider allow list it must pass has no regex matching it.
    Excluded,
}

/// Which list of a regex rule scope an edit targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AxoModelRuleSide {
    Allow,
    Block,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AxoModelRuleOp {
    /// Appends the pattern unless that list already holds it.
    Add,
    /// Removes every copy of the pattern from that list.
    Remove,
}

/// Match counts for draft and saved regex rules over one scope's models.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoModelRulePreview {
    /// Per requested pattern, in order: why it is invalid, if it is.
    pub errors: Vec<Option<String>>,
    /// Per requested pattern, in order: its matches; `None` when invalid.
    pub matches: Vec<Option<u32>>,
    /// Models any valid pattern matches.
    pub union: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoAuthMethods {
    pub key: Option<AxoKeyAuth>,
    pub login: bool,
    pub external: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoKeyAuth {
    /// Environment variables checked in order.
    pub env: Vec<String>,
    /// The provider also runs without a key.
    pub optional: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AxoAuthState {
    SignedIn,
    SignedOut,
    NotNeeded,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoAuthActions {
    pub set_key: bool,
    pub login: bool,
    pub logout: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoAccountUsage {
    pub plan: Option<String>,
    pub account: Option<String>,
    pub limits: Vec<AxoUsageLimit>,
    pub fetched_at: Option<i64>,
    pub observed_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoUsageLimit {
    pub id: String,
    pub label: String,
    pub used: Option<f64>,
    /// Remaining provider-defined units as a decimal string, without JS number rounding.
    pub remaining: Option<String>,
    pub resets_at: Option<i64>,
    pub window_ms: Option<u64>,
    pub model: Option<String>,
    pub spend: Option<AxoUsageSpend>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoUsageSpend {
    pub used: f64,
    pub limit: Option<f64>,
    pub currency: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoModelsFile {
    pub path: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AxoCredentialSource {
    Config,
    ApiKey,
    Oauth,
    Env { name: String },
    External { label: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoLoginStarted {
    pub login_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum AxoLoginStatus {
    Pending { view: AxoLoginView },
    Done,
    Failed { message: String },
}

/// What a login in progress currently shows; each field holds the provider's latest request.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoLoginView {
    pub url: Option<AxoLoginUrl>,
    pub device_code: Option<AxoLoginDeviceCode>,
    pub progress: Option<String>,
    /// The one question waiting for an answer, if any.
    pub question: Option<AxoLoginQuestion>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoLoginUrl {
    pub url: String,
    pub instructions: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoLoginDeviceCode {
    pub user_code: String,
    pub verification_url: String,
    pub expires_in_seconds: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoLoginQuestion {
    pub id: u32,
    pub message: String,
    #[serde(flatten)]
    pub kind: AxoLoginQuestionKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AxoLoginQuestionKind {
    Prompt {
        placeholder: Option<String>,
        secret: bool,
    },
    Select {
        options: Vec<AxoLoginOption>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoLoginOption {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoKeywordInfo {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoSearchProviderStatus {
    pub id: String,
    pub label: String,
    pub requires_key: bool,
    pub env: Vec<String>,
    pub configured: bool,
    pub source: Option<AxoCredentialSource>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoDocsSourceInfo {
    pub key: String,
    pub kind: String,
    pub doc_path: String,
    pub sections: u32,
    pub stale: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoSearchEngine {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoWebToolsStatusPayload {
    pub search_providers: Vec<AxoSearchProviderStatus>,
    pub search_engines: Vec<AxoSearchEngine>,
    pub docs_sources: Vec<AxoDocsSourceInfo>,
    pub cache_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AxoEnabledExtension {
    pub id: String,
    #[serde(default)]
    pub group: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoExtensions {
    pub bun: AxoBun,
    pub host: Vec<AxoExtension>,
    pub project: Option<AxoProjectExtensions>,
    pub collisions: Vec<AxoProviderCollision>,
    pub diagnostics: Vec<AxoExtensionDiagnostic>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoBun {
    pub path: Option<String>,
    pub searched: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoProjectExtensions {
    pub folder: String,
    pub access: AxoProjectAccess,
    pub root_exists: bool,
    pub items: Vec<AxoExtension>,
    pub collisions: Vec<AxoProviderCollision>,
    pub diagnostics: Vec<AxoExtensionDiagnostic>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AxoExtensionOrigin {
    Installed,
    UserFolder,
    ProjectFolder,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AxoExtensionPhase {
    Cold,
    Installing,
    Starting,
    Ready,
    Restarting,
    Disabled,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoExtensionProblem {
    pub kind: AxoExtensionProblemKind,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AxoExtensionProblemKind {
    Bun,
    NotFound,
    Invalid,
    DependenciesMissing,
    DependencyInstall,
    Load,
    Crash,
    Setup,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoExtension {
    pub id: String,
    pub origin: AxoExtensionOrigin,
    pub enabled: bool,
    pub position: Option<u32>,
    pub group: Option<String>,
    pub phase: Option<AxoExtensionPhase>,
    pub problem: Option<AxoExtensionProblem>,
    pub adds: AxoExtensionAdds,
    pub install: Option<AxoExtensionInstall>,
    pub data_dir: String,
    pub failure: Option<AxoExtensionFailure>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AxoExtensionAdds {
    pub providers: Vec<AxoExtensionProvider>,
    pub tools: Vec<String>,
    pub commands: Vec<String>,
    pub tool_policy: Vec<String>,
    pub spawn_hook: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoExtensionProvider {
    pub id: String,
    pub models: u32,
    pub login: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoExtensionInstall {
    pub origin: String,
    pub revision: Option<String>,
    pub git_ref: Option<String>,
    pub url: Option<String>,
    pub installed_at: Option<i64>,
    pub previous: Option<AxoExtensionCopy>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoExtensionCopy {
    pub revision: Option<String>,
    pub installed_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoExtensionFailure {
    pub title: String,
    pub output: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoProviderCollision {
    pub provider: String,
    pub winner: String,
    pub hidden: AxoHiddenProvider,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all_fields = "camelCase",
    rename_all = "camelCase"
)]
pub enum AxoHiddenProvider {
    Extension { id: String },
    Loaded,
    Registered,
    Layer,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoExtensionDiagnostic {
    pub id: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoRunnerMemory {
    pub members: Vec<String>,
    pub group: Option<String>,
    pub pss_bytes: u64,
    pub project: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all_fields = "camelCase",
    rename_all = "camelCase"
)]
pub enum AxoExtensionSource {
    Folder {
        path: String,
    },
    Git {
        url: String,
        git_ref: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxoExtensionStage {
    pub stage_id: String,
    pub id: String,
    pub adds: AxoExtensionAdds,
    pub origin: String,
    pub revision: Option<String>,
    pub subject: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all_fields = "camelCase",
    rename_all = "camelCase"
)]
pub enum AxoInstallOutcome {
    Installed {
        id: String,
    },
    OriginChanged {
        installed: String,
        offered: String,
    },
    Failed {
        title: String,
        output: Option<String>,
    },
}
