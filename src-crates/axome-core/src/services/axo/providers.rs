use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use axo_ai::{AccountUsage, CredentialSource};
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

impl AxoService {
    pub(crate) async fn providers(
        &self,
        folder: Option<&Path>,
    ) -> Result<AxoProvidersPayload, ApiError> {
        let (models, mut origins) = self.provider_origins_for_folder(folder).await?;
        let all = models.all();
        let mut counts = HashMap::<&str, u32>::new();
        for model in all.iter() {
            *counts.entry(&model.provider).or_default() += 1;
        }
        let mut auth = Self::provider_auth(&models).await;
        let mut providers = Vec::new();
        for provider in models.providers() {
            let source = match models
                .credential_source(&provider.id)
                .await
                .map_err(|error| ApiError::Internal(error.to_string()))?
            {
                CredentialSource::Config => AxoCredentialSource::Config,
                CredentialSource::ApiKey => AxoCredentialSource::ApiKey,
                CredentialSource::Oauth => AxoCredentialSource::Oauth,
                CredentialSource::Env(name) => AxoCredentialSource::Env { name },
                CredentialSource::None => AxoCredentialSource::None,
            };
            let status = match auth.remove(&provider.id) {
                Some(Ok(())) => AxoProviderStatus::Ready,
                Some(Err(axo_ai::Error::NoApiKey { .. } | axo_ai::Error::LoginRequired { .. })) => {
                    AxoProviderStatus::NeedsCredentials
                }
                Some(Err(error)) => AxoProviderStatus::Error {
                    message: error.to_string(),
                },
                // No models to check with: judge by the credential alone.
                None if provider.requires_key && matches!(source, AxoCredentialSource::None) => {
                    AxoProviderStatus::NeedsCredentials
                }
                None => AxoProviderStatus::Ready,
            };
            let (origin, origin_project, hides) = origins
                .remove(&provider.id)
                .map_or((None, false, None), |origin| {
                    (Some(origin.id), origin.project, origin.hides)
                });
            providers.push(AxoProvider {
                models: counts.get(provider.id.as_str()).copied().unwrap_or(0),
                origin_project,
                hides,
                origin,
                id: provider.id,
                env: provider.env,
                requires_key: provider.requires_key,
                oauth_only: provider.oauth_only,
                login: provider.login,
                supports_usage: provider.usage,
                source,
                status,
            });
        }
        Ok(AxoProvidersPayload {
            providers,
            models_file: AxoModelsFile {
                path: self.dirs.models_path().to_string_lossy().into_owned(),
                error: self.models_error().await,
            },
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

    /// Asks every provider for a fresh usage report and returns the failures by provider id.
    /// axo fetches each credential at most once per five minutes and skips providers that
    /// report no usage; changed reports reach clients through `HostEvent::UsageChanged`.
    pub(crate) async fn refresh_usage(&self) -> Result<BTreeMap<String, String>, ApiError> {
        let engine = self.engine().await?;
        let models = &engine.models;
        let results = futures_util::future::join_all(models.providers().into_iter().map(
            |provider| async move {
                let outcome = models.refresh_usage(&provider.id).await;
                (provider.id, outcome)
            },
        ))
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
        models
            .set_api_key(provider, key)
            .await
            .map_err(|error| ApiError::Internal(error.to_string()))?;
        drop(state);
        self.sync_models_after_credential_change().await;
        Ok(())
    }

    pub(crate) async fn provider_remove(
        &self,
        provider: &str,
        folder: Option<&Path>,
    ) -> Result<Option<String>, ApiError> {
        let engine = self.engine().await?;
        let mut state = engine.extensions.mutation.lock().await;
        self.ensure_open()?;
        let models = self
            .provider_models(&engine, &mut state, folder, provider)
            .await?;
        let warning = match models.logout(provider).await {
            Ok(()) => None,
            Err(axo_ai::Error::Io(error)) => {
                tracing::warn!(%provider, %error, "Could not remove cached model list after logout");
                Some(format!(
                    "Logged out, but the cached model list could not be removed: {error}"
                ))
            }
            Err(error) => return Err(ApiError::Internal(error.to_string())),
        };
        drop(state);
        self.sync_models_after_credential_change().await;
        Ok(warning)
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
