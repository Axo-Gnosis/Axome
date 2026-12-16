use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use axo::{EnvMap, ExecEnv, Resolved};
use parking_lot::Mutex;
use tokio_util::sync::CancellationToken;

use crate::services::db::DatabaseService;
use crate::services::env::{folder_nix, resolve_bun, EnvironmentService};

/// The Bun that runs host helpers: `explicit`, else one bundled beside Axome, else `PATH`'s;
/// with the places searched.
pub(super) fn bun_path(explicit: Option<&Path>) -> (Option<PathBuf>, Vec<PathBuf>) {
    resolve_bun(
        explicit,
        std::env::current_exe().ok().as_deref(),
        &EnvironmentService::current().base,
    )
}

/// The environment of a Bun helper process (extension runners, the pi bridge): the base
/// environment minus `AXOME_*`, with `bun`'s directory first on `PATH`.
pub(super) fn helper_env(bun: Option<&Path>) -> EnvMap {
    let base_env = &EnvironmentService::current().base;
    let mut env: EnvMap = base_env
        .iter()
        .filter(|(key, _)| !key.starts_with("AXOME_"))
        .map(|(key, value)| (key.into(), value.into()))
        .collect();
    if let Some(parent) = bun.and_then(Path::parent) {
        match std::env::join_paths(
            std::iter::once(parent.to_owned()).chain(
                base_env
                    .get("PATH")
                    .into_iter()
                    .flat_map(|value| std::env::split_paths(OsStr::new(value))),
            ),
        ) {
            Ok(path) => {
                env.insert("PATH".into(), path);
            }
            Err(error) => {
                tracing::warn!(%error, "Bun directory cannot be put on the extension runner PATH")
            }
        }
    }
    env
}

pub(crate) struct FolderExecEnv {
    db: Arc<DatabaseService>,
    folder: PathBuf,
    cached: Mutex<Option<Resolved>>,
}

impl FolderExecEnv {
    pub(crate) fn new(db: Arc<DatabaseService>, folder: PathBuf) -> Self {
        Self {
            db,
            folder,
            cached: Mutex::new(None),
        }
    }
}

#[async_trait]
impl ExecEnv for FolderExecEnv {
    async fn resolve(
        &self,
        _cwd: &Path,
        _cancel: &CancellationToken,
        _progress: &(dyn for<'a> Fn(&'a str) + Send + Sync),
    ) -> Resolved {
        let mut cached = self.cached.lock();
        if let Some(resolved) = cached.as_ref() {
            return resolved.clone();
        }
        let nix = folder_nix(&self.db, &self.folder);
        let env: EnvMap = EnvironmentService::current()
            .with_nix(nix.as_ref())
            .into_iter()
            .map(|(key, value)| (key.into(), value.into()))
            .collect();
        let resolved = Resolved {
            env: Arc::new(env),
            notice: None,
            prompt_note: nix.is_some().then(|| {
                format!(
                    "Commands run inside the Nix dev shell of {}; its tools are already on PATH.",
                    self.folder.display()
                )
            }),
        };
        *cached = Some(resolved.clone());
        resolved
    }

    fn invalidate(&self) {
        *self.cached.lock() = None;
    }
}
