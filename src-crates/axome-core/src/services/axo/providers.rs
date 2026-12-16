use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use axo_ai::{AccountUsage, AuthMethodInfo, AuthState, CredentialSource, Models, ProviderInfo};
use axome_protocol::axo::*;

use super::AxoService;
use crate::errors::ApiError;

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

impl AxoService {
    pub(crate) async fn providers(
        &self,
        folder: Option<&Path>,
    ) -> Result<AxoProvidersPayload, ApiError> {
        let (models, mut origins, pi) = self.provider_origins_for_folder(folder).await?;
        let all = models.all();
        let mut counts = HashMap::<&str, u32>::new();
        for model in all.iter() {
            *counts.entry(&model.provider).or_default() += 1;
        }
        let mut auth = Self::provider_auth(&models, &all).await;
        // After `provider_auth`, so statuses reflect any credential refresh it caused.
        let statuses = models
            .providers_with_status()
            .await
            .map_err(|error| ApiError::Internal(error.to_string()))?;
        let mut providers = Vec::with_capacity(statuses.len());
        for (provider, status) in statuses {
            let state = match status.state {
                AuthState::SignedIn => AxoAuthState::SignedIn,
                AuthState::SignedOut => AxoAuthState::SignedOut,
                AuthState::NotNeeded => AxoAuthState::NotNeeded,
            };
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
            providers.push(AxoProvider {
                models: counts.get(provider.id.as_str()).copied().unwrap_or(0),
                name: provider_name(&provider).to_owned(),
                via,
                origin_project,
                hides,
                origin,
                methods: convert_methods(&provider.auth),
                state,
                source: status.source.map(convert_source),
                actions: AxoAuthActions {
                    set_key: status.actions.set_key,
                    login: status.actions.login,
                    logout: status.actions.logout,
                },
                problem,
                supports_usage: provider.usage,
                id: provider.id,
            });
        }
        Ok(AxoProvidersPayload {
            providers,
            models_file: AxoModelsFile {
                path: self.dirs.models_path().to_string_lossy().into_owned(),
                error: self.models_error().await,
            },
            pi: pi.status,
        })
    }

    /// The latest usage report per provider id. Providers that report none are absent.
    pub(crate) async fn usage(&self) -> Result<BTreeMap<String, AxoAccountUsage>, ApiError> {
        let engine = self.engine().await?;
        let models = &engine.models;
        Ok(models
            .providers()
            .into_iter()
            .filter_map(|provider| {
                let report = models.usage(&provider.id)?;
                Some((provider.id, convert_usage(report)))
            })
            .collect())
    }

    /// Asks the usage-reporting providers among `only` (every one when `None`) for a fresh
    /// usage report and returns the failures by provider id. Unknown ids are ignored. axo
    /// fetches each credential at most once per five minutes; changed reports reach clients
    /// through `HostEvent::UsageChanged`.
    pub(crate) async fn refresh_usage(
        &self,
        only: Option<&[String]>,
    ) -> Result<BTreeMap<String, String>, ApiError> {
        let engine = self.engine().await?;
        let models = &engine.models;
        let targets = models
            .providers()
            .into_iter()
            .filter(|provider| provider.usage && only.is_none_or(|ids| ids.contains(&provider.id)));
        let results = futures_util::future::join_all(targets.map(|provider| async move {
            let outcome = models.refresh_usage(&provider.id).await;
            (provider.id, outcome)
        }))
        .await;
        Ok(results
            .into_iter()
            .filter_map(|(id, outcome)| Some((id, outcome.err()?.to_string())))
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
    /// resync even when sign-out fails after the local removal.
    pub(crate) async fn provider_remove(
        &self,
        provider: &str,
        folder: Option<&Path>,
    ) -> Result<(), ApiError> {
        let engine = self.engine().await?;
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
}
