//! Right inspector drawer input handling and panel-specific actions
//! (files/diffs, subagents, background jobs, memory, extensions).

use axome_protocol::{
    chat::{ChatFileChange, ChatJobKind},
    file_diff::GitStatus,
};
use crossterm::event::{KeyCode, KeyEvent};

use crate::panels::snapshot_diff;
use crate::state::{change_display_path, AppState, DrawerKind, DrawerTarget, Focus};

use super::App;

pub(super) fn edited_file<'a>(state: &'a AppState, key: &str) -> Option<&'a ChatFileChange> {
    state
        .changes
        .as_ref()?
        .session
        .iter()
        .find(|file| file.key == key)
}

impl App<'_> {
    pub(super) async fn handle_drawer_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.state.focus = Focus::Composer;
            }
            // Left / Right arrows (and h/l, [/]) ALWAYS navigate the top panel tabs!
            KeyCode::Left | KeyCode::Char('h') | KeyCode::Char('[') => {
                let prev = self.state.drawer.active.prev();
                self.open_drawer(prev).await;
            }
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(']') => {
                let next = self.state.drawer.active.next();
                self.open_drawer(next).await;
            }
            // Resize drawer wider (< / +) / narrower (> / -) / full-width expand (m)
            KeyCode::Char('<') | KeyCode::Char('+') => self.resize_drawer(6),
            KeyCode::Char('>') | KeyCode::Char('-') => self.resize_drawer(-6),
            KeyCode::Char('m') => {
                self.state.drawer.maximized = !self.state.drawer.maximized;
            }
            KeyCode::Tab | KeyCode::BackTab => {
                let backwards = key.code == KeyCode::BackTab;
                let drawer = &mut self.state.drawer;
                match drawer.active {
                    DrawerKind::Toolbox => {
                        drawer.toolbox_tab =
                            (drawer.toolbox_tab + if backwards { 5 } else { 1 }) % 6;
                        drawer.reset_selection();
                    }
                    DrawerKind::Changes => {
                        drawer.files_tab = (drawer.files_tab + if backwards { 2 } else { 1 }) % 3;
                        drawer.active_diff = None;
                        drawer.diff_scroll = 0;
                        drawer.reset_selection();
                    }
                    kind => {
                        let tab = if backwards { kind.prev() } else { kind.next() };
                        self.open_drawer(tab).await;
                    }
                }
            }
            KeyCode::Up | KeyCode::Char('k') => self.state.drawer.move_selection(-1),
            KeyCode::Down | KeyCode::Char('j') => self.state.drawer.move_selection(1),
            KeyCode::Backspace if self.state.drawer.in_detail() => match self.state.drawer.active {
                DrawerKind::Changes => {
                    self.state.drawer.active_diff = None;
                    self.state.drawer.diff_scroll = 0;
                }
                DrawerKind::Subagents => {
                    self.child_sub = None;
                    self.state.close_child();
                }
                _ => {}
            },
            KeyCode::Enter => {
                self.drawer_activate_selected().await;
            }
            KeyCode::Char('e') => match self.state.drawer.active {
                DrawerKind::Plan => self.open_plan_draft_in_editor().await,
                DrawerKind::Changes => self.open_selected_file_in_editor(),
                _ => {}
            },
            KeyCode::Char('g') if self.state.drawer.active == DrawerKind::Session => {
                if let Some(sid) = self.state.session_id().map(ToOwned::to_owned) {
                    let _ = self
                        .backend
                        .chat_regenerate_title(self.state.folder.clone(), sid)
                        .await;
                    self.state.set_toast("Regenerating title…", false);
                }
            }
            KeyCode::Char('c') if self.state.drawer.active == DrawerKind::Session => {
                self.run_compact().await;
            }
            KeyCode::Char('f') if self.state.drawer.active == DrawerKind::Session => {
                self.fork_latest_turn().await;
            }
            KeyCode::Char('x') => self.drawer_stop_selected().await,
            KeyCode::Char('b') if self.state.drawer.active == DrawerKind::Jobs => {
                self.background_active_bash().await;
            }
            KeyCode::Char('w') if self.state.drawer.active == DrawerKind::Jobs => {
                if let Some(sid) = self.state.session_id().map(ToOwned::to_owned) {
                    let _ = self
                        .backend
                        .chat_resume_wakes(self.state.folder.clone(), sid)
                        .await;
                }
            }
            KeyCode::Char('r') => match self.state.drawer.active {
                DrawerKind::Extensions => self.extension_action(false).await,
                DrawerKind::Subagents => self.resume_selected_child().await,
                _ => {}
            },
            KeyCode::Char('R') if self.state.drawer.active == DrawerKind::Extensions => {
                self.extension_action(true).await;
            }
            KeyCode::Char('u') if self.state.drawer.active == DrawerKind::Memory => {
                self.revert_latest_memory_fact().await;
            }
            KeyCode::Char('n') if self.state.drawer.active == DrawerKind::Notes => {
                self.overlay = Some(crate::overlays::Overlay::JotNote {
                    input: String::new(),
                });
            }
            KeyCode::Char('a') if self.state.drawer.active == DrawerKind::Notes => {
                if let Some(DrawerTarget::Note(id)) = self.state.drawer.selected().cloned() {
                    let archived = self
                        .state
                        .notes
                        .iter()
                        .find(|n| n.id == id)
                        .map(|n| !n.archived)
                        .unwrap_or(true);
                    match self
                        .backend
                        .notes_archive(self.state.folder.clone(), id, archived)
                        .await
                    {
                        Ok(_) => {
                            if let Ok(notes) =
                                self.backend.notes_list(self.state.folder.clone()).await
                            {
                                self.state.notes = notes;
                            }
                            self.state.set_toast(
                                if archived {
                                    "Archived note."
                                } else {
                                    "Restored note."
                                },
                                false,
                            );
                        }
                        Err(err) => {
                            self.state
                                .set_toast(format!("Note update failed: {err}"), true);
                        }
                    }
                }
            }
            KeyCode::Char('d') if self.state.drawer.active == DrawerKind::Notes => {
                if let Some(DrawerTarget::Note(id)) = self.state.drawer.selected().cloned() {
                    match self
                        .backend
                        .notes_delete(self.state.folder.clone(), id)
                        .await
                    {
                        Ok(_) => {
                            if let Ok(notes) =
                                self.backend.notes_list(self.state.folder.clone()).await
                            {
                                self.state.notes = notes;
                            }
                            self.state.set_toast("Deleted note.", false);
                        }
                        Err(err) => self.state.set_toast(format!("Delete failed: {err}"), true),
                    }
                }
            }
            _ => {}
        }
    }

    async fn drawer_activate_selected(&mut self) {
        if self.state.drawer.in_detail() {
            return;
        }
        match self.state.drawer.active {
            DrawerKind::Changes if self.state.drawer.files_tab == 0 => {
                let Some(DrawerTarget::Edited(key)) = self.state.drawer.selected() else {
                    return;
                };
                let Some(file) = edited_file(&self.state, key).cloned() else {
                    return;
                };
                self.open_change_diff(&file).await;
            }
            DrawerKind::Changes => self.open_selected_file_in_editor(),
            DrawerKind::Subagents => {
                let Some(cid) = self.selected_child_id().map(ToOwned::to_owned) else {
                    return;
                };
                match self
                    .backend
                    .chat_attach(self.state.folder.clone(), cid)
                    .await
                {
                    Ok((snapshot, sub)) => {
                        self.state.drawer.inspected_child_id = Some(snapshot.session_id.clone());
                        self.state.drawer.inspected_child_state = Some(*snapshot);
                        self.state.drawer.child_scroll = 0;
                        self.child_sub = Some(sub);
                    }
                    Err(err) => self
                        .state
                        .set_toast(format!("Attach child failed: {err}"), true),
                }
            }
            DrawerKind::Jobs => {
                let (Some(jid), Some(sid), Some(sub)) = (
                    self.selected_job_id(),
                    self.state.session_id(),
                    self.chat_sub.as_ref(),
                ) else {
                    return;
                };
                match self
                    .backend
                    .chat_watch_job(
                        self.state.folder.clone(),
                        sid.to_owned(),
                        sub.attach_id.clone(),
                        Some(jid.to_owned()),
                    )
                    .await
                {
                    Ok(out) => {
                        self.state.drawer.active_job_id = Some(jid.to_owned());
                        self.state.drawer.active_job_output = out;
                    }
                    Err(err) => self
                        .state
                        .set_toast(format!("Watch job failed: {err}"), true),
                }
            }
            DrawerKind::Notes => {
                if let Some(DrawerTarget::Note(id)) = self.state.drawer.selected().cloned() {
                    let wrap = self.composer_wrap_width();
                    self.composer.insert_note_ref(&id, wrap);
                    self.state.focus = Focus::Composer;
                    self.state
                        .set_toast(format!("Added note://{id} to prompt."), false);
                }
            }
            _ => {}
        }
    }

    pub(super) async fn open_change_diff(&mut self, file: &ChatFileChange) {
        let display =
            change_display_path(file, &self.state.folder, self.state.session_id()).to_owned();
        if !self.state.drawer.open || self.state.drawer.active != DrawerKind::Changes {
            self.open_drawer(DrawerKind::Changes).await;
        }
        self.state.drawer.files_tab = 0;
        let uncaptured = (file.status != GitStatus::Added && file.before.is_none())
            || (file.status != GitStatus::Deleted && file.after.is_none());
        if file.omitted || uncaptured {
            self.state.drawer.active_diff = None;
            self.state.drawer.diff_scroll = 0;
            let reason = if file.omitted {
                ">4 MiB"
            } else {
                "no saved diff"
            };
            self.state
                .set_toast(format!("{display}: {reason} (press e to open)"), false);
            return;
        }
        match self
            .backend
            .chat_change_diff(
                self.state.folder.clone(),
                file.before.clone(),
                file.after.clone(),
            )
            .await
        {
            Ok(diff) => {
                self.state.drawer.active_diff = Some(snapshot_diff(display, &diff));
                self.state.drawer.diff_scroll = 0;
                self.state.focus = Focus::Drawer;
            }
            Err(err) => self.state.set_toast(format!("Diff failed: {err}"), true),
        }
    }

    fn selected_job_id(&self) -> Option<&str> {
        let DrawerTarget::Job(id) = self.state.drawer.selected()? else {
            return None;
        };
        self.state
            .chat
            .as_ref()?
            .live
            .jobs
            .iter()
            .find(|job| job.id == *id && !matches!(job.kind, ChatJobKind::Child { .. }))
            .map(|job| job.id.as_str())
    }

    fn selected_child_id(&self) -> Option<&str> {
        if self.state.drawer.in_detail() {
            return self
                .state
                .drawer
                .inspected_child_state
                .as_ref()
                .map(|child| child.session_id.as_str());
        }
        let DrawerTarget::Child(id) = self.state.drawer.selected()? else {
            return None;
        };
        self.state
            .chat
            .as_ref()?
            .live
            .jobs
            .iter()
            .find_map(|job| match &job.kind {
                ChatJobKind::Child { session_id, .. } if session_id == id => {
                    Some(session_id.as_str())
                }
                _ => None,
            })
    }

    async fn drawer_stop_selected(&mut self) {
        match self.state.drawer.active {
            DrawerKind::Jobs => {
                if let (Some(jid), Some(sid)) = (self.selected_job_id(), self.state.session_id()) {
                    let _ = self
                        .backend
                        .chat_kill_job(self.state.folder.clone(), sid.to_owned(), jid.to_owned())
                        .await;
                }
            }
            DrawerKind::Subagents => {
                if let Some(cid) = self.selected_child_id() {
                    let _ = self
                        .backend
                        .chat_abort(self.state.folder.clone(), cid.to_owned())
                        .await;
                }
            }
            _ => {}
        }
    }

    async fn resume_selected_child(&mut self) {
        let Some(cid) = self.selected_child_id().map(ToOwned::to_owned) else {
            return;
        };
        if let Err(err) = self
            .backend
            .chat_resume(self.state.folder.clone(), cid)
            .await
        {
            self.state
                .set_toast(format!("Resume child failed: {err}"), true);
        }
    }

    async fn background_active_bash(&mut self) {
        let Some(sid) = self.state.session_id().map(ToOwned::to_owned) else {
            return;
        };
        let call_id = self.state.chat.as_ref().and_then(|c| {
            c.live
                .tools
                .iter()
                .find(|t| t.name == "bash")
                .map(|t| t.call_id.clone())
        });
        if let Some(cid) = call_id {
            let _ = self
                .backend
                .chat_background(self.state.folder.clone(), sid, cid)
                .await;
        }
    }

    async fn extension_action(&mut self, reload: bool) {
        let Some(DrawerTarget::Extension { folder, id }) = self.state.drawer.selected() else {
            return;
        };
        let Some(exts) = self.state.extensions.as_ref() else {
            return;
        };
        let items = match folder {
            None => &exts.host,
            Some(folder) => {
                let Some(project) = exts.project.as_ref().filter(|p| p.folder == *folder) else {
                    return;
                };
                &project.items
            }
        };
        if !items.iter().any(|ext| ext.id == *id) {
            return;
        }
        let res = if reload {
            self.backend
                .axo_extension_reload(id.clone(), folder.clone())
                .await
        } else {
            self.backend
                .axo_extension_retry(id.clone(), folder.clone())
                .await
        };
        match res {
            Ok(()) => {
                let action = if reload { "reloaded" } else { "retried" };
                let message = format!("Extension '{id}' {action}");
                self.state.set_toast(message, false);
            }
            Err(err) => self
                .state
                .set_toast(format!("Extension action failed: {err}"), true),
        }
    }
}
