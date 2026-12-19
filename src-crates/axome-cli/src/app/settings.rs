//! Tabbed Settings bottom-sheet key handling and live persistence
//! (`settings.jsonc`, model roles, memory, predict, CLI theme).

use std::path::Path;

use axome_protocol::settings::{MemorySettings, PredictSettings};
use crossterm::event::{KeyCode, KeyEvent};
use serde_json::json;

use crate::composer::edit_line_input;
use crate::settings_view::{
    matching_models, role_patch, rows_for_tab, CliToggle, SettingAction, SettingsEdit,
    SettingsEditTarget, SettingsFile, SettingsModal, SettingsSheet, SETTINGS_TABS,
};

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
                    if edit.target.takes_model() {
                        if let Some(found) = self.state.catalog.as_ref().and_then(|c| {
                            matching_models(&c.models, &edit.value)
                                .next()
                                .map(|m| m.selector.clone())
                        }) {
                            edit.value = found;
                        }
                    }
                }
                KeyCode::Enter => {
                    if let Some(edit) = modal.edit_prompt.take() {
                        let raw = edit.value.trim().to_owned();
                        self.commit_settings_edit(modal, edit.target, raw).await;
                    }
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
                if let Some(SettingAction::Edit(SettingsEditTarget::ModelRole(role))) =
                    rows().into_iter().nth(modal.selected).map(|row| row.action)
                {
                    self.patch_axo_setting(role_patch(&role, None), &format!("Cleared @{role}"))
                        .await;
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
        let value = (!raw.is_empty()).then_some(raw.as_str());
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
                self.patch_axo_setting(json!({ "defaultModel": value }), "Updated defaultModel")
                    .await;
            }
            SettingsEditTarget::ModelRole(role) => {
                self.patch_axo_setting(role_patch(&role, value), "Updated model role")
                    .await;
            }
            SettingsEditTarget::DefaultPersona => {
                let agent = value.filter(|v| !v.eq_ignore_ascii_case("default"));
                self.patch_axo_setting(json!({ "defaultAgent": agent }), "Updated default persona")
                    .await;
            }
            SettingsEditTarget::PlansDir => {
                if let Some(dir) = value {
                    self.patch_axo_setting(json!({ "plansDir": dir }), "Updated plansDir")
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

    /// Applies a Settings row's change; `false` when it replaced the sheet.
    async fn execute_setting_action(
        &mut self,
        modal: &mut SettingsModal,
        action: SettingAction,
    ) -> bool {
        let eff = self.state.effective_settings();
        match action {
            SettingAction::Edit(target) => modal.edit_prompt = Some(target.prompt(&eff.axo)),
            SettingAction::Axo(patch, feedback) => {
                let patch = patch(&eff.axo);
                self.patch_axo_setting(patch, feedback).await;
            }
            SettingAction::Memory(change) => {
                let mut memory = eff.memory.clone();
                change(&mut memory);
                self.save_memory_settings(memory).await;
            }
            SettingAction::Predict(change) => {
                let mut predict = eff.predict.clone();
                change(&mut predict);
                self.save_predict_settings(predict).await;
            }
            SettingAction::Pref(CliToggle::Theme) => {
                let next = self.palette.mode.toggle();
                self.set_theme_mode(next);
            }
            SettingAction::Pref(CliToggle::ProjectColors) => {
                self.set_project_colors(!self.state.project_colors);
            }
            SettingAction::Pref(CliToggle::ShowImages) => {
                self.set_show_images(!self.state.show_images);
            }
            SettingAction::OpenFile(file) => {
                let created = match file {
                    SettingsFile::Global => {
                        self.backend
                            .call(async |c| c.settings_create_global_file().await)
                            .await
                    }
                    SettingsFile::Folder => {
                        self.backend
                            .in_folder(&self.state.folder, async |c, folder| {
                                c.settings_open_folder_file(folder).await
                            })
                            .await
                    }
                    SettingsFile::Models => {
                        self.backend
                            .call(async |c| c.axo_create_models_file().await)
                            .await
                    }
                };
                if let Ok(res) = created {
                    let _ = self.open_in_external_editor(Path::new(&res.path));
                    self.reload_settings().await;
                }
            }
            SettingAction::Navigate(SettingsSheet::Providers) => {
                self.open_providers_overlay().await;
                return false;
            }
            SettingAction::Navigate(SettingsSheet::Nix) => {
                self.open_nix_overlay().await;
                return false;
            }
        }
        true
    }

    async fn patch_axo_setting(&mut self, patch: serde_json::Value, ok_msg: &str) {
        match self
            .backend
            .call(async |c| c.settings_set_axo(patch).await)
            .await
        {
            Ok(_) => {
                self.reload_settings().await;
                self.state.set_toast(ok_msg, false);
            }
            Err(err) => self.state.set_toast(format!("Setting failed: {err}"), true),
        }
    }

    async fn save_memory_settings(&mut self, mem: MemorySettings) {
        match self
            .backend
            .call(async |c| c.settings_set_memory(mem).await)
            .await
        {
            Ok(_) => {
                self.reload_settings().await;
                self.state.memory_status = self
                    .backend
                    .call(async |c| c.memory_status().await)
                    .await
                    .ok();
                self.state.set_toast("Updated memory settings", false);
            }
            Err(err) => self
                .state
                .set_toast(format!("Memory setting failed: {err}"), true),
        }
    }

    async fn save_predict_settings(&mut self, pred: PredictSettings) {
        match self
            .backend
            .call(async |c| c.settings_set_predict(pred).await)
            .await
        {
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
