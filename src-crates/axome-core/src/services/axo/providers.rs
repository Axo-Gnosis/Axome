use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use axo_ai::{
    AccountUsage, AuthMethodInfo, AuthState, CredentialSource, Models, ModelsSnapshot,
    ProviderInfo, ProviderStatus,
};
use axome_protocol::axo::*;
use axome_protocol::axo_settings::AxoModelPolicy;

use super::AxoService;
use crate::errors::ApiError;

fn convert_auth_state(state: AuthState) -> AxoAuthState {
    match state {
        AuthState::SignedIn => AxoAuthState::SignedIn,
        AuthState::SignedOut => AxoAuthState::SignedOut,
        AuthState::NotNeeded => AxoAuthState::NotNeeded,
    }
}

fn convert_actions(actions: axo_ai::AuthActions) -> AxoAuthActions {
    AxoAuthActions {
        set_key: actions.set_key,
        login: actions.login,
        logout: actions.logout,
    }
}

fn apply_locks(provider: &str, group: &mut [AxoProviderModel], locks: &super::policy::Locks) {
    for row in group.iter_mut() {
        let foreign = row.blocked_by.iter().any(|origin| origin != POLICY_ORIGIN);
        row.lock = if foreign {
            Some(AxoModelLock::Foreign)
        } else {
            locks.lock(provider, &row.id)
        };
    }
    group.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
}

fn convert_usage(usage: AccountUsage) -> AxoAccountUsage {
    AxoAccountUsage {
        plan: usage.plan,
        account: usage.account,
        limits: usage
            .limits
            .into_iter()
            .map(|limit| AxoUsageLimit {
                id: limit.id,
                label: limit.label,
                used: limit.used,
                remaining: limit.remaining.map(|value| value.to_string()),
                resets_at: limit.resets_at,
                window_ms: limit.window_ms,
                model: limit.model,
                spend: limit.spend.map(|spend| AxoUsageSpend {
                    used: spend.used,
                    limit: spend.limit,
                    currency: spend.currency,
                }),
            })
            .collect(),
        fetched_at: usage.fetched_at,
        observed_at: usage.observed_at,
    }
}

/// A provider's display name: its nonblank name, else its id.
pub(super) fn provider_name(info: &ProviderInfo) -> &str {
    info.name
        .as_deref()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(&info.id)
}

fn convert_methods(methods: &[AuthMethodInfo]) -> AxoAuthMethods {
    let mut out = AxoAuthMethods {
        key: None,
        login: false,
        external: false,
    };
    for method in methods {
        match method {
            AuthMethodInfo::Key(key) => {
                out.key = Some(AxoKeyAuth {
                    env: key.env.clone(),
                    optional: key.optional,
                })
            }
            AuthMethodInfo::Login => out.login = true,
            AuthMethodInfo::External => out.external = true,
        }
    }
    out
}

pub(super) fn convert_source(source: CredentialSource) -> AxoCredentialSource {
    match source {
        CredentialSource::Config => AxoCredentialSource::Config,
        CredentialSource::ApiKey => AxoCredentialSource::ApiKey,
        CredentialSource::Oauth => AxoCredentialSource::Oauth,
        CredentialSource::Env(name) => AxoCredentialSource::Env { name },
        CredentialSource::External(label) => AxoCredentialSource::External { label },
    }
}

/// The current actions on `models` for `provider`; an unknown provider is an invalid argument.
pub(super) async fn provider_actions(
    models: &Models,
    provider: &str,
) -> Result<axo_ai::AuthActions, ApiError> {
    match models.status(provider).await {
        Ok(status) => Ok(status.actions),
        Err(axo_ai::Error::Config(message)) => Err(ApiError::InvalidArgument(message)),
        Err(error) => Err(ApiError::Internal(error.to_string())),
    }
}

/// One account the host lists: a native provider, or an external driver no native provider of
/// the same id shadows (native wins, as in selector resolution).
pub(crate) enum Account {
    Provider(ProviderInfo),
    Driver {
        info: axo::DriverInfo,
        factory: Arc<dyn axo::SessionDriverFactory>,
    },
}

/// Every account: `models`' native providers, then each driver none of them shadows.
pub(crate) fn accounts(models: &Models, drivers: &axo::DriverRegistry) -> Vec<Account> {
    let native = models.providers();
    let ids: HashSet<String> = native.iter().map(|info| info.id.clone()).collect();
    let driven = drivers
        .drivers()
        .into_iter()
        .filter(|info| !ids.contains(&info.id))
        .filter_map(|info| {
            let factory = drivers.get(&info.id)?;
            Some(Account::Driver { info, factory })
        });
    native
        .into_iter()
        .map(Account::Provider)
        .chain(driven)
        .collect()
}

/// The account `id` names, if any.
pub(crate) fn account(models: &Models, drivers: &axo::DriverRegistry, id: &str) -> Option<Account> {
    accounts(models, drivers)
        .into_iter()
        .find(|account| account.id() == id)
}

impl Account {
    pub(crate) fn id(&self) -> &str {
        match self {
            Self::Provider(info) => &info.id,
            Self::Driver { info, .. } => &info.id,
        }
    }

    /// The policy layers that block the whole account.
    pub(crate) fn blocked_by(&self, models: &Models) -> Vec<String> {
        match self {
            Self::Provider(info) => info.blocked_by.clone(),
            Self::Driver { info, .. } => models.provider_policy_blockers(&info.id),
        }
    }

    fn supports_usage(&self) -> bool {
        match self {
            Self::Provider(info) => info.usage,
            Self::Driver { .. } => true,
        }
    }

    pub(crate) async fn status(&self, models: &Models) -> Result<ProviderStatus, ApiError> {
        match self {
            Self::Provider(info) => models
                .status(&info.id)
                .await
                .map_err(|error| ApiError::Internal(error.to_string())),
            Self::Driver { factory, .. } => factory.auth_status().await.map_err(super::axo_error),
        }
    }

    fn usage(&self, models: &Models, drivers: &axo::DriverRegistry) -> Option<AccountUsage> {
        match self {
            Self::Provider(info) => models.usage(&info.id),
            Self::Driver { info, .. } => drivers.usage(&info.id),
        }
    }

    async fn refresh_usage(
        &self,
        models: &Models,
        drivers: &axo::DriverRegistry,
    ) -> Result<(), String> {
        match self {
            Self::Provider(info) => models
                .refresh_usage(&info.id)
                .await
                .map(drop)
                .map_err(|error| error.to_string()),
            Self::Driver { info, .. } => drivers
                .refresh_usage(&info.id)
                .await
                .map(drop)
                .map_err(|error| error.to_string()),
        }
    }

    /// Re-reads the account's model list.
    pub(crate) async fn relist(
        &self,
        models: &Models,
        drivers: &axo::DriverRegistry,
    ) -> Result<(), ApiError> {
        match self {
            Self::Provider(info) => models
                .relist(&info.id)
                .map_err(|error| ApiError::InvalidArgument(error.to_string())),
            Self::Driver { info, .. } => drivers
                .refresh_models(&info.id)
                .await
                .map(drop)
                .map_err(super::axo_error),
        }
    }
}

/// Each account's models, locked by `policy`, the policy applied when `snapshot` was published.
/// A native id reads `snapshot`; another registered driver id reads its driver's models.
/// Unknown ids and accounts without models get an empty list.
pub(crate) fn provider_models(
    models: &Models,
    snapshot: &ModelsSnapshot,
    policy: &AxoModelPolicy,
    drivers: &axo::DriverRegistry,
    providers: Vec<String>,
) -> Result<BTreeMap<String, Vec<AxoProviderModel>>, ApiError> {
    let mut rows: BTreeMap<_, Vec<_>> = providers.into_iter().map(|id| (id, Vec::new())).collect();
    let mut add = |model: &axo_ai::Model, blocked_by: &[String]| {
        if let Some(group) = rows.get_mut(&model.provider) {
            group.push(AxoProviderModel {
                selector: format!("{}/{}", model.provider, model.id),
                id: model.id.clone(),
                name: model.name.clone(),
                context_window: model.context_window,
                blocked_by: blocked_by.to_vec(),
                lock: None,
            });
        }
    };
    for model in snapshot.admitted.iter() {
        add(model, &[]);
    }
    for row in &snapshot.blocked {
        add(&row.model, &row.by);
    }
    for account in accounts(models, drivers) {
        let Account::Driver { info, .. } = account else {
            continue;
        };
        if let Some(group) = rows.get_mut(&info.id) {
            group.extend(info.models.iter().map(|model| AxoProviderModel {
                selector: model.selector(),
                id: model.id.clone(),
                name: model.name.clone(),
                context_window: model.context_window.unwrap_or(0),
                blocked_by: models.policy_blockers(&model.driver, &model.id),
                lock: None,
            }));
        }
    }
    let locks = super::policy::Locks::new(policy)?;
    for (provider, group) in &mut rows {
        apply_locks(provider, group, &locks);
    }
    Ok(rows)
}

impl AxoService {
    pub(crate) async fn providers(
        &self,
        folder: Option<&Path>,
    ) -> Result<AxoProvidersPayload, ApiError> {
        let engine = self.engine().await?;
        let (models, mut origins, pi) = self.provider_origins_for_folder(folder).await?;
        let all = models.all();
        let blocked = models.blocked();
        let mut counts = HashMap::<&str, (u32, u32)>::new();
        for model in all.iter() {
            counts.entry(&model.provider).or_default().0 += 1;
        }
        for row in &blocked {
            counts.entry(&row.model.provider).or_default().1 += 1;
        }
        let mut auth = Self::provider_auth(&models, &all).await;
        // After `provider_auth`, so statuses reflect any credential refresh it caused.
        let statuses = models
            .providers_with_status()
            .await
            .map_err(|error| ApiError::Internal(error.to_string()))?;
        let mut providers = Vec::with_capacity(statuses.len());
        for (provider, status) in statuses {
            let state = convert_auth_state(status.state);
            let problem =
                match auth.remove(provider.id.as_str()) {
                    None | Some(Ok(())) => None,
                    // Missing credentials are what signed out means, not a fault.
                    Some(Err(
                        axo_ai::Error::NoApiKey { .. } | axo_ai::Error::LoginRequired { .. },
                    )) if state == AxoAuthState::SignedOut => None,
                    Some(Err(error)) => Some(error.to_string()),
                };
            // Before `origins.remove`: an extension claiming the id suppresses the attribution.
            let via = super::pi::via(&provider.id, &pi.accounts, &origins);
            let (origin, origin_project, hides) = origins
                .remove(&provider.id)
                .map_or((None, false, None), |origin| {
                    (Some(origin.id), origin.project, origin.hides)
                });
            let (shown, hidden) = counts
                .get(provider.id.as_str())
                .copied()
                .unwrap_or_default();
            providers.push(AxoProvider {
                models: shown + hidden,
                shown,
                blocked_by: provider.blocked_by.clone(),
                name: provider_name(&provider).to_owned(),
                via,
                origin_project,
                hides,
                origin,
                methods: convert_methods(&provider.auth),
                state,
                source: status.source.map(convert_source),
                actions: convert_actions(status.actions),
                problem,
                supports_usage: provider.usage,
                driver: false,
                id: provider.id,
            });
        }
        for account in accounts(&models, engine.axo.drivers()) {
            let Account::Driver {
                ref info,
                ref factory,
            } = account
            else {
                continue;
            };
            let (state, source, actions, problem) = match account.status(&models).await {
                Ok(status) => (
                    convert_auth_state(status.state),
                    status.source.map(convert_source),
                    convert_actions(status.actions),
                    None,
                ),
                Err(error) => (
                    AxoAuthState::SignedOut,
                    None,
                    AxoAuthActions::default(),
                    Some(error.to_string()),
                ),
            };
            let shown = info
                .models
                .iter()
                .filter(|model| models.policy_blockers(&info.id, &model.id).is_empty())
                .count() as u32;
            providers.push(AxoProvider {
                id: info.id.clone(),
                name: info.display_name.clone(),
                via: Some(super::convert::DRIVER_VIA.into()),
                origin: None,
                origin_project: false,
                hides: None,
                methods: convert_methods(&factory.auth_methods()),
                state,
                source,
                actions,
                problem,
                supports_usage: true,
                driver: true,
                models: info.models.len() as u32,
                shown,
                blocked_by: account.blocked_by(&models),
            });
        }
        let policy_rules = self.policy_rules().await;
        Ok(AxoProvidersPayload {
            providers,
            policy_rules,
            models_file: AxoModelsFile {
                path: self.dirs.models_path().to_string_lossy().into_owned(),
                error: self.models_error().await,
            },
            pi: pi.status,
            agy: engine.agy.status(),
        })
    }

    /// Match counts for regex rule `patterns` over one scope's known models: `provider`'s bare
    /// ids, or with `provider` `None` the selectors of `providers`.
    pub(crate) async fn model_rule_preview(
        &self,
        provider: Option<&str>,
        providers: &[String],
        patterns: &[String],
    ) -> Result<AxoModelRulePreview, ApiError> {
        let engine = self.engine().await?;
        let snapshot = engine.models.snapshot();
        let driver_models = engine.axo.drivers().models();
        let models: Vec<_> = snapshot
            .admitted
            .iter()
            .chain(snapshot.blocked.iter().map(|row| &row.model))
            .map(|model| (model.provider.as_str(), model.id.as_str()))
            .chain(
                driver_models
                    .iter()
                    .map(|model| (model.driver.as_str(), model.id.as_str())),
            )
            .filter(|(model_provider, _)| match provider {
                Some(provider) => *model_provider == provider,
                None => providers.iter().any(|p| p == model_provider),
            })
            .collect();
        super::policy::preview(provider, patterns, &models)
    }

    /// The latest usage report per account id. Accounts that report none are absent.
    pub(crate) async fn usage(&self) -> Result<BTreeMap<String, AxoAccountUsage>, ApiError> {
        let engine = self.engine().await?;
        let (models, drivers) = (&engine.models, engine.axo.drivers());
        Ok(accounts(models, drivers)
            .into_iter()
            .filter_map(|account| {
                let report = account.usage(models, drivers)?;
                Some((account.id().to_owned(), convert_usage(report)))
            })
            .collect())
    }

    /// Asks the usage-reporting accounts among `only` (every one when `None`) for a fresh
    /// usage report and returns the failures by account id. Unknown ids are ignored. axo
    /// fetches each credential at most once per five minutes; changed reports reach clients
    /// through `HostEvent::UsageChanged`.
    pub(crate) async fn refresh_usage(
        &self,
        only: Option<&[String]>,
    ) -> Result<BTreeMap<String, String>, ApiError> {
        let engine = self.engine().await?;
        let (models, drivers) = (&engine.models, engine.axo.drivers());
        let targets = accounts(models, drivers).into_iter().filter(|account| {
            account.supports_usage()
                && only.is_none_or(|ids| ids.iter().any(|id| id == account.id()))
        });
        let results = futures_util::future::join_all(targets.map(|account| async move {
            let outcome = account.refresh_usage(models, drivers).await;
            (account.id().to_owned(), outcome.err())
        }))
        .await;
        Ok(results
            .into_iter()
            .filter_map(|(id, error)| Some((id, error?)))
            .collect())
    }

    pub(crate) async fn provider_set_key(
        &self,
        provider: &str,
        key: String,
        folder: Option<&Path>,
    ) -> Result<(), ApiError> {
        if key.trim().is_empty() {
            return Err(ApiError::InvalidArgument(
                "API key must not be empty".into(),
            ));
        }
        let engine = self.engine().await?;
        let mut state = engine.extensions.mutation.lock().await;
        self.ensure_open()?;
        let models = self
            .provider_models(&engine, &mut state, folder, provider)
            .await?;
        if !provider_actions(&models, provider).await?.set_key {
            return Err(ApiError::InvalidArgument(format!(
                "provider {provider} does not accept an API key"
            )));
        }
        models
            .set_api_key(provider, key)
            .await
            .map_err(|error| match error {
                axo_ai::Error::Auth(message) => ApiError::InvalidArgument(message),
                error => ApiError::Internal(error.to_string()),
            })?;
        drop(state);
        self.sync_models_after_credential_change().await;
        Ok(())
    }

    /// Removes the stored credential and signs out a linked external account. The models
    /// resync even when sign-out fails after the local removal. With a `folder` the id names a
    /// project extension provider; drivers are host accounts.
    pub(crate) async fn provider_remove(
        &self,
        provider: &str,
        folder: Option<&Path>,
    ) -> Result<(), ApiError> {
        let engine = self.engine().await?;
        if folder.is_none() {
            if let Some(Account::Driver { factory, .. }) =
                account(&engine.models, engine.axo.drivers(), provider)
            {
                self.ensure_open()?;
                let status = factory.auth_status().await.map_err(super::axo_error)?;
                if !status.actions.logout {
                    return Err(ApiError::InvalidArgument(format!(
                        "provider {provider} has no stored credential or linked account to remove"
                    )));
                }
                let result = factory.logout().await;
                self.sync_models_after_credential_change().await;
                return result.map_err(super::axo_error);
            }
        }
        let mut state = engine.extensions.mutation.lock().await;
        self.ensure_open()?;
        let models = self
            .provider_models(&engine, &mut state, folder, provider)
            .await?;
        if !provider_actions(&models, provider).await?.logout {
            return Err(ApiError::InvalidArgument(format!(
                "provider {provider} has no stored credential or linked account to remove"
            )));
        }
        let result = models.logout(provider).await;
        drop(state);
        self.sync_models_after_credential_change().await;
        result.map_err(|error| ApiError::Internal(error.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_projection_preserves_remaining_without_a_percentage() {
        for (count, exact) in [
            (0, "0"),
            (9_007_199_254_740_993, "9007199254740993"),
            (u64::MAX, "18446744073709551615"),
        ] {
            let report = convert_usage(AccountUsage {
                limits: vec![axo_ai::UsageLimit {
                    id: "quota".into(),
                    label: "Quota".into(),
                    remaining: Some(count),
                    ..Default::default()
                }],
                ..Default::default()
            });
            let wire = serde_json::to_value(report).unwrap();
            assert_eq!(wire["limits"][0]["remaining"], exact);
            assert!(wire["limits"][0]["used"].is_null());
        }
    }

    /// A driver that only lists models.
    pub(crate) struct FakeDriver {
        pub id: String,
        pub models: Vec<axo::DriverModel>,
    }

    #[async_trait::async_trait]
    impl axo::SessionDriverFactory for FakeDriver {
        fn id(&self) -> &str {
            &self.id
        }
        fn display_name(&self) -> &str {
            "Fake"
        }
        fn models(&self) -> Vec<axo::DriverModel> {
            self.models.clone()
        }
        async fn create(
            &self,
            _cx: axo::DriverInitContext,
        ) -> Result<Arc<dyn axo::SessionDriver>, axo::Error> {
            Err(axo::Error::DriverNotFound(self.id.clone()))
        }
        async fn resume(
            &self,
            _cx: axo::DriverInitContext,
            _saved_state: Option<serde_json::Value>,
        ) -> Result<Arc<dyn axo::SessionDriver>, axo::Error> {
            Err(axo::Error::DriverNotFound(self.id.clone()))
        }
    }

    async fn test_models(dir: &Path) -> Models {
        use axo_ai::{FileCredentialStore, ModelsConfig, ModelsOptions};
        Models::load(ModelsOptions {
            cache_dir: None,
            extended_context: false,
            config: ModelsConfig::parse_jsonc(
                r#"{"providers": {"test": {"api": "openai-completions", "baseUrl": "http://127.0.0.1:9/v1", "models": [{"id": "m"}]}}}"#,
            )
            .unwrap(),
            credentials: Arc::new(FileCredentialStore::new(dir.join("auth.json"))),
            http_client: None,
            websocket_client: None,
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn a_native_provider_shadows_a_driver_of_the_same_id() {
        let dir = tempfile::tempdir().unwrap();
        let models = test_models(dir.path()).await;
        let native = "test".to_owned();
        assert!(models.providers().iter().any(|p| p.id == native));
        let drivers = axo::DriverRegistry::new();
        drivers
            .register(Arc::new(FakeDriver {
                id: native.clone(),
                models: Vec::new(),
            }))
            .unwrap();
        assert!(matches!(
            account(&models, &drivers, &native),
            Some(Account::Provider(_))
        ));
        let listed = accounts(&models, &drivers);
        assert_eq!(listed.iter().filter(|a| a.id() == native).count(), 1);
        assert!(!listed.iter().any(|a| matches!(a, Account::Driver { .. })));
    }

    #[tokio::test]
    async fn driver_model_rows_apply_policy_locks() {
        use axo_ai::{ModelPattern, ModelRules};
        use axome_protocol::axo_settings::{AxoModelPolicyRules, AxoModelRuleList};

        let dir = tempfile::tempdir().unwrap();
        let models = test_models(dir.path()).await;

        let policy = AxoModelPolicy {
            block: vec!["agy/allowed-model".into()],
            rules: AxoModelPolicyRules {
                providers: BTreeMap::from([(
                    "agy".into(),
                    AxoModelRuleList {
                        allow: vec!["^(allowed|blocked|foreign)-model$".into()],
                        block: vec!["^blocked-model$".into()],
                    },
                )]),
                ..Default::default()
            },
        };
        let settings_layer = models.policy_layer(POLICY_ORIGIN);
        settings_layer
            .replace(super::super::policy::rules(&policy))
            .unwrap();
        let foreign_layer = models.policy_layer("external-policy");
        foreign_layer
            .replace(ModelRules {
                block: vec![ModelPattern::Literal("agy/foreign-model".into())],
                ..Default::default()
            })
            .unwrap();

        let dm = |id: &str, name: &str, context_window: Option<u64>| axo::DriverModel {
            driver: "agy".into(),
            id: id.into(),
            name: name.into(),
            context_window,
            thinking_levels: Vec::new(),
        };
        let drivers = axo::DriverRegistry::new();
        drivers
            .register(Arc::new(FakeDriver {
                id: "agy".into(),
                models: vec![
                    dm("foreign-model", "Foreign", None),
                    dm("blocked-model", "Blocked", Some(200_000)),
                    dm("excluded-model", "Excluded", None),
                    dm("allowed-model", "Allowed", None),
                ],
            }))
            .unwrap();
        let mut rows = provider_models(
            &models,
            &models.snapshot(),
            &policy,
            &drivers,
            vec!["agy".into()],
        )
        .unwrap();
        let by_id: HashMap<_, _> = rows
            .remove("agy")
            .unwrap()
            .into_iter()
            .map(|r| (r.id.clone(), r))
            .collect();

        let foreign = &by_id["foreign-model"];
        assert_eq!(foreign.selector, "agy/foreign-model");
        assert_eq!(foreign.context_window, 0);
        assert_eq!(foreign.lock, Some(AxoModelLock::Foreign));
        assert!(foreign.blocked_by.iter().any(|o| o == "external-policy"));

        let blocked = &by_id["blocked-model"];
        assert_eq!(blocked.context_window, 200_000);
        assert_eq!(blocked.lock, Some(AxoModelLock::Blocked));
        assert_eq!(blocked.blocked_by, vec![POLICY_ORIGIN.to_owned()]);

        let excluded = &by_id["excluded-model"];
        assert_eq!(excluded.lock, Some(AxoModelLock::Excluded));
        assert_eq!(excluded.blocked_by, vec![POLICY_ORIGIN.to_owned()]);

        let allowed = &by_id["allowed-model"];
        assert_eq!(allowed.lock, None);
        assert_eq!(allowed.blocked_by, vec![POLICY_ORIGIN.to_owned()]);
    }
}
