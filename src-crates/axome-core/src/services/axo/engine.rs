use std::path::{Path, PathBuf};
use std::sync::Arc;

use axo::{Axo, JsonlStore};
use axo_ai::{CredentialStore, FileCredentialStore, Models, ModelsConfig, ModelsOptions};

use axome_protocol::{
    axo::POLICY_ORIGIN,
    axo_settings::{AxoAgySettings, AxoModelPolicy, AxoPiSettings},
};

use super::agy::AgyBridge;
use super::extensions::ExtensionService;
use super::pi::PiBridge;
use super::{
    axo_error,
    config::{read_optional, AxomeConfig, HostSettings},
};
use crate::{
    errors::ApiError,
    services::{app_state_kv::AppStateKvService, db::DatabaseService},
    HostDirs,
};

pub(crate) struct Engine {
    pub axo: Arc<Axo>,
    pub models: Arc<Models>,
    pub(super) bundled_skills: Vec<axo::context::skills::Skill>,
    pub(super) extensions: ExtensionService,
    pub(super) pi: PiBridge,
    pub(super) agy: AgyBridge,
    pub(super) policy: EnginePolicy,
}

/// The credential owner of the Axo-Extras subscription providers.
const EXTRAS_OWNER: &str = "axo-extras";

/// Registers the built-in subscription providers.
pub(super) fn register_providers(models: &Models) -> Result<(), ApiError> {
    let map_error = |error: axo_ai::Error| axo_error(error.into());
    let register = |provider| models.register(EXTRAS_OWNER, provider).map_err(map_error);
    register(axo_codex::provider(reqwest::Client::new()))?;
    register(axo_anthropic_auth::provider().map_err(map_error)?)?;
    Ok(())
}

pub(super) fn model(models: &Models, selector: &str) -> Option<Arc<axo_ai::Model>> {
    let (provider, id) = selector.split_once('/')?;
    models.lookup(provider, id)
}

/// Root of the axo session store.
pub(super) fn sessions_root(dirs: &HostDirs) -> PathBuf {
    dirs.data.join("axo").join("sessions")
}

impl Engine {
    /// Builds the engine; the `Option<String>` is the `models.jsonc` error when the file was
    /// rejected and built-in models were loaded instead.
    pub(super) async fn build(
        dirs: &HostDirs,
        store: Arc<JsonlStore>,
        db: &Arc<DatabaseService>,
        credentials: Arc<FileCredentialStore>,
        supervision: axo::Supervision,
        settings: &HostSettings,
        bun: Option<&Path>,
    ) -> Result<(Self, Option<String>), ApiError> {
        let data = dirs.data.join("axo");
        let cache = dirs.cache.join("axo");
        for path in [&data, &cache] {
            tokio::fs::create_dir_all(path).await.map_err(|source| {
                axo_error(axo::Error::Io {
                    path: path.clone(),
                    source,
                })
            })?;
        }
        // The last-picked fallback is gone; `defaultModel` replaced it.
        let _ = AppStateKvService::delete(db.write().conn(), "axo.lastExplicitModel");
        let config = AxomeConfig { dirs: dirs.clone() };
        let parsed = read_models_config(dirs)?;
        let credentials: Arc<dyn CredentialStore> = credentials;
        let load = |config| {
            Models::load(ModelsOptions {
                cache_dir: Some(cache.clone()),
                extended_context: settings.extended_context,
                config,
                credentials: credentials.clone(),
                http_client: None,
                websocket_client: None,
            })
        };
        let loaded = match parsed {
            Ok(config) => load(config).await,
            Err(error) => Err(error),
        };
        let (models, models_error) = match loaded {
            Ok(models) => (models, None),
            Err(error) => {
                let message = error.to_string();
                tracing::warn!(path = %dirs.models_path().display(), %message, "Loading built-in models after model configuration failure");
                (
                    load(ModelsConfig::default())
                        .await
                        .map_err(|error| axo_error(error.into()))?,
                    Some(message),
                )
            }
        };
        // ponytail: Models::load may discover a blocked config provider once at startup, before
        // the layer exists. Pass initial rules through ModelsOptions if that matters.
        let policy = EnginePolicy::new(&models);
        // A policy that cannot be read or compiled blocks nothing rather than failing the build.
        if let Err(error) = settings
            .policy()
            .and_then(|settings| policy.apply(settings))
        {
            tracing::warn!(%error, "model policy not applied");
        }
        register_providers(&models)?;
        let models = Arc::new(models);
        let axo = Arc::new(
            Axo::builder(models.clone(), store)
                .config(Arc::new(config))
                .cache_dir(cache)
                .supervision(supervision)
                .build(),
        );
        // Before the extensions, so their layers resolve above pi's.
        let pi = PiBridge::new(AxoPiSettings {
            enabled: false,
            ..Default::default()
        });
        // A pi failure is recorded on the bridge; it never blocks the other providers.
        match &settings.pi {
            Ok(settings) => {
                pi.apply(&models, axo.supervisor(), dirs, *settings, bun)
                    .await;
            }
            Err(error) => tracing::warn!(%error, "pi configuration failed"),
        }
        let agy = AgyBridge::new(AxoAgySettings::default());
        let bundled_skills = super::bundled::ensure_bundled_skills(&dirs.cache)?;
        let extensions = ExtensionService::new(axo.clone(), dirs, bun).await?;
        Ok((
            Self {
                axo,
                models,
                bundled_skills,
                extensions,
                pi,
                agy,
                policy,
            },
            models_error,
        ))
    }
}

/// Applies `models.jsonc` and `extendedContext` to the live registry. `Some(message)` when the
/// file is invalid or the reload fails; the registry then keeps its last good state.
pub(super) async fn reload(
    models: &Models,
    dirs: &HostDirs,
    extended_context: bool,
) -> Result<Option<String>, ApiError> {
    let config = match read_models_config(dirs)? {
        Ok(config) => config,
        Err(error) => return Ok(Some(error.to_string())),
    };
    Ok(models
        .reload(config, extended_context)
        .await
        .err()
        .map(|error| error.to_string()))
}

/// Reads and parses `models.jsonc`; a missing file is the default config. The outer error is
/// I/O, the inner one a parse error.
fn read_models_config(dirs: &HostDirs) -> Result<Result<ModelsConfig, axo_ai::Error>, ApiError> {
    Ok(
        match read_optional(&dirs.models_path()).map_err(axo_error)? {
            Some(text) => ModelsConfig::parse_jsonc(&text),
            None => Ok(ModelsConfig::default()),
        },
    )
}

/// The one layer `axo.modelPolicy` drives, applied to the base view, and the settings policy
/// it holds. Both change together under one lock, so a reader never pairs the layer's state
/// with a different policy than the one that produced it.
pub(crate) struct EnginePolicy {
    layer: axo_ai::ModelPolicyLayer,
    // Held only for synchronous steps: replacing the layer, or reading against it.
    state: parking_lot::Mutex<PolicyState>,
}

#[derive(Default)]
struct PolicyState {
    applied: AxoModelPolicy,
    /// The last policy that did not compile (a hand-edited regex), so it is reported once
    /// instead of on every engine acquisition.
    refused: Option<AxoModelPolicy>,
}

impl EnginePolicy {
    /// Attaches Axome's policy layer to `models`, admitting everything.
    pub(crate) fn new(models: &Models) -> Self {
        Self {
            layer: models.policy_layer(POLICY_ORIGIN),
            state: Default::default(),
        }
    }

    /// Replaces the layer when `policy` is new; `true` when it changed. On a compile failure
    /// the last applied policy stays in effect.
    pub(super) fn apply(&self, policy: &AxoModelPolicy) -> Result<bool, ApiError> {
        let mut state = self.state.lock();
        if state.applied == *policy {
            return Ok(false);
        }
        if let Err(error) = self.layer.replace(super::policy::rules(policy)) {
            state.refused = Some(policy.clone());
            return Err(ApiError::InvalidArgument(format!(
                "axo.modelPolicy: {error}"
            )));
        }
        state.applied = policy.clone();
        Ok(true)
    }

    /// Whether `policy` needs no further `apply`: it is applied, or was already refused.
    pub(super) fn settled(&self, policy: &AxoModelPolicy) -> bool {
        let state = self.state.lock();
        state.applied == *policy || state.refused.as_ref() == Some(policy)
    }

    /// Runs `read` against the applied policy, which cannot change until it returns.
    pub(super) fn with_applied<T>(&self, read: impl FnOnce(&AxoModelPolicy) -> T) -> T {
        read(&self.state.lock().applied)
    }
}
