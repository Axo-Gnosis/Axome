use axome_protocol::{
    axo::*,
    axo_settings::{AxoModelPolicy, AxoSettings},
    chat::ChatModel,
    settings::SettingsFileResult,
};
use serde_json::{json, Value};

use crate::services::axo::extensions::{
    scope_folder as resolve_extension_scope, validate_enabled, validate_project_entries,
};
use crate::services::axo::{
    policy,
    providers::{account, provider_models},
};
use crate::{errors::ApiError, services::settings::SettingsService, Host};
use std::path::{Path, PathBuf};

impl Host {
    pub fn axo_models(&self) -> Result<Vec<ChatModel>, ApiError> {
        self.axo.block_on(self.axo.models())?
    }

    pub fn axo_providers(
        &self,
        scope_folder: Option<String>,
    ) -> Result<AxoProvidersPayload, ApiError> {
        let folder = optional_scope(scope_folder.as_deref())?;
        self.axo.block_on(self.axo.providers(folder.as_deref()))?
    }

    pub fn axo_provider_models(
        &self,
        providers: Vec<String>,
    ) -> Result<std::collections::BTreeMap<String, Vec<AxoProviderModel>>, ApiError> {
        let engine = self.axo.block_on(self.axo.engine())??;
        let (snapshot, applied) = self.axo.block_on(self.axo.published_models())??;
        provider_models(
            &engine.models,
            &snapshot,
            &applied,
            engine.axo.drivers(),
            providers,
        )
    }

    pub fn axo_provider_relist(&self, provider: String) -> Result<(), ApiError> {
        self.axo.block_on(async {
            let engine = self.axo.engine().await?;
            let drivers = engine.axo.drivers();
            account(&engine.models, drivers, &provider)
                .ok_or_else(|| ApiError::InvalidArgument(format!("Unknown provider {provider}")))?
                .relist(&engine.models, drivers)
                .await
        })?
    }

    pub fn axo_model_policy_set(&self, target: String, enabled: bool) -> Result<(), ApiError> {
        let engine = self.axo.block_on(self.axo.engine())??;
        let id = target.split_once('/').map_or(target.as_str(), |(id, _)| id);
        let blocked_by = account(&engine.models, engine.axo.drivers(), id)
            .ok_or_else(|| ApiError::InvalidArgument(format!("Unknown provider {id}")))?
            .blocked_by(&engine.models);
        let model_rows = self
            .axo_provider_models(vec![id.to_owned()])?
            .remove(id)
            .unwrap_or_default();
        self.update_model_policy(|current| {
            policy::set(current, id, &blocked_by, &model_rows, &target, enabled)
        })
    }

    /// Adds or removes one regex in the global or a provider's rules.
    pub fn axo_model_policy_edit(
        &self,
        provider: Option<String>,
        side: AxoModelRuleSide,
        op: AxoModelRuleOp,
        pattern: String,
    ) -> Result<(), ApiError> {
        self.update_model_policy(|current| {
            policy::edit(&mut current.rules, provider.as_deref(), side, op, pattern);
            Ok(())
        })
    }

    /// Validates and counts regex `patterns` over `provider`'s model ids, or with `provider`
    /// `None` over the selectors of `providers`. Reads only.
    pub fn axo_model_policy_preview(
        &self,
        provider: Option<String>,
        providers: Vec<String>,
        patterns: Vec<String>,
    ) -> Result<AxoModelRulePreview, ApiError> {
        self.axo.block_on(self.axo.model_rule_preview(
            provider.as_deref(),
            &providers,
            &patterns,
        ))?
    }

    /// Writes the updated policy under the settings lock, then applies it to the engine.
    fn update_model_policy(
        &self,
        update: impl FnOnce(&mut AxoModelPolicy) -> Result<(), ApiError>,
    ) -> Result<(), ApiError> {
        self.settings_update_global_section("axo", |mut current| {
            if current.is_null() {
                current = json!({});
            }
            let mut settings: AxoSettings = serde_json::from_value(current.clone())
                .map_err(|error| ApiError::InvalidArgument(error.to_string()))?;
            if settings.model_roles.contains_key("default") {
                return Err(ApiError::InvalidArgument(
                    "modelRoles.default was removed; set defaultModel".into(),
                ));
            }
            update(&mut settings.model_policy)?;
            policy::validate(&settings.model_policy)?;
            settings.model_policy.rules.prune();
            current["modelPolicy"] = json!(settings.model_policy);
            Ok(current)
        })?;
        self.axo.block_on(self.axo.engine())??;
        Ok(())
    }

    pub fn axo_provider_set_key(
        &self,
        provider: String,
        key: String,
        scope_folder: Option<String>,
    ) -> Result<(), ApiError> {
        let folder = optional_scope(scope_folder.as_deref())?;
        self.axo
            .block_on(self.axo.provider_set_key(&provider, key, folder.as_deref()))?
    }

    pub fn axo_provider_remove(
        &self,
        provider: String,
        scope_folder: Option<String>,
    ) -> Result<(), ApiError> {
        let folder = optional_scope(scope_folder.as_deref())?;
        self.axo
            .block_on(self.axo.provider_remove(&provider, folder.as_deref()))?
    }

    pub fn axo_extensions_get(
        &self,
        scope_folder: Option<String>,
    ) -> Result<AxoExtensions, ApiError> {
        let scope_folder = optional_scope(scope_folder.as_deref())?;
        self.axo.block_on(self.axo.extensions_get(scope_folder))?
    }

    pub fn axo_extensions_set_enabled(
        &self,
        enabled: Vec<AxoEnabledExtension>,
    ) -> Result<(), ApiError> {
        self.axo
            .block_on(self.axo.apply_extension_settings(None, || {
                self.update_enabled_extensions(None, |_| Ok(enabled))
            }))?
    }

    pub fn axo_project_extensions_set_enabled(
        &self,
        scope_folder: String,
        enabled: Vec<AxoEnabledExtension>,
    ) -> Result<(), ApiError> {
        let scope_folder = resolve_extension_scope(&scope_folder)?;
        self.axo
            .block_on(self.axo.apply_extension_settings(Some(&scope_folder), || {
                self.update_enabled_extensions(Some(&scope_folder), |_| Ok(enabled))
            }))?
    }

    pub fn axo_extension_retry(
        &self,
        id: String,
        scope_folder: Option<String>,
    ) -> Result<(), ApiError> {
        let scope_folder = optional_scope(scope_folder.as_deref())?;
        self.axo
            .block_on(self.axo.extension_retry(id, scope_folder))?
    }

    pub fn axo_extension_reload(
        &self,
        id: String,
        scope_folder: Option<String>,
    ) -> Result<(), ApiError> {
        let scope_folder = optional_scope(scope_folder.as_deref())?;
        self.axo
            .block_on(self.axo.extension_reload(id, scope_folder))?
    }

    pub fn axo_extension_install_dependencies(
        &self,
        id: String,
        scope_folder: Option<String>,
    ) -> Result<(), ApiError> {
        let scope_folder = optional_scope(scope_folder.as_deref())?;
        self.axo
            .block_on(self.axo.extension_install_dependencies(id, scope_folder))?
    }

    pub fn axo_extension_inspect(
        &self,
        source: AxoExtensionSource,
    ) -> Result<AxoExtensionStage, ApiError> {
        self.axo.block_on(self.axo.extension_inspect(source))?
    }

    pub fn axo_extension_stage_discard(&self, stage_id: String) -> Result<(), ApiError> {
        self.axo
            .block_on(self.axo.extension_stage_discard(stage_id))?
    }

    pub fn axo_extension_install(
        &self,
        stage_id: String,
        replace_origin: bool,
    ) -> Result<AxoInstallOutcome, ApiError> {
        self.axo
            .block_on(self.axo.extension_install(stage_id, replace_origin))?
    }

    pub fn axo_extension_rollback(&self, id: String) -> Result<(), ApiError> {
        self.axo.block_on(self.axo.extension_rollback(id))?
    }

    pub fn axo_extension_uninstall(&self, id: String, delete_data: bool) -> Result<(), ApiError> {
        self.axo
            .block_on(self.axo.extension_uninstall(id, delete_data, |id| {
                self.update_enabled_extensions(None, |value| {
                    let mut list: Vec<AxoEnabledExtension> = match value {
                        Some(value) => serde::Deserialize::deserialize(value).map_err(
                            |error: serde_json::Error| ApiError::InvalidArgument(error.to_string()),
                        )?,
                        None => Vec::new(),
                    };
                    list.retain(|entry| entry.id != id);
                    Ok(list)
                })
            }))?
    }

    pub fn axo_extensions_memory(
        &self,
        scope_folder: Option<String>,
    ) -> Result<Vec<AxoRunnerMemory>, ApiError> {
        let scope_folder = optional_scope(scope_folder.as_deref())?;
        self.axo
            .block_on(self.axo.extensions_memory(scope_folder))?
    }

    pub fn axo_extensions_check_bun(&self) -> Result<(), ApiError> {
        self.axo.block_on(self.axo.extensions_check_bun())?
    }

    fn update_enabled_extensions(
        &self,
        folder: Option<&Path>,
        update: impl FnOnce(Option<&Value>) -> Result<Vec<AxoEnabledExtension>, ApiError>,
    ) -> Result<(), ApiError> {
        self.settings_update_global_section("axo", |mut current| {
            if current.is_null() {
                current = json!({});
            }
            let section = current.as_object_mut().ok_or_else(|| {
                ApiError::InvalidArgument("axo settings must be an object".into())
            })?;
            let (target, key) = if let Some(folder) = folder {
                let projects = section
                    .entry("projectExtensions")
                    .or_insert_with(|| json!({}));
                let projects = projects.as_object_mut().ok_or_else(|| {
                    ApiError::InvalidArgument("projectExtensions must be an object".into())
                })?;
                (
                    projects,
                    folder.to_str().expect("scope_folder validates UTF-8"),
                )
            } else {
                (&mut *section, "extensions")
            };
            let enabled = update(target.get(key))?;
            validate_enabled(&enabled, folder.is_some())?;
            target.insert(
                key.to_owned(),
                serde_json::to_value(enabled)
                    .map_err(|error| ApiError::Internal(error.to_string()))?,
            );
            if folder.is_some() {
                let projects: std::collections::BTreeMap<String, Vec<AxoEnabledExtension>> =
                    serde::Deserialize::deserialize(&section["projectExtensions"]).map_err(
                        |error: serde_json::Error| ApiError::InvalidArgument(error.to_string()),
                    )?;
                validate_project_entries(&projects)?;
            }
            Ok(current)
        })?;
        Ok(())
    }

    pub fn axo_create_models_file(&self) -> Result<SettingsFileResult, ApiError> {
        let path = self.dirs.models_path();
        SettingsService::ensure_file(&path)?;
        Ok(SettingsFileResult {
            path: path.to_string_lossy().into_owned(),
        })
    }

    pub fn axo_models_refresh(&self) -> Result<(), ApiError> {
        self.axo.block_on(self.axo.refresh_models())?
    }

    pub fn axo_usage(
        &self,
    ) -> Result<std::collections::BTreeMap<String, AxoAccountUsage>, ApiError> {
        self.axo.block_on(self.axo.usage())?
    }

    pub fn axo_usage_refresh(
        &self,
        providers: Option<Vec<String>>,
    ) -> Result<std::collections::BTreeMap<String, String>, ApiError> {
        self.axo
            .block_on(self.axo.refresh_usage(providers.as_deref()))?
    }

    pub fn axo_login_start(
        &self,
        provider: String,
        scope_folder: Option<String>,
    ) -> Result<AxoLoginStarted, ApiError> {
        let folder = optional_scope(scope_folder.as_deref())?;
        self.axo
            .block_on(self.axo.login_start(provider, folder.as_deref()))?
    }

    pub fn axo_pi_sign_in_options(&self) -> Result<Vec<AxoPiSignInOption>, ApiError> {
        self.axo.block_on(self.axo.pi_sign_in_options())?
    }

    pub fn axo_pi_sign_in_start(
        &self,
        provider: String,
        method: AxoPiMethod,
    ) -> Result<AxoLoginStarted, ApiError> {
        self.axo
            .block_on(self.axo.pi_sign_in_start(provider, method))?
    }

    pub fn axo_agy_update(&self) -> Result<AxoAgyStatus, ApiError> {
        self.axo.block_on(self.axo.agy_update())?
    }

    pub fn axo_login_submit(
        &self,
        login_id: String,
        question_id: u32,
        answer: String,
    ) -> Result<(), ApiError> {
        self.axo
            .block_on(self.axo.login_submit(&login_id, question_id, answer))?
    }

    pub fn axo_login_status(&self, login_id: String) -> Result<AxoLoginStatus, ApiError> {
        self.axo.block_on(self.axo.login_status(&login_id))?
    }

    pub fn axo_login_cancel(&self, login_id: String) -> Result<(), ApiError> {
        self.axo.block_on(self.axo.login_cancel(&login_id))?
    }

    pub fn axo_keywords(&self) -> Result<Vec<AxoKeywordInfo>, ApiError> {
        self.axo.block_on(self.axo.keywords())?
    }

    pub fn axo_web_tools_status(&self) -> Result<AxoWebToolsStatusPayload, ApiError> {
        self.axo.block_on(self.axo.web_tools_status())?
    }

    pub fn axo_search_key_set(&self, provider: String, key: String) -> Result<(), ApiError> {
        self.axo.block_on(self.axo.search_key_set(&provider, key))?
    }

    pub fn axo_search_key_remove(&self, provider: String) -> Result<(), ApiError> {
        self.axo.block_on(self.axo.search_key_remove(&provider))?
    }

    pub fn axo_docs_refresh(&self, source: Option<String>) -> Result<(), ApiError> {
        self.axo.block_on(self.axo.docs_refresh(source))?
    }

    pub fn axo_docs_remove(&self, source: Option<String>) -> Result<(), ApiError> {
        self.axo.block_on(self.axo.docs_remove(source))?
    }

    pub fn settings_set_axo(&self, patch: Value) -> Result<AxoSettings, ApiError> {
        if !patch.is_object() {
            return Err(ApiError::InvalidArgument(
                "axo settings patch must be an object".into(),
            ));
        }
        let engine = self.axo.block_on(self.axo.engine())??;
        self.settings_update_global_section("axo", |mut current| {
            let previous = if current.is_null() {
                AxoSettings::default()
            } else {
                serde_json::from_value::<AxoSettings>(current.clone())
                    .map_err(|error| ApiError::InvalidArgument(error.to_string()))?
            };
            merge_patch(&mut current, patch);
            let settings = serde_json::from_value::<AxoSettings>(current.clone())
                .map_err(|error| ApiError::InvalidArgument(error.to_string()))?;
            policy::validate(&settings.model_policy)?;
            validate_enabled(&settings.extensions, false)?;
            validate_project_entries(&settings.project_extensions)?;
            self.axo.validate_model_selectors(
                &previous,
                &settings,
                &engine.models,
                engine.axo.drivers(),
            )?;
            Ok(current)
        })?;
        Ok(self.settings_get_effective(None)?.settings.axo)
    }
}

fn optional_scope(folder: Option<&str>) -> Result<Option<PathBuf>, ApiError> {
    folder.map(resolve_extension_scope).transpose()
}

fn merge_patch(current: &mut Value, patch: Value) {
    let Value::Object(patch) = patch else {
        *current = patch;
        return;
    };
    if !current.is_object() {
        *current = json!({});
    }
    let current = current.as_object_mut().unwrap();
    for (key, value) in patch {
        if value.is_null() {
            current.remove(&key);
        } else {
            let target = current.entry(key.clone()).or_insert(Value::Null);
            merge_patch(target, value);
            if target.as_object().is_some_and(|object| object.is_empty()) {
                current.remove(&key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A host over a temporary home with one provider, `test`, offering models `a` and `b`.
    struct TestHost {
        host: Host,
        home: PathBuf,
        _runtime: tokio::runtime::Runtime,
    }

    impl TestHost {
        fn new() -> Self {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            let home = std::env::temp_dir().join(format!("axome-policy-{}", uuid::Uuid::new_v4()));
            let dirs = crate::HostDirs::under(&home);
            fs::create_dir_all(&dirs.config).unwrap();
            fs::write(dirs.settings_path(), r#"{"axo":{"pi":{"enabled":false}}}"#).unwrap();
            fs::write(
                dirs.models_path(),
                json!({"providers": {"test": {
                    "api": "openai-completions", "baseUrl": "http://127.0.0.1:9/v1",
                    "apiKey": "test", "models": [{"id":"a"}, {"id":"b"}]
                }}})
                .to_string(),
            )
            .unwrap();
            let host = Host::new(
                crate::HostOptions::new(dirs, "test.db"),
                std::sync::Arc::new(|_| Ok(())),
            )
            .unwrap();
            {
                let _entered = runtime.enter();
                host.axo.bind_runtime();
            }
            Self {
                host,
                home,
                _runtime: runtime,
            }
        }

        /// The `test` selectors the model picker offers.
        fn shown(&self) -> Vec<String> {
            self.host
                .axo_models()
                .unwrap()
                .into_iter()
                .filter(|row| row.provider == "test")
                .map(|row| row.selector)
                .collect()
        }

        fn disk(&self) -> String {
            fs::read_to_string(self.host.dirs.settings_path()).unwrap()
        }
    }

    impl Drop for TestHost {
        fn drop(&mut self) {
            self.host.axo.shutdown();
            let _ = fs::remove_dir_all(&self.home);
        }
    }

    #[test]
    fn policy_changes_reach_the_picker_and_role_validation_before_returning() {
        let test = TestHost::new();
        let host = &test.host;
        assert_eq!(test.shown(), ["test/a", "test/b"]);
        host.axo_model_policy_set("test/a".into(), false).unwrap();
        assert!(
            matches!(host.settings_set_axo(json!({"modelRoles":{"work":"test/a:high"}})), Err(ApiError::InvalidArgument(message)) if message.contains("blocked by Axome settings"))
        );
        assert_eq!(test.shown(), ["test/b"]);
        let payload = host.axo_providers(None).unwrap();
        let provider = payload.providers.iter().find(|p| p.id == "test").unwrap();
        assert_eq!((provider.shown, provider.models), (1, 2));
        host.axo_model_policy_set("test".into(), false).unwrap();
        assert!(test.shown().is_empty());
        let rows = host.axo_provider_models(vec!["test".into()]).unwrap();
        assert_eq!(rows["test"][0].blocked_by, [POLICY_ORIGIN]);
        host.axo_model_policy_set("test/b".into(), true).unwrap();
        assert_eq!(test.shown(), ["test/b"]);
        // Unblocking makes the model assignable right away.
        host.axo_model_policy_set("test/a".into(), true).unwrap();
        host.settings_set_axo(json!({"modelRoles": {"work": "test/a"}}))
            .unwrap();
    }

    #[test]
    fn invalid_policy_patches_leave_disk_and_picker_unchanged() {
        let test = TestHost::new();
        let host = &test.host;
        let rules = |rules: Value| json!({"modelPolicy": {"rules": rules}});
        host.settings_set_axo(rules(json!({"providers": {"test": {"block": ["^b$"]}}})))
            .unwrap();
        assert_eq!(test.shown(), ["test/a"]);
        let disk = test.disk();

        for patch in [
            rules(json!({"providers": {"": {"allow": []}}})),
            rules(json!({"providers": {"bad/id": {"block": ["x"]}}})),
            rules(json!({"allow": ["["]})),
            rules(json!({"providers": {"test": {"block": ["["]}}})),
            json!({"modelPolicy": {"block": ["test/"]}}),
        ] {
            let error = host.settings_set_axo(patch.clone()).unwrap_err();
            assert!(
                matches!(error, ApiError::InvalidArgument(_)),
                "{patch}: {error:?}"
            );
            assert_eq!(test.disk(), disk, "{patch}");
            assert_eq!(test.shown(), ["test/a"], "{patch}");
        }
        assert!(host
            .axo_model_policy_edit(
                None,
                AxoModelRuleSide::Allow,
                AxoModelRuleOp::Add,
                "[".into()
            )
            .is_err());
        assert_eq!(test.disk(), disk);

        // `null` deletes a provider's rules.
        host.settings_set_axo(rules(json!({"providers": {"test": null}})))
            .unwrap();
        assert_eq!(test.shown(), ["test/a", "test/b"]);
    }

    #[test]
    fn patch_merges_nested_settings_and_removes_cleared_objects() {
        let mut current = json!({"bash": {"ci": true, "promoteAfterMs": 10}, "modelRoles": {"dash": "test/m"}, "defaultModel": "test/m"});
        merge_patch(
            &mut current,
            json!({"bash": {"promoteAfterMs": 20}, "modelRoles": {"dash": null}, "defaultModel": null}),
        );
        assert_eq!(current, json!({"bash": {"ci": true, "promoteAfterMs": 20}}));
    }

    #[test]
    fn a_rule_saved_after_rows_were_read_refuses_the_stale_tick() {
        use AxoModelRuleOp::*;
        use AxoModelRuleSide::*;

        let test = TestHost::new();
        let host = &test.host;
        let providers = || vec!["test".to_owned()];
        let stale = host.axo_provider_models(providers()).unwrap();
        assert!(stale["test"].iter().all(|row| row.lock.is_none()));

        // Another client saves a rule; this one clicks its stale, unlocked row.
        host.axo_model_policy_edit(Some("test".into()), Block, Add, "^a$".into())
            .unwrap();
        let refused = host.axo_model_policy_set("test/a".into(), false);
        assert!(
            matches!(&refused, Err(ApiError::InvalidArgument(message)) if message.contains("blocked by a rule")),
            "{refused:?}"
        );
        let settings = host.settings_get_effective(None).unwrap().settings.axo;
        assert!(settings.model_policy.block.is_empty());
        assert_eq!(settings.model_policy.rules.providers["test"].block, ["^a$"]);
        let rows = host.axo_provider_models(providers()).unwrap();
        let locks: Vec<_> = rows["test"].iter().map(|row| row.lock).collect();
        assert_eq!(locks, [Some(AxoModelLock::Blocked), None]);

        host.axo_model_policy_edit(Some("test".into()), Block, Remove, "^a$".into())
            .unwrap();
        let settings = host.settings_get_effective(None).unwrap().settings.axo;
        assert!(settings.model_policy.rules.is_empty());

        let preview = host
            .axo_model_policy_preview(None, providers(), vec!["^test/".into(), "[".into()])
            .unwrap();
        assert!(preview.errors[1].is_some());
        assert_eq!(preview.matches, [Some(2), None]);
    }
}
