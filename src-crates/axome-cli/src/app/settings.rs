//! Tabbed Settings bottom-sheet key handling and live persistence
//! (`settings.jsonc`, model roles, memory, predict, CLI theme).

use std::path::Path;

use axome_protocol::axo_settings::{
    AxoCacheTtl, AxoCacheWarming, AxoQueueMode, AxoSubagentTier, AxoTierOnModelChange,
};
use crossterm::event::{KeyCode, KeyEvent};
use serde_json::json;

use crate::composer::edit_line_input;
use crate::settings_view::{
    next_thinking, rows_for_tab, SettingAction, SettingsEdit, SettingsEditTarget, SettingsModal,
    SETTINGS_TABS,
};
use crate::state::thinking_label;

use super::App;

impl App<'_> {
    pub(super) async fn handle_settings_key(
        &mut self,
        modal: &mut SettingsModal,
        key: KeyEvent,
    ) -> bool {
        if let Some(edit) = modal.edit_prompt.as_mut() {
            match key.code {
                KeyCode::Esc => {
                    modal.edit_prompt = None;
                }
                KeyCode::Tab => {
                    if matches!(
                        edit.target,
                        SettingsEditTarget::ModelRole(_) | SettingsEditTarget::DefaultModel
                    ) {
                        let q = edit.value.to_lowercase();
                        if let Some(found) = self.state.catalog.as_ref().and_then(|c| {
                            c.models
                                .iter()
                                .find(|m| m.selector.to_lowercase().contains(&q))
                                .map(|m| m.selector.clone())
                        }) {
                            edit.value = found;
                        }
                    }
                }
                KeyCode::Enter => {
                    let target = edit.target.clone();
                    let raw = edit.value.trim().to_owned();
                    modal.edit_prompt = None;
                    self.commit_settings_edit(modal, target, raw).await;
                }
                _ => {
                    edit_line_input(&mut edit.value, key);
                }
            }
            return true;
        }

        let tab = modal.tab;
        let rows = || rows_for_tab(&self.state, tab, self.palette.mode);
        match key.code {
            KeyCode::Esc => return false,
            KeyCode::Tab | KeyCode::Right => {
                modal.tab = (modal.tab + 1) % SETTINGS_TABS.len();
                modal.selected = 0;
            }
            KeyCode::BackTab | KeyCode::Left => {
                modal.tab = (modal.tab + SETTINGS_TABS.len() - 1) % SETTINGS_TABS.len();
                modal.selected = 0;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                modal.selected = modal.selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                modal.selected = (modal.selected + 1).min(rows().len().saturating_sub(1));
            }
            KeyCode::Char('d') | KeyCode::Delete => {
                if let Some(row) = rows().get(modal.selected) {
                    if let SettingAction::EditRole(role) = &row.action {
                        let patch = json!({ "modelRoles": { role: null } });
                        match self.backend.settings_set_axo(patch).await {
                            Ok(_) => {
                                self.reload_settings().await;
                                self.state.set_toast(format!("Cleared @{role}"), false);
                            }
                            Err(err) => self.state.set_toast(format!("Failed: {err}"), true),
                        }
                    }
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                if let Some(row) = rows().into_iter().nth(modal.selected) {
                    if !self.execute_setting_action(modal, row.action).await {
                        return false;
                    }
                }
            }
            _ => {}
        }
        true
    }

    async fn commit_settings_edit(
        &mut self,
        modal: &mut SettingsModal,
        target: SettingsEditTarget,
        raw: String,
    ) {
        match target {
            SettingsEditTarget::NewModelRoleName => {
                let role = raw.trim_start_matches('@').to_owned();
                if !role.is_empty() {
                    modal.edit_prompt = Some(SettingsEdit {
                        target: SettingsEditTarget::ModelRole(role.clone()),
                        label: format!("Assign model to @{role}"),
                        value: String::new(),
                        hint: "Enter provider/id[:effort][:tier] (Tab to autocomplete)".into(),
                    });
                }
            }
            SettingsEditTarget::DefaultModel => {
                let val = if raw.is_empty() {
                    json!(null)
                } else {
                    json!(raw)
                };
                self.patch_axo_setting(json!({ "defaultModel": val }), "Updated defaultModel")
                    .await;
            }
            SettingsEditTarget::ModelRole(role) => {
                let val = if raw.is_empty() {
                    json!(null)
                } else {
                    json!(raw)
                };
                self.patch_axo_setting(
                    json!({ "modelRoles": { role: val } }),
                    "Updated model role",
                )
                .await;
            }
            SettingsEditTarget::DefaultPersona => {
                let val = if raw.is_empty() || raw.eq_ignore_ascii_case("default") {
                    json!(null)
                } else {
                    json!(raw)
                };
                self.patch_axo_setting(json!({ "defaultAgent": val }), "Updated default persona")
                    .await;
            }
            SettingsEditTarget::PlansDir => {
                if !raw.is_empty() {
                    self.patch_axo_setting(json!({ "plansDir": raw }), "Updated plansDir")
                        .await;
                }
            }
            SettingsEditTarget::ReadOutlineMinBytes => {
                if let Ok(bytes) = raw.parse::<u64>() {
                    self.patch_axo_setting(
                        json!({ "read": { "outlineMinBytes": bytes } }),
                        "Updated read outline threshold",
                    )
                    .await;
                } else {
                    self.state.set_toast("Enter a non-negative integer.", true);
                }
            }
        }
    }

    async fn execute_setting_action(
        &mut self,
        modal: &mut SettingsModal,
        action: SettingAction,
    ) -> bool {
        let eff = self.state.effective_settings();

        match action {
            SettingAction::EditDefaultModel => {
                modal.edit_prompt = Some(SettingsEdit {
                    target: SettingsEditTarget::DefaultModel,
                    label: "Default model".into(),
                    value: eff.axo.default_model.clone().unwrap_or_default(),
                    hint: "provider/id[:effort][:tier] — leave blank to unset".into(),
                });
            }
            SettingAction::CycleDefaultThinking => {
                let next = next_thinking(eff.axo.default_thinking_level);
                self.patch_axo_setting(
                    json!({ "defaultThinkingLevel": thinking_label(next) }),
                    "Updated default thinking",
                )
                .await;
            }
            SettingAction::CycleTierOnModelChange => {
                let next = match eff.axo.service_tier.on_model_change {
                    AxoTierOnModelChange::Reset => "keep",
                    AxoTierOnModelChange::Keep => "reset",
                };
                self.patch_axo_setting(
                    json!({ "serviceTier": { "onModelChange": next } }),
                    "Updated tier-on-model-change",
                )
                .await;
            }
            SettingAction::CycleSubagentTier => {
                let next = match eff.axo.subagents.service_tier {
                    AxoSubagentTier::Standard => "inherit",
                    AxoSubagentTier::Inherit => "standard",
                };
                self.patch_axo_setting(
                    json!({ "subagents": { "serviceTier": next } }),
                    "Updated subagent tier",
                )
                .await;
            }
            SettingAction::EditRole(role) => {
                let current = eff.axo.model_roles.get(&role).cloned().unwrap_or_default();
                modal.edit_prompt = Some(SettingsEdit {
                    target: SettingsEditTarget::ModelRole(role.clone()),
                    label: format!("Model for @{role}"),
                    value: current,
                    hint: "provider/id[:effort][:tier] — leave blank to inherit @default".into(),
                });
            }
            SettingAction::AddCustomRole => {
                modal.edit_prompt = Some(SettingsEdit {
                    target: SettingsEditTarget::NewModelRoleName,
                    label: "New model role name".into(),
                    value: String::new(),
                    hint: "Role identifier without @ (e.g. review, fast)".into(),
                });
            }
            SettingAction::EditDefaultPersona => {
                modal.edit_prompt = Some(SettingsEdit {
                    target: SettingsEditTarget::DefaultPersona,
                    label: "Default persona".into(),
                    value: eff.axo.default_agent.clone().unwrap_or_default(),
                    hint: "Root agent name, or blank for Default".into(),
                });
            }
            SettingAction::ToggleTheme => {
                let next = self.palette.mode.toggle();
                self.set_theme_mode(next);
            }
            SettingAction::ToggleProjectColors => {
                self.set_project_colors(!self.state.project_colors);
            }
            SettingAction::ToggleShowImages => {
                self.set_show_images(!self.state.show_images);
            }
            SettingAction::ToggleGenerateTitles => {
                self.patch_axo_setting(
                    json!({ "generateTitles": !eff.axo.generate_titles }),
                    "Toggled generateTitles",
                )
                .await;
            }
            SettingAction::EditPlansDir => {
                modal.edit_prompt = Some(SettingsEdit {
                    target: SettingsEditTarget::PlansDir,
                    label: "Plans directory".into(),
                    value: eff.axo.plans_dir.clone(),
                    hint: "Relative to project folder or absolute path".into(),
                });
            }
            SettingAction::CycleCacheTtlRoot => {
                let next = match eff.axo.cache_ttl.root {
                    None => json!("5m"),
                    Some(AxoCacheTtl::Short) => json!("1h"),
                    Some(AxoCacheTtl::Long) => json!(null),
                };
                self.patch_axo_setting(
                    json!({ "cacheTtl": { "root": next } }),
                    "Updated root cache TTL",
                )
                .await;
            }
            SettingAction::CycleCacheTtlChild => {
                let next = match eff.axo.cache_ttl.child {
                    AxoCacheTtl::Short => "1h",
                    AxoCacheTtl::Long => "5m",
                };
                self.patch_axo_setting(
                    json!({ "cacheTtl": { "child": next } }),
                    "Updated child cache TTL",
                )
                .await;
            }
            SettingAction::CycleCacheWarming => {
                let next = match eff.axo.cache_warming {
                    AxoCacheWarming::Off => "streaming",
                    AxoCacheWarming::Streaming => "idle",
                    AxoCacheWarming::Idle => "off",
                };
                self.patch_axo_setting(json!({ "cacheWarming": next }), "Updated cache warming")
                    .await;
            }
            SettingAction::CycleSteeringMode => {
                let next = match eff.axo.steering_mode {
                    AxoQueueMode::All => "one-at-a-time",
                    AxoQueueMode::OneAtATime => "all",
                };
                self.patch_axo_setting(json!({ "steeringMode": next }), "Updated steering mode")
                    .await;
            }
            SettingAction::CycleFollowUpMode => {
                let next = match eff.axo.follow_up_mode {
                    AxoQueueMode::All => "one-at-a-time",
                    AxoQueueMode::OneAtATime => "all",
                };
                self.patch_axo_setting(json!({ "followUpMode": next }), "Updated follow-up mode")
                    .await;
            }
            SettingAction::ToggleExtendedContext => {
                self.patch_axo_setting(
                    json!({ "extendedContext": !eff.axo.extended_context }),
                    "Toggled extendedContext",
                )
                .await;
            }
            SettingAction::ToggleNestedContextFiles => {
                self.patch_axo_setting(
                    json!({ "nestedContextFiles": !eff.axo.nested_context_files }),
                    "Toggled nestedContextFiles",
                )
                .await;
            }
            SettingAction::ToggleHomeAgentsDir => {
                self.patch_axo_setting(
                    json!({ "homeAgentsDir": !eff.axo.home_agents_dir }),
                    "Toggled homeAgentsDir",
                )
                .await;
            }
            SettingAction::ToggleCodemode => {
                self.patch_axo_setting(
                    json!({ "codemode": { "enabled": !eff.axo.codemode.enabled } }),
                    "Toggled codemode",
                )
                .await;
            }
            SettingAction::ToggleBashBlockToolViews => {
                self.patch_axo_setting(
                    json!({ "bash": { "blockToolViews": !eff.axo.bash.block_tool_views } }),
                    "Toggled bash.blockToolViews",
                )
                .await;
            }
            SettingAction::ToggleBashCi => {
                self.patch_axo_setting(
                    json!({ "bash": { "ci": !eff.axo.bash.ci } }),
                    "Toggled bash.ci",
                )
                .await;
            }
            SettingAction::EditReadOutlineMinBytes => {
                modal.edit_prompt = Some(SettingsEdit {
                    target: SettingsEditTarget::ReadOutlineMinBytes,
                    label: "Read outline threshold (bytes)".into(),
                    value: eff.axo.read.outline_min_bytes.to_string(),
                    hint: "0 disables outlines (default 24000)".into(),
                });
            }
            SettingAction::ToggleMemoryEnabled => {
                let mut mem = eff.memory.clone();
                mem.enabled = !mem.enabled;
                self.save_memory_settings(mem).await;
            }
            SettingAction::ToggleMemorySemantic => {
                let mut mem = eff.memory.clone();
                mem.semantic = !mem.semantic;
                self.save_memory_settings(mem).await;
            }
            SettingAction::ToggleMemoryCaptureCompaction => {
                let mut mem = eff.memory.clone();
                mem.capture.compaction = !mem.capture.compaction;
                self.save_memory_settings(mem).await;
            }
            SettingAction::ToggleMemoryCaptureClose => {
                let mut mem = eff.memory.clone();
                mem.capture.close = !mem.capture.close;
                self.save_memory_settings(mem).await;
            }
            SettingAction::ToggleMemoryCaptureNotify => {
                let mut mem = eff.memory.clone();
                mem.capture.notify = !mem.capture.notify;
                self.save_memory_settings(mem).await;
            }
            SettingAction::TogglePredictEnabled => {
                let mut pred = eff.predict.clone();
                pred.enabled = !pred.enabled;
                self.save_predict_settings(pred).await;
            }
            SettingAction::TogglePredictModel => {
                let mut pred = eff.predict.clone();
                pred.model = !pred.model;
                self.save_predict_settings(pred).await;
            }
            SettingAction::CyclePredictNextWords => {
                let mut pred = eff.predict.clone();
                pred.next_words = (pred.next_words + 1) % 3;
                self.save_predict_settings(pred).await;
            }
            SettingAction::OpenGlobalSettingsFile => {
                if let Ok(res) = self.backend.settings_create_global_file().await {
                    let _ = self.open_in_external_editor(Path::new(&res.path));
                    self.reload_settings().await;
                }
            }
            SettingAction::OpenFolderSettingsFile => {
                if let Ok(res) = self
                    .backend
                    .settings_open_folder_file(self.state.folder.clone())
                    .await
                {
                    let _ = self.open_in_external_editor(Path::new(&res.path));
                    self.reload_settings().await;
                }
            }
            SettingAction::OpenModelsFile => {
                if let Ok(res) = self.backend.axo_create_models_file().await {
                    let _ = self.open_in_external_editor(Path::new(&res.path));
                    self.reload_settings().await;
                }
            }
            SettingAction::OpenProviders => {
                self.open_providers_overlay().await;
                return false;
            }
            SettingAction::OpenNix => {
                self.open_nix_overlay().await;
                return false;
            }
        }
        true
    }

    async fn patch_axo_setting(&mut self, patch: serde_json::Value, ok_msg: &str) {
        match self.backend.settings_set_axo(patch).await {
            Ok(_) => {
                self.reload_settings().await;
                self.state.set_toast(ok_msg, false);
            }
            Err(err) => self.state.set_toast(format!("Setting failed: {err}"), true),
        }
    }

    async fn save_memory_settings(&mut self, mem: axome_protocol::settings::MemorySettings) {
        match self.backend.settings_set_memory(mem).await {
            Ok(_) => {
                self.reload_settings().await;
                self.state.memory_status = self.backend.memory_status().await.ok();
                self.state.set_toast("Updated memory settings", false);
            }
            Err(err) => self
                .state
                .set_toast(format!("Memory setting failed: {err}"), true),
        }
    }

    async fn save_predict_settings(&mut self, pred: axome_protocol::settings::PredictSettings) {
        match self.backend.settings_set_predict(pred).await {
            Ok(_) => {
                self.reload_settings().await;
                self.state.set_toast("Updated predict settings", false);
            }
            Err(err) => self
                .state
                .set_toast(format!("Predict setting failed: {err}"), true),
        }
    }
}
