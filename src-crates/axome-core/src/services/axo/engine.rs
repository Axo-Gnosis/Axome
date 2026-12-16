use std::path::{Path, PathBuf};
use std::sync::Arc;

use axo::{Axo, JsonlStore};
use axo_ai::{CredentialStore, FileCredentialStore, Models, ModelsConfig, ModelsOptions};

use axome_protocol::axo_settings::AxoPiSettings;

use super::extensions::ExtensionService;
use super::pi::PiBridge;
use super::{
    axo_error,
    config::{read_optional, AxomeConfig},
};
use crate::{errors::ApiError, services::db::DatabaseService, HostDirs};

pub(crate) struct Engine {
    pub axo: Arc<Axo>,
    pub models: Arc<Models>,
    pub(super) extensions: ExtensionService,
    pub(super) pi: PiBridge,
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
    pub(crate) async fn build(
        dirs: &HostDirs,
        db: &Arc<DatabaseService>,
        credentials: Arc<FileCredentialStore>,
        supervision: axo::Supervision,
        extended_context: bool,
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
        let config = AxomeConfig {
            dirs: dirs.clone(),
            db: db.clone(),
        };
        let parsed = read_models_config(dirs)?;
        let credentials: Arc<dyn CredentialStore> = credentials;
        let load = |config| {
            Models::load(ModelsOptions {
                cache_dir: Some(cache.clone()),
                extended_context,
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
        register_providers(&models)?;
        let models = Arc::new(models);
        let axo = Arc::new(
            Axo::builder(
                models.clone(),
                Arc::new(JsonlStore::new(sessions_root(dirs))),
            )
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
        if let Err(error) = pi.apply(&models, axo.supervisor(), dirs, bun).await {
            tracing::warn!(%error, "pi configuration failed");
        }
        let extensions = ExtensionService::new(axo.clone(), dirs, bun).await?;
        Ok((
            Self {
                axo,
                models,
                extensions,
                pi,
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

/// The global `axo.pi` settings; projects cannot change them.
pub(super) fn read_pi_settings(dirs: &HostDirs) -> Result<AxoPiSettings, ApiError> {
    super::config::read_settings(
        &dirs.settings_path(),
        axome_protocol::settings::SettingsLayerKind::Global,
    )
    .map_err(axo_error)?
    .and_then(|mut settings| settings.get_mut("pi").map(serde_json::Value::take))
    .filter(|value| !value.is_null())
    .map(serde_json::from_value)
    .transpose()
    .map(Option::unwrap_or_default)
    .map_err(|error| ApiError::InvalidArgument(format!("axo.pi: {error}")))
}

pub(super) fn read_extended_context(dirs: &HostDirs) -> Result<bool, ApiError> {
    Ok(super::config::read_settings(
        &dirs.settings_path(),
        axome_protocol::settings::SettingsLayerKind::Global,
    )
    .map_err(axo_error)?
    .as_ref()
    .and_then(|settings| settings.get("extendedContext"))
    .and_then(serde_json::Value::as_bool)
    .unwrap_or(false))
}
