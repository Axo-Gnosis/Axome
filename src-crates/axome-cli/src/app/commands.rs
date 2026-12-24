//! Composer submission, slash command dispatch, Command Palette execution,
//! session/turn actions, and external `$EDITOR` helpers.

use std::path::{Path, PathBuf};

use axome_protocol::chat::{ChatEntryBody, ChatForkOutcome, ChatThinking};
use serde_json::json;

use super::prefs::CliPrefs;
use crate::composer::{LocalCommand, ParsedSubmission};
use crate::overlays::{next_effort, Overlay, PaletteAction};
use crate::state::{thinking_label, DrawerKind, DrawerTarget, Focus};
use crate::theme::ThemeMode;

use super::drawer::edited_file;
use super::inspector::InspectorReads;
use super::App;

impl App<'_> {
    pub(super) async fn submit_composer(&mut self, follow_up: bool) {
        let commands = self
            .state
            .chat
            .as_ref()
            .map(|c| c.commands.as_slice())
            .unwrap_or_default();
        let raw = self.composer.text().to_owned();
        let Some(parsed) = self
            .composer
            .parse_submission(commands, Path::new(&self.state.folder))
        else {
            return;
        };

        self.composer.record_history(&raw);

        match parsed {
            ParsedSubmission::CliCommand { command, arg } => {
                self.composer.clear();
                self.run_cli_command(command, &arg).await;
            }
            ParsedSubmission::Mode { mode, parts } => {
                let Some(sid) = self.state.session_id().map(ToOwned::to_owned) else {
                    return;
                };
                match self
                    .backend
                    .in_folder(&self.state.folder, async |c, folder| {
                        c.chat_set_mode(folder, sid, mode, parts).await
                    })
                    .await
                {
                    Ok(()) => {
                        self.composer.clear();
                        self.state.scroll.scroll_to_bottom();
                    }
                    Err(err) => self.state.set_toast(format!("Mode failed: {err}"), true),
                }
            }
            ParsedSubmission::SessionCommand { name, args } => {
                let Some(sid) = self.state.session_id().map(ToOwned::to_owned) else {
                    return;
                };
                match self
                    .backend
                    .in_folder(&self.state.folder, async |c, folder| {
                        c.chat_run_command(folder, sid, name, args).await
                    })
                    .await
                {
                    Ok(()) => self.composer.clear(),
                    Err(err) => self.state.set_toast(format!("Command failed: {err}"), true),
                }
            }
            ParsedSubmission::Shell { command, attach } => {
                self.composer.clear();
                self.start_local_shell(command, attach).await;
            }
            ParsedSubmission::Parts(parts) => {
                let Some(sid) = self.state.session_id().map(ToOwned::to_owned) else {
                    self.state.set_toast("No active session.", true);
                    return;
                };
                let folder = self.state.folder.clone();
                let res = if self.state.is_running() {
                    if follow_up {
                        self.backend
                            .in_folder(&folder, async |c, folder| {
                                c.chat_follow_up(folder, sid, parts).await
                            })
                            .await
                    } else {
                        self.backend
                            .in_folder(&folder, async |c, folder| {
                                c.chat_steer(folder, sid, parts).await
                            })
                            .await
                    }
                } else {
                    self.backend
                        .in_folder(&folder, async |c, folder| {
                            c.chat_prompt(folder, sid, uuid::Uuid::new_v4().to_string(), parts)
                                .await
                        })
                        .await
                };
                match res {
                    Ok(()) => {
                        self.composer.clear();
                        self.state.scroll.scroll_to_bottom();
                    }
                    Err(err) => self.state.set_toast(format!("Send failed: {err}"), true),
                }
            }
        }
    }

    async fn run_cli_command(&mut self, command: LocalCommand, arg: &str) {
        match command {
            LocalCommand::Quit => self.should_quit = true,
            LocalCommand::Help => self.overlay = Some(Overlay::Help),
            LocalCommand::Resume => {
                if arg.is_empty() {
                    self.open_sessions_overlay();
                } else {
                    let target = self
                        .state
                        .folder_chats()
                        .find(|row| row.session_id.starts_with(arg))
                        .map(|row| row.session_id.clone())
                        .unwrap_or_else(|| arg.to_owned());
                    if let Err(err) = self
                        .open_session(self.state.folder.clone(), target, true)
                        .await
                    {
                        self.state.set_toast(format!("Resume failed: {err}"), true);
                    }
                }
            }
            LocalCommand::Theme => {
                let next = if arg.is_empty() {
                    self.palette.mode.toggle()
                } else if let Some(parsed) = ThemeMode::parse_name(arg) {
                    parsed
                } else {
                    self.state.set_toast(
                        format!("Unknown theme '{arg}' — use 'axome' or 'terminal'"),
                        true,
                    );
                    return;
                };
                self.set_theme_mode(next);
            }
            LocalCommand::Tree => self.open_tree_overlay().await,
            LocalCommand::Settings => self.open_settings_overlay().await,
            LocalCommand::Sessions => self.open_sessions_overlay(),
            LocalCommand::New => self.start_new_session().await,
            LocalCommand::Roles => self.open_models_overlay(0),
            LocalCommand::Models => self.open_models_overlay(1),
            LocalCommand::Tier => {
                if !self.state.require(|c| c.can_switch_tier, "Service tier") {
                    return;
                }
                if let Some(sid) = self.state.session_id().map(ToOwned::to_owned) {
                    let args = json!({ "tier": if arg.is_empty() { "standard" } else { arg } });
                    if let Err(err) = self
                        .backend
                        .in_folder(&self.state.folder, async |c, folder| {
                            c.chat_run_command(folder, sid, "tier".into(), args).await
                        })
                        .await
                    {
                        self.state.set_toast(format!("Tier failed: {err}"), true);
                    }
                }
            }
            LocalCommand::Persona => {
                if let Some(sid) = self.state.session_id().map(ToOwned::to_owned) {
                    let target = if arg.is_empty() || arg.eq_ignore_ascii_case("default") {
                        None
                    } else {
                        Some(arg.to_owned())
                    };
                    let _ = self
                        .backend
                        .in_folder(&self.state.folder, async |c, folder| {
                            c.chat_set_agent(folder, sid, target).await
                        })
                        .await;
                }
            }
            LocalCommand::Providers => self.open_providers_overlay().await,
            LocalCommand::Nix => self.open_nix_overlay().await,
            LocalCommand::Worktree => self.open_worktrees_overlay().await,
            LocalCommand::Title => {
                if arg.eq_ignore_ascii_case("auto") {
                    if let Some(sid) = self.state.session_id().map(ToOwned::to_owned) {
                        let _ = self
                            .backend
                            .in_folder(&self.state.folder, async |c, folder| {
                                c.chat_regenerate_title(folder, sid).await
                            })
                            .await;
                    }
                } else if !arg.is_empty() {
                    if let Some(sid) = self.state.session_id().map(ToOwned::to_owned) {
                        let title = Some(arg.to_owned());
                        let _ = self
                            .backend
                            .in_folder(&self.state.folder, async |c, folder| {
                                c.chat_set_title(folder, sid, title).await
                            })
                            .await;
                    }
                } else {
                    self.open_title_editor();
                }
            }
            LocalCommand::Fork => self.fork_latest_turn().await,
        }
    }

    pub(super) async fn toggle_drawer(&mut self) {
        if self.state.drawer.open {
            self.state.drawer.open = false;
            if self.state.focus == Focus::Drawer {
                self.state.focus = Focus::Composer;
            }
        } else {
            self.open_drawer(self.state.drawer.active).await;
        }
    }

    pub(super) async fn open_nix_overlay(&mut self) {
        self.state.nix = self
            .backend
            .in_folder(&self.state.folder, async |c, folder| {
                c.nix_detect(folder).await
            })
            .await
            .ok();
        self.overlay = Some(Overlay::Nix { selected: 0 });
    }

    pub(super) async fn open_worktrees_overlay(&mut self) {
        self.state.worktrees = self
            .backend
            .in_folder(&self.state.folder, async |c, folder| {
                c.git_worktree_list(folder).await
            })
            .await
            .ok();
        self.overlay = Some(Overlay::Worktrees {
            selected: 0,
            new_branch: None,
        });
    }

    pub(super) fn cycle_fold(&mut self) {
        self.state.fold_level = self.state.fold_level.cycle();
        self.state.toggled_turns.clear();
        self.state.toggled_steps.clear();
        self.state.toggled_calls.clear();
        self.state.toggled_changes.clear();
    }

    pub(super) fn open_title_editor(&mut self) {
        let cur = self
            .state
            .chat
            .as_ref()
            .and_then(|c| c.live.title.clone())
            .unwrap_or_default();
        self.overlay = Some(Overlay::RenameTitle { input: cur });
    }

    pub(super) async fn run_palette_action(&mut self, action: PaletteAction) {
        match action {
            PaletteAction::OpenTree => self.open_tree_overlay().await,
            PaletteAction::OpenSettings => self.open_settings_overlay().await,
            PaletteAction::NewSession => self.start_new_session().await,
            PaletteAction::OpenSessions => self.open_sessions_overlay(),
            PaletteAction::OpenRoles => self.open_models_overlay(0),
            PaletteAction::OpenModels => self.open_models_overlay(1),
            PaletteAction::OpenProviders => self.open_providers_overlay().await,
            PaletteAction::OpenNix => self.open_nix_overlay().await,
            PaletteAction::OpenWorktrees => self.open_worktrees_overlay().await,
            PaletteAction::ToggleDrawer => self.toggle_drawer().await,
            PaletteAction::OpenDrawer(kind) => self.open_drawer(kind).await,
            PaletteAction::JotNote => {
                self.overlay = Some(Overlay::JotNote {
                    input: String::new(),
                });
            }
            PaletteAction::PasteImage => self.paste_clipboard_image().await,
            PaletteAction::ToggleTheme => {
                let next = self.palette.mode.toggle();
                self.set_theme_mode(next);
            }
            PaletteAction::ToggleFolderColors => {
                self.set_folder_colors(!self.state.folder_colors);
            }
            PaletteAction::ToggleShowImages => {
                self.set_show_images(!self.state.show_images);
            }
            PaletteAction::CycleFold => self.cycle_fold(),
            PaletteAction::CycleEffort => self.cycle_effort().await,
            PaletteAction::Compact => self.run_compact().await,
            PaletteAction::RegenerateTitle => {
                if let Some(sid) = self.state.session_id().map(ToOwned::to_owned) {
                    let _ = self
                        .backend
                        .in_folder(&self.state.folder, async |c, folder| {
                            c.chat_regenerate_title(folder, sid).await
                        })
                        .await;
                }
            }
            PaletteAction::RenameTitle => self.open_title_editor(),
            PaletteAction::ForkLatest => self.fork_latest_turn().await,
            PaletteAction::OpenEditor => self.edit_draft_in_external_editor(),
            PaletteAction::CopyLastReply => self.copy_last_reply(),
            // Quiet on success; failures still toast.
            PaletteAction::RefreshUsage => {
                self.refresh_usage().await;
            }
            PaletteAction::Help => self.overlay = Some(Overlay::Help),
            PaletteAction::Quit => self.should_quit = true,
        }
    }

    pub(super) async fn paste_clipboard_image(&mut self) {
        let result = tokio::task::spawn_blocking(super::clipboard::read_clipboard_image).await;
        match result {
            Ok(Ok(img)) => {
                let kb = (img.byte_len as f64 / 1024.0).max(0.1);
                let name = img.name.clone();
                self.composer
                    .insert_image_attachment(img.name, img.bytes_b64);
                self.state.focus = Focus::Composer;
                self.state
                    .set_toast(format!("Attached {name} ({kb:.1} KiB)."), false);
            }
            Ok(Err(err)) => self.state.set_toast(format!("{err}"), true),
            Err(err) => self
                .state
                .set_toast(format!("Clipboard read failed: {err}"), true),
        }
    }

    pub(super) fn copy_text(&mut self, label: &str, text: &str) {
        if text.is_empty() {
            self.state
                .set_toast(format!("Nothing to copy ({label})."), false);
            return;
        }
        match self.term.copy_to_clipboard(text) {
            Ok(()) => {
                let lines = text.lines().count().max(1);
                let detail = if lines > 1 {
                    format!("{lines} lines")
                } else {
                    format!("{} chars", text.chars().count())
                };
                self.state
                    .set_toast(format!("Copied {label} ({detail})."), false);
            }
            Err(err) => self
                .state
                .set_toast(format!("Clipboard copy failed: {err}"), true),
        }
    }

    pub(super) fn copy_last_reply(&mut self) {
        let text = self
            .state
            .chat
            .as_ref()
            .and_then(|chat| crate::transcript::last_reply(&chat.entries));
        match text {
            Some(reply) => self.copy_text("last reply", &reply),
            None => self
                .state
                .set_toast("No assistant reply to copy yet.", false),
        }
    }

    pub(super) fn copy_selected_turn(&mut self) {
        let Some(sel_id) = self.state.selected_turn.clone() else {
            self.copy_last_reply();
            return;
        };
        let Some(chat) = self.state.chat.as_ref() else {
            return;
        };
        if let Some((label, text)) = crate::transcript::turn_copy_text(&chat.entries, &sel_id) {
            self.copy_text(label, &text);
        } else {
            self.state
                .set_toast("Nothing to copy in selected turn.", false);
        }
    }

    pub(super) async fn open_drawer(&mut self, kind: DrawerKind) {
        self.state.drawer.open = true;
        if self.state.drawer.active != kind {
            self.state.drawer.active = kind;
            self.state.drawer.reset_selection();
        }
        self.state.focus = Focus::Drawer;

        self.read_inspector(InspectorReads::entry(kind)).await;
    }

    pub(super) async fn start_new_session(&mut self) {
        match self.new_chat(Vec::new()).await {
            Ok(()) => self.state.set_toast("Started new chat session.", false),
            Err(err) => self
                .state
                .set_toast(format!("New chat failed: {err}"), true),
        }
    }

    pub(super) async fn cycle_effort(&mut self) {
        if !self
            .state
            .require(|c| c.can_switch_thinking, "Reasoning effort switching")
        {
            return;
        }
        let Some(chat) = self.state.chat.as_ref() else {
            return;
        };
        let sid = chat.session_id.clone();
        let cur = chat.live.selected.thinking.unwrap_or(ChatThinking::Off);
        let next = next_effort(cur, &chat.live.available_thinking);
        let _ = self
            .backend
            .in_folder(&self.state.folder, async |c, folder| {
                c.chat_run_command(
                    folder,
                    sid,
                    "thinking".into(),
                    json!({ "level": thinking_label(next) }),
                )
                .await
            })
            .await;
        self.state
            .set_toast(format!("Effort: {}", thinking_label(next)), false);
    }

    pub(super) async fn run_compact(&mut self) {
        if !self.state.require(|c| c.can_compact, "Compaction") {
            return;
        }
        if let Some(sid) = self.state.session_id().map(ToOwned::to_owned) {
            if let Err(err) = self
                .backend
                .in_folder(&self.state.folder, async |c, folder| {
                    c.chat_run_command(folder, sid, "compact".into(), json!({}))
                        .await
                })
                .await
            {
                self.state.set_toast(format!("Compact failed: {err}"), true);
            }
        }
    }

    pub(super) async fn fork_latest_turn(&mut self) {
        if self.state.chat.is_none() {
            return;
        }
        if let Some(reason) = self.state.fork_block_reason(None) {
            self.state.set_toast(reason, true);
            return;
        }
        let Some(entry_id) = self.state.latest_fork_target() else {
            let msg = if self.state.capabilities().can_fork_at_entry {
                "No user turn to fork from."
            } else {
                "No completed entry to fork from."
            };
            self.state.set_toast(msg, false);
            return;
        };
        self.fork_entry(entry_id).await;
    }

    pub(super) async fn fork_entry(&mut self, entry_id: String) {
        let Some(sid) = self.state.session_id().map(ToOwned::to_owned) else {
            return;
        };
        if let Some(reason) = self.state.fork_block_reason(Some(&entry_id)) {
            self.state.set_toast(reason, true);
            return;
        }
        match self
            .backend
            .in_folder(&self.state.folder, async |c, folder| {
                c.chat_fork(folder, sid, entry_id).await
            })
            .await
        {
            Ok(info) => {
                if let Err(err) = self.attach_session(info.session_id).await {
                    self.state
                        .set_toast(format!("Attach fork failed: {err}"), true);
                } else {
                    if let Some(parts) = info.editable {
                        self.composer.prepend_parts(&parts);
                    }
                    let toast = match info.outcome {
                        ChatForkOutcome::Native => "Forked session.",
                        ChatForkOutcome::SeededExcerpt => {
                            "Forked into a fresh session (seeded with prior history)."
                        }
                        ChatForkOutcome::SeededSummarized => {
                            "Forked into a fresh session (summarized history)."
                        }
                    };
                    self.state.set_toast(toast, false);
                }
            }
            Err(err) => self.state.set_toast(format!("Fork failed: {err}"), true),
        }
    }

    pub(super) async fn abort_active_run(&mut self) {
        if let Some(sid) = self.state.session_id().map(ToOwned::to_owned) {
            let _ = self
                .backend
                .in_folder(&self.state.folder, async |c, folder| {
                    c.chat_abort(folder, sid).await
                })
                .await;
        }
    }

    pub(super) async fn withdraw_first_queued(&mut self, into_composer: bool) {
        let Some(chat) = self.state.chat.as_ref() else {
            return;
        };
        let Some(first) = chat.live.queue.first() else {
            return;
        };
        let sid = chat.session_id.clone();
        let sub_id = first.submission_id.clone();
        match self
            .backend
            .in_folder(&self.state.folder, async |c, folder| {
                c.chat_withdraw(folder, sid, sub_id).await
            })
            .await
        {
            Ok(parts) => {
                if into_composer {
                    self.composer.prepend_parts(&parts);
                }
            }
            Err(err) => self
                .state
                .set_toast(format!("Withdraw failed: {err}"), true),
        }
    }

    fn persist_cli_prefs(&self) {
        CliPrefs {
            theme: self.palette.mode,
            show_images: self.state.show_images,
            folder_colors: self.state.folder_colors,
        }
        .save(self.backend.config_dir());
    }

    pub(super) fn set_theme_mode(&mut self, mode: ThemeMode) {
        self.palette.set_mode(mode);
        self.persist_cli_prefs();
        self.term.invalidate();
        self.state
            .set_toast(format!("Theme: {}", mode.label()), false);
    }

    pub(super) fn set_folder_colors(&mut self, enabled: bool) {
        self.state.folder_colors = enabled;
        self.palette
            .set_folder_tone(enabled.then_some(self.state.folder.as_str()));
        self.persist_cli_prefs();
        self.term.invalidate();
        self.state.set_toast(
            if enabled {
                "Folder colors: on"
            } else {
                "Folder colors: off"
            },
            false,
        );
    }

    pub(super) fn set_show_images(&mut self, enabled: bool) {
        self.state.show_images = enabled;
        self.images.set_enabled(enabled);
        self.persist_cli_prefs();
        self.term.invalidate();
        let label = if !enabled {
            "Inline images: off"
        } else if self.images.supported() {
            "Inline images: on"
        } else {
            "Inline images: on (terminal does not advertise Kitty graphics)"
        };
        self.state.set_toast(label, false);
    }

    pub(super) fn open_in_external_editor(&mut self, path: &Path) -> anyhow::Result<()> {
        let res = self.term.run_external_editor(path);
        self.images.forget_resident();
        self.sync_title();
        res
    }

    pub(super) fn edit_draft_in_external_editor(&mut self) {
        let tmp = std::env::temp_dir().join(format!("axome-draft-{}.md", uuid::Uuid::new_v4()));
        if std::fs::write(&tmp, self.composer.text()).is_err() {
            return;
        }
        if let Err(err) = self.open_in_external_editor(&tmp) {
            self.state.set_toast(format!("Editor error: {err}"), true);
        } else if let Ok(updated) = std::fs::read_to_string(&tmp) {
            let trimmed = updated.trim_end_matches('\n').to_owned();
            self.composer.editor.set_text(trimmed);
            self.composer.editor.move_to_end();
        }
        let _ = std::fs::remove_file(&tmp);
    }

    pub(super) fn open_selected_file_in_editor(&mut self) {
        if self.state.drawer.active != DrawerKind::Changes || self.state.drawer.in_detail() {
            return;
        }
        let target = match (self.state.drawer.files_tab, self.state.drawer.selected()) {
            (0, Some(DrawerTarget::Edited(key))) => {
                edited_file(&self.state, key).map(|file| PathBuf::from(&file.path))
            }
            (1, Some(DrawerTarget::Local(path))) => {
                self.state.local_files.as_ref().and_then(|local| {
                    local
                        .files
                        .iter()
                        .find(|file| file.path == *path)
                        .map(|file| Path::new(&local.root).join(&file.path))
                })
            }
            _ => None,
        };
        if let Some(path) = target {
            if let Err(err) = self.open_in_external_editor(&path) {
                self.state.set_toast(format!("Editor error: {err}"), true);
            }
        }
    }

    pub(super) fn step_selected_turn(&mut self, delta: isize) {
        let count = self.state.turn_anchors.len();
        if count == 0 {
            return;
        }
        let current = self.state.selected_turn.as_deref().and_then(|sel_id| {
            self.state
                .turn_anchors
                .iter()
                .position(|a| a.user_entry_id == sel_id)
        });
        let next = match current {
            None => {
                if delta < 0 {
                    count - 1
                } else {
                    0
                }
            }
            Some(i) => (i as isize + delta).clamp(0, count as isize - 1) as usize,
        };
        let anchor = &self.state.turn_anchors[next];
        self.state.selected_turn = Some(anchor.user_entry_id.clone());
        self.state.pending_scroll_to_selected = true;
    }

    pub(super) async fn edit_and_branch_selected_turn(&mut self) {
        if !self.state.require(|c| c.can_navigate, "Branch navigation") {
            return;
        }
        let (Some(entry_id), Some(chat)) = (
            self.state.selected_turn.as_deref(),
            self.state.chat.as_ref(),
        ) else {
            return;
        };
        let Some(entry) = chat.entries.iter().find(|e| e.id == entry_id) else {
            return;
        };
        let ChatEntryBody::User { parts, anchor, .. } = &entry.body else {
            return;
        };
        let parts = parts.clone();
        let anchor = anchor.clone();
        let sid = chat.session_id.clone();

        if self.state.is_running() {
            self.state
                .set_toast("Stop the active turn before branching.", true);
            return;
        }

        match self
            .backend
            .in_folder(&self.state.folder, async |c, folder| {
                c.chat_navigate(folder, sid, anchor).await
            })
            .await
        {
            Ok(()) => {
                self.composer.clear();
                self.composer.prepend_parts(&parts);
                self.composer.dismiss_popup();
                self.state.selected_turn = None;
                self.state.focus = Focus::Composer;
                self.state.scroll.scroll_to_bottom();
                self.state.set_toast(
                    "Branched at turn - edit your message and press Enter to resend",
                    false,
                );
            }
            Err(err) => self.state.set_toast(format!("Branch failed: {err}"), true),
        }
    }

    pub(super) async fn cycle_selected_turn_branch(&mut self, delta: isize) {
        if !self.state.require(|c| c.can_navigate, "Branch navigation") {
            return;
        }
        let (Some(entry_id), Some(chat)) = (
            self.state.selected_turn.as_deref(),
            self.state.chat.as_ref(),
        ) else {
            return;
        };
        let Some(entry) = chat.entries.iter().find(|e| e.id == entry_id) else {
            return;
        };
        let ChatEntryBody::User { siblings, .. } = &entry.body else {
            return;
        };
        if siblings.len() < 2 {
            return;
        }
        let cur = siblings.iter().position(|id| id == &entry.id).unwrap_or(0);
        let next = ((cur as isize + delta).rem_euclid(siblings.len() as isize)) as usize;
        let target_id = siblings[next].clone();
        let (sid, target) = (chat.session_id.clone(), target_id.clone());
        if self
            .backend
            .in_folder(&self.state.folder, async |c, folder| {
                c.chat_select_branch(folder, sid, target).await
            })
            .await
            .is_ok()
        {
            self.state.selected_turn = Some(target_id);
        }
    }

    pub(super) async fn revert_latest_memory_fact(&mut self) {
        let fact_id = self.state.undo_target();
        let Some(fid) = fact_id else {
            self.state
                .set_toast("No un-reverted memory fact to revert.", false);
            return;
        };
        match self
            .backend
            .call(async |c| c.memory_capture_revert(fid).await)
            .await
        {
            Ok(updated) => {
                self.state.update_capture(updated);
                self.state
                    .set_toast("Reverted captured memory fact.", false);
            }
            Err(err) => self.state.set_toast(format!("Revert failed: {err}"), true),
        }
    }
}
