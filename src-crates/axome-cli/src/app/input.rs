//! Terminal event dispatch, mouse hit-testing, and keyboard focus routers
//! (global shortcuts, composer, transcript navigation, ask & review cards).

use std::time::Duration;

use crate::editor::TextEditAction;
use axome_protocol::chat::{plan_work_parts, ChatAskBlock};
use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};

use crate::composer::{edit_line_input, PopupEnter};
use crate::overlays::Overlay;
use crate::state::{
    AskDraft, DrawerKind, Focus, HeaderAction, PlanAccept, ReviewAction, ReviewField,
    TranscriptAction,
};

use super::App;

impl App<'_> {
    pub(super) async fn handle_terminal_event(&mut self, ev: Event) {
        match ev {
            Event::Resize(_, _) => {
                self.images.refresh_cell_size();
                self.term.invalidate();
            }
            Event::Paste(data) => {
                if self.overlay.is_none() && self.state.focus == Focus::Composer {
                    if let Some(img_path) = super::clipboard::extract_dropped_image_path(&data) {
                        let shown = img_path
                            .strip_prefix(&self.state.folder)
                            .unwrap_or(&img_path)
                            .to_string_lossy()
                            .into_owned();
                        self.composer.insert_paste(&format!("@{shown} "));
                        let name = img_path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or(&shown);
                        self.state
                            .set_toast(format!("Attached image: {name}"), false);
                    } else {
                        self.composer.insert_paste(&data);
                    }
                    self.refresh_composer_popup();
                } else if let Some(Overlay::JotNote { input }) = self.overlay.as_mut() {
                    input.push_str(data.trim());
                } else if let Some(Overlay::Providers(sheet)) = self.overlay.as_mut() {
                    sheet.paste(&data);
                } else if let Some(Overlay::Settings(modal)) = self.overlay.as_mut() {
                    if let Some(edit) = modal.edit_prompt.as_mut() {
                        edit.value.push_str(data.trim());
                    }
                }
            }
            Event::Mouse(mouse) => {
                self.handle_mouse(mouse).await;
            }
            Event::Key(key) if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) => {
                self.handle_key(key).await;
            }
            _ => {}
        }
    }

    async fn handle_mouse(&mut self, mouse: MouseEvent) {
        if self.overlay.is_some() {
            return;
        }
        let col = usize::from(mouse.column);
        let row = usize::from(mouse.row);
        let (term_w, _) = self.term.size();
        let total_w = usize::from(term_w.max(30));

        // Handle active mouse drag resizing of the right drawer seam.
        if self.state.drawer.dragging_divider {
            match mouse.kind {
                MouseEventKind::Drag(MouseButton::Left) => {
                    let new_drawer_w = total_w.saturating_sub(col);
                    let pct = ((new_drawer_w * 100) / total_w).clamp(22, 75) as u16;
                    self.state.drawer.width_pct = pct;
                    self.state.drawer.maximized = false;
                    return;
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    self.state.drawer.dragging_divider = false;
                    return;
                }
                _ => {}
            }
        }

        let step = if mouse.modifiers.contains(KeyModifiers::ALT) {
            15isize
        } else {
            3isize
        };
        let in_drawer = self.state.drawer.open
            && col >= self.transcript_width
            && row >= self.transcript_top_row
            && row < self.transcript_top_row + self.transcript_height;

        match mouse.kind {
            MouseEventKind::ScrollUp => {
                if in_drawer {
                    self.state.drawer.scroll_by(-step);
                } else {
                    self.state.scroll.scroll_by(-step);
                }
            }
            MouseEventKind::ScrollDown => {
                if in_drawer {
                    self.state.drawer.scroll_by(step);
                } else {
                    self.state.scroll.scroll_by(step);
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let (_, term_h) = self.term.size();
                let last_row = usize::from(term_h.saturating_sub(1));

                // 1. Top header bar clicks.
                if row == 0 {
                    if let Some(&(_, _, action)) = self
                        .state
                        .header_hitboxes
                        .iter()
                        .find(|(s, e, _)| col >= *s && col < *e)
                    {
                        self.dispatch_header_action(action).await;
                    }
                    return;
                }

                // 1b. Bottom status footer clicks (model/roles, providers/usage, palette).
                if row == last_row {
                    if let Some(&(_, _, action)) = self
                        .state
                        .footer_hitboxes
                        .iter()
                        .find(|(s, e, _)| col >= *s && col < *e)
                    {
                        self.dispatch_header_action(action).await;
                    }
                    return;
                }

                // 2. Grab vertical drawer divider seam for drag-resize (2-column tolerance).
                if self.state.drawer.open
                    && !self.state.drawer.maximized
                    && self.transcript_width > 0
                    && row >= self.transcript_top_row
                    && row < self.transcript_top_row + self.transcript_height
                    && col.abs_diff(self.transcript_width) <= 1
                {
                    self.state.drawer.dragging_divider = true;
                    return;
                }

                // 3. Click inside composer focuses composer.
                if row >= self.composer_start_row
                    && row < self.composer_start_row + self.composer_height
                {
                    self.state.focus = Focus::Composer;
                    return;
                }

                // 4. Click inside drawer: tab bar switches tabs; body focuses & selects row.
                if in_drawer {
                    if row == self.transcript_top_row {
                        if let Some(&(_, _, kind)) = self
                            .state
                            .drawer
                            .tab_hitboxes
                            .iter()
                            .find(|(s, e, _)| col >= *s && col < *e)
                        {
                            self.open_drawer(kind).await;
                        }
                    } else if row >= self.transcript_top_row + 2 {
                        let rel = row - (self.transcript_top_row + 2);
                        if self.state.drawer.select_body_row(rel) {
                            self.state.focus = Focus::Drawer;
                        }
                    }
                    return;
                }

                // 5. Click inside transcript hits clickable targets (turns, calls, diffs, cards).
                if !in_drawer
                    && row >= self.transcript_top_row
                    && row < self.transcript_top_row + self.transcript_height
                {
                    let doc_line = self.state.scroll.offset + (row - self.transcript_top_row);
                    if let Some(target) = self
                        .state
                        .click_targets
                        .iter()
                        .find(|t| doc_line >= t.line_start && doc_line < t.line_end)
                        .cloned()
                    {
                        self.dispatch_transcript_action(target.action).await;
                    }
                }
            }
            _ => {}
        }
    }

    async fn dispatch_header_action(&mut self, action: HeaderAction) {
        match action {
            HeaderAction::Sessions => self.open_sessions_overlay(),
            HeaderAction::Models => self.open_models_overlay(1),
            HeaderAction::Personas => self.open_models_overlay(2),
            HeaderAction::Tiers => self.open_models_overlay(3),
            HeaderAction::CycleEffort => self.cycle_effort().await,
            HeaderAction::ActiveMode => {
                let is_plan = self
                    .state
                    .chat
                    .as_ref()
                    .and_then(|c| c.live.selected.mode.as_deref())
                    == Some("plan");
                if is_plan {
                    self.open_drawer(DrawerKind::Plan).await;
                } else {
                    self.state.drawer.toolbox_tab = 3; // Modes
                    self.open_drawer(DrawerKind::Toolbox).await;
                }
            }
            HeaderAction::SessionDrawer => self.open_drawer(DrawerKind::Session).await,
            HeaderAction::Providers => self.open_providers_overlay().await,
            HeaderAction::Nix => self.open_nix_overlay().await,
            HeaderAction::ScrollBottom => self.state.scroll.scroll_to_bottom(),
            HeaderAction::FocusComposer => {
                self.state.selected_turn = None;
                self.state.focus = Focus::Composer;
            }
            HeaderAction::Palette => {
                self.overlay = Some(Overlay::Palette {
                    query: String::new(),
                    selected: 0,
                });
            }
            HeaderAction::ToggleDrawer => {
                self.toggle_drawer().await;
            }
        }
    }

    async fn dispatch_transcript_action(&mut self, action: TranscriptAction) {
        match action {
            TranscriptAction::ToggleTurn(idx) => {
                if !self.state.toggled_turns.remove(&idx) {
                    self.state.toggled_turns.insert(idx);
                }
            }
            TranscriptAction::ToggleStep(turn_idx, step_idx) => {
                let key = (turn_idx, step_idx);
                if !self.state.toggled_steps.remove(&key) {
                    self.state.toggled_steps.insert(key);
                }
            }
            TranscriptAction::ToggleShell(idx) => {
                if let Some(run) = self.state.shell_runs.get_mut(idx) {
                    run.collapsed = !run.collapsed;
                }
            }
            TranscriptAction::CopyText { label, text } => {
                self.copy_text(&label, &text);
            }
            TranscriptAction::ToggleCall(call_id) => {
                if !self.state.toggled_calls.remove(&call_id) {
                    self.state.toggled_calls.insert(call_id.clone());
                    if !self.state.nested_calls.contains_key(&call_id) {
                        if let Some(sid) = self.state.session_id().map(ToOwned::to_owned) {
                            if let Ok(nested) = self
                                .backend
                                .in_folder(&self.state.folder, {
                                    let call_id = call_id.clone();
                                    async |c, folder| {
                                        c.chat_nested_calls(folder, sid, call_id).await
                                    }
                                })
                                .await
                            {
                                if !nested.is_empty() {
                                    self.state.nested_calls.insert(call_id, nested);
                                }
                            }
                        }
                    }
                }
            }
            TranscriptAction::ToggleChanges(group_id) => {
                if !self.state.toggled_changes.remove(&group_id) {
                    self.state.toggled_changes.insert(group_id);
                }
            }
            TranscriptAction::OpenChangeDiff { group_id, key } => {
                let file = self.state.changes.as_ref().and_then(|changes| {
                    changes
                        .groups
                        .get(&group_id)
                        .and_then(|files| files.iter().find(|f| f.key == key))
                        .or_else(|| changes.session.iter().find(|f| f.key == key))
                        .cloned()
                });
                if let Some(file) = file {
                    self.open_change_diff(&file).await;
                } else {
                    self.open_drawer(DrawerKind::Changes).await;
                }
            }
            TranscriptAction::OpenChangesDrawer => self.open_drawer(DrawerKind::Changes).await,
            TranscriptAction::OpenPlanDrawer => self.open_drawer(DrawerKind::Plan).await,
            TranscriptAction::OpenToolboxDrawer => self.open_drawer(DrawerKind::Toolbox).await,
            TranscriptAction::OpenSessions => self.open_sessions_overlay(),
            TranscriptAction::OpenModels => self.open_models_overlay(1),
            TranscriptAction::ResumeSession(id) => {
                if let Err(err) = self.attach_session(id).await {
                    self.state.set_toast(format!("Resume failed: {err}"), true);
                }
            }
            TranscriptAction::FocusAsk => {
                if self.state.ask_draft.is_some() {
                    self.state.focus = Focus::AskCard;
                }
            }
            TranscriptAction::FocusReview => {
                if self.state.review_draft.is_some() {
                    self.state.focus = Focus::ReviewCard;
                }
            }
            TranscriptAction::FocusArtifact => {
                if self.state.artifact_draft.is_some() {
                    self.state.focus = Focus::ArtifactCard;
                }
            }
        }
    }

    async fn handle_key(&mut self, key: KeyEvent) {
        if self.overlay.is_some() {
            self.handle_overlay_key(key).await;
            return;
        }

        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match (ctrl, alt, key.code) {
            (true, false, KeyCode::Char('q')) => {
                self.should_quit = true;
                return;
            }
            (true, false, KeyCode::Char('c')) => {
                if self.state.is_running() {
                    self.abort_active_run().await;
                } else {
                    self.should_quit = true;
                }
                return;
            }
            (true, false, KeyCode::Char('t')) => {
                self.open_tree_overlay().await;
                return;
            }
            (false, true, KeyCode::Char(',')) => {
                self.open_settings_overlay().await;
                return;
            }
            (true, false, KeyCode::Char('s')) => {
                self.open_sessions_overlay();
                return;
            }
            (true, false, KeyCode::Char('n')) => {
                self.start_new_session().await;
                return;
            }
            (true, false, KeyCode::Char('m')) => {
                self.open_models_overlay(0);
                return;
            }
            (true, false, KeyCode::Char('l')) => {
                self.open_providers_overlay().await;
                return;
            }
            (true, false, KeyCode::Char('p')) => {
                self.overlay = Some(Overlay::Palette {
                    query: String::new(),
                    selected: 0,
                });
                return;
            }
            (true, false, KeyCode::Char('d')) => {
                self.toggle_drawer().await;
                return;
            }
            (true, false, KeyCode::Char('e')) if self.state.focus != Focus::Composer => {
                self.open_drawer(DrawerKind::Extensions).await;
                return;
            }
            (false, false, KeyCode::F(1)) => {
                self.overlay = Some(Overlay::Help);
                return;
            }
            (false, false, KeyCode::F(6)) => {
                self.cycle_focus();
                return;
            }
            (false, true, KeyCode::Char('[')) if self.state.drawer.open => {
                self.resize_drawer(5);
                return;
            }
            (false, true, KeyCode::Char(']')) if self.state.drawer.open => {
                self.resize_drawer(-5);
                return;
            }
            (false, true, KeyCode::Char('o')) => {
                self.cycle_fold();
                self.state
                    .set_toast(format!("Folds: {}", self.state.fold_level.label()), false);
                return;
            }
            (false, true, KeyCode::Char('t')) => {
                self.cycle_effort().await;
                return;
            }
            (false, true, KeyCode::Char('a')) => {
                if self.state.ask_draft.is_some() {
                    self.state.focus = Focus::AskCard;
                    self.state.scroll.scroll_to_bottom();
                }
                return;
            }
            (false, true, KeyCode::Char('r')) => {
                if self.state.review_draft.is_some() {
                    self.state.focus = Focus::ReviewCard;
                    self.state.scroll.scroll_to_bottom();
                }
                return;
            }
            (false, true, KeyCode::Char('p')) => {
                if self.state.artifact_draft.is_some() {
                    self.state.focus = Focus::ArtifactCard;
                    self.state.scroll.scroll_to_bottom();
                }
                return;
            }
            (false, true, KeyCode::Char('d'))
                if self.state.ask_draft.is_some() || self.state.artifact_draft.is_some() =>
            {
                let decline_artifact = self.state.artifact_draft.is_some()
                    && (self.state.focus == Focus::ArtifactCard || self.state.ask_draft.is_none());
                if decline_artifact {
                    self.decline_artifact_approval().await;
                } else if let Some(call_id) =
                    self.state.ask_draft.as_ref().map(|d| d.call_id.clone())
                {
                    if let Some(sid) = self.state.session_id().map(ToOwned::to_owned) {
                        let _ = self
                            .backend
                            .in_folder(&self.state.folder, async |c, folder| {
                                c.chat_dismiss(folder, sid, call_id).await
                            })
                            .await;
                        self.state.focus = Focus::Composer;
                    }
                }
                return;
            }
            (false, true, KeyCode::Char('l')) => {
                if !self.state.drawer.open {
                    self.open_drawer(self.state.drawer.active).await;
                } else {
                    self.state.focus = if self.state.focus == Focus::Drawer {
                        Focus::Composer
                    } else {
                        Focus::Drawer
                    };
                }
                return;
            }
            (false, true, KeyCode::Char('c')) => {
                self.copy_last_reply();
                return;
            }
            (false, true, KeyCode::Char('v')) => {
                self.paste_clipboard_image().await;
                return;
            }
            (false, true, KeyCode::Char('g')) => {
                self.edit_draft_in_external_editor();
                return;
            }
            (false, true, KeyCode::Char('w')) => {
                if let Some(sid) = self.state.session_id().map(ToOwned::to_owned) {
                    if let Err(err) = self
                        .backend
                        .in_folder(&self.state.folder, async |c, folder| {
                            c.chat_resume_wakes(folder, sid).await
                        })
                        .await
                    {
                        self.state
                            .set_toast(format!("Resume wakes failed: {err}"), true);
                    }
                }
                return;
            }
            (false, true, KeyCode::Char('e')) => {
                self.withdraw_first_queued(true).await;
                return;
            }
            (false, true, KeyCode::Char('x')) => {
                self.withdraw_first_queued(false).await;
                return;
            }
            (false, true, KeyCode::Up) => {
                self.state.focus = Focus::Transcript;
                self.step_selected_turn(-1);
                return;
            }
            (false, false, KeyCode::PageUp) => {
                let page = self.transcript_height.saturating_sub(2).max(4) as isize;
                self.state.scroll.scroll_by(-page);
                return;
            }
            (false, false, KeyCode::PageDown) => {
                let page = self.transcript_height.saturating_sub(2).max(4) as isize;
                self.state.scroll.scroll_by(page);
                return;
            }
            _ => {}
        }

        match self.state.focus {
            Focus::Composer => self.handle_composer_key(key).await,
            Focus::Transcript => self.handle_transcript_key(key).await,
            Focus::AskCard => self.handle_ask_key(key).await,
            Focus::ReviewCard => self.handle_review_key(key).await,
            Focus::ArtifactCard => self.handle_artifact_key(key).await,
            Focus::Drawer => self.handle_drawer_key(key).await,
        }
    }

    fn cycle_focus(&mut self) {
        self.state.focus = match self.state.focus {
            Focus::Composer => Focus::Transcript,
            Focus::Transcript => {
                if self.state.drawer.open {
                    Focus::Drawer
                } else {
                    Focus::Composer
                }
            }
            Focus::Drawer | Focus::AskCard | Focus::ReviewCard | Focus::ArtifactCard => {
                Focus::Composer
            }
        };
    }

    pub(super) fn resize_drawer(&mut self, delta_pct: i16) {
        self.state.drawer.maximized = false;
        let next = (self.state.drawer.width_pct as i16 + delta_pct).clamp(22, 75) as u16;
        self.state.drawer.width_pct = next;
    }

    pub(super) fn composer_wrap_width(&self) -> usize {
        let (w, _) = self.term.size();
        usize::from(w.max(24)).saturating_sub(4).max(16)
    }

    async fn handle_composer_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let wrap = self.composer_wrap_width();

        if self.composer.popup.is_some() {
            let has_items = self.composer.popup_has_selectable_items();
            match key.code {
                KeyCode::Up if has_items => {
                    self.composer.popup_move(-1);
                    return;
                }
                KeyCode::Down if has_items => {
                    self.composer.popup_move(1);
                    return;
                }
                KeyCode::Tab if has_items => {
                    self.composer.accept_popup();
                    self.refresh_composer_popup();
                    return;
                }
                KeyCode::Enter if !ctrl && !shift && !alt => {
                    match self.composer.popup_enter_action() {
                        PopupEnter::Accept => {
                            self.composer.accept_popup();
                            self.refresh_composer_popup();
                            return;
                        }
                        PopupEnter::AcceptAndSubmit => {
                            self.composer.accept_popup();
                            self.submit_composer(false).await;
                            return;
                        }
                        PopupEnter::Submit => {
                            self.composer.dismiss_popup();
                            self.submit_composer(false).await;
                            return;
                        }
                    }
                }
                KeyCode::Esc => {
                    self.composer.dismiss_popup();
                    self.state.last_esc_at = None;
                    return;
                }
                _ => {}
            }
        }

        // Clear double-Esc timer on any non-Esc key.
        if key.code != KeyCode::Esc {
            self.state.last_esc_at = None;
        }

        let action = match (ctrl, alt, shift, key.code) {
            (false, false, false, KeyCode::Esc) => {
                if self.abort_local_shell() {
                    self.state.last_esc_at = None;
                } else if self.state.is_running() {
                    self.state.last_esc_at = None;
                    self.abort_active_run().await;
                } else if !self.composer.is_empty() {
                    self.composer.clear();
                    self.state.last_esc_at = None;
                } else {
                    let now = std::time::Instant::now();
                    let double_esc = self
                        .state
                        .last_esc_at
                        .is_some_and(|prev| now.duration_since(prev) <= Duration::from_millis(450));
                    if double_esc {
                        self.state.last_esc_at = None;
                        self.open_tree_overlay().await;
                    } else {
                        self.state.last_esc_at = Some(now);
                    }
                }
                return;
            }
            (false, false, true, KeyCode::Enter) | (true, false, false, KeyCode::Char('j')) => {
                TextEditAction::Newline
            }
            (false, true, false, KeyCode::Enter) => {
                if self.composer.is_empty()
                    && self
                        .state
                        .chat
                        .as_ref()
                        .is_some_and(|c| !c.live.queue.is_empty())
                {
                    if let Some(sid) = self.state.session_id().map(ToOwned::to_owned) {
                        let _ = self
                            .backend
                            .in_folder(&self.state.folder, async |c, folder| {
                                c.chat_send_now(folder, sid).await
                            })
                            .await;
                    }
                } else {
                    self.submit_composer(true).await;
                }
                return;
            }
            (false, false, false, KeyCode::Enter) => {
                self.submit_composer(false).await;
                return;
            }
            (false, false, false, KeyCode::Tab) => {
                if !self.composer.accept_ghost() {
                    self.refresh_composer_popup();
                }
                return;
            }
            // Full word & line navigation
            (true, false, _, KeyCode::Left)
            | (false, true, _, KeyCode::Left)
            | (false, true, false, KeyCode::Char('b')) => TextEditAction::WordLeft,
            (true, false, _, KeyCode::Right)
            | (false, true, _, KeyCode::Right)
            | (false, true, false, KeyCode::Char('f')) => TextEditAction::WordRight,
            (true, false, false, KeyCode::Home) => {
                self.composer.editor.set_cursor(0);
                return;
            }
            (true, false, false, KeyCode::End) => {
                self.composer.editor.move_to_end();
                return;
            }
            (false, false, false, KeyCode::Right) => {
                if self.composer.editor.cursor() == self.composer.text().len()
                    && self.composer.ghost.is_some()
                {
                    self.composer.accept_ghost();
                    return;
                }
                TextEditAction::Right
            }
            (false, false, false, KeyCode::Left) => TextEditAction::Left,
            (false, false, false, KeyCode::Up) => {
                if self.composer.editor.cursor() == 0 {
                    if self.composer.is_empty() && !self.state.turn_anchors.is_empty() {
                        self.state.focus = Focus::Transcript;
                        self.step_selected_turn(-1);
                    } else {
                        self.composer.history_prev();
                    }
                    return;
                }
                TextEditAction::Up
            }
            (false, false, false, KeyCode::Down) => {
                if self.composer.history_cursor.is_some() {
                    self.composer.history_next();
                    return;
                }
                TextEditAction::Down
            }
            (false, false, false, KeyCode::Home) | (true, false, false, KeyCode::Char('a')) => {
                TextEditAction::Home
            }
            (false, false, false, KeyCode::End) | (true, false, false, KeyCode::Char('e')) => {
                TextEditAction::End
            }
            // Word & line deletion (Ctrl+Backspace, Ctrl+H, Alt+Backspace, Ctrl+W, Ctrl+Delete, Alt+Delete, Alt+D)
            (true, false, _, KeyCode::Backspace)
            | (false, true, _, KeyCode::Backspace)
            | (true, false, false, KeyCode::Char('w'))
            | (true, false, false, KeyCode::Char('h')) => TextEditAction::DeleteWordBackward,
            (true, false, _, KeyCode::Delete)
            | (false, true, _, KeyCode::Delete)
            | (false, true, false, KeyCode::Char('d')) => TextEditAction::DeleteWordForward,
            (false, false, false, KeyCode::Backspace) => TextEditAction::Backspace,
            (false, false, false, KeyCode::Delete) => TextEditAction::Delete,
            (true, false, false, KeyCode::Char('u')) => TextEditAction::DeleteToLineStart,
            (true, false, false, KeyCode::Char('k')) => TextEditAction::DeleteToLineEnd,
            (true, false, false, KeyCode::Char('z')) => TextEditAction::Undo,
            (true, false, true, KeyCode::Char('Z'))
            | (true, false, true, KeyCode::Char('z'))
            | (true, false, false, KeyCode::Char('y')) => TextEditAction::Redo,
            (false, false, _, KeyCode::Char(c)) => TextEditAction::Char(c),
            _ => return,
        };
        // Refresh after every editing chord, even no-op deletes, so popups
        // track the cursor token; pure motion leaves them as they are.
        let edits = action.edits_text();
        self.composer.editor.apply(action, wrap);
        if edits {
            self.refresh_composer_popup();
        }
    }

    async fn handle_transcript_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.state.selected_turn = None;
                self.state.focus = Focus::Composer;
            }
            KeyCode::Up | KeyCode::Char('k') => self.step_selected_turn(-1),
            KeyCode::Down | KeyCode::Char('j') => self.step_selected_turn(1),
            KeyCode::Home | KeyCode::Char('g') => self.state.scroll.scroll_to_top(),
            KeyCode::End | KeyCode::Char('G') => self.state.scroll.scroll_to_bottom(),
            KeyCode::Char(' ') => {
                if let Some(sel_id) = self.state.selected_turn.as_deref() {
                    if let Some(anchor) = self
                        .state
                        .turn_anchors
                        .iter()
                        .find(|a| a.user_entry_id == sel_id)
                    {
                        let idx = anchor.turn_idx;
                        if !self.state.toggled_turns.remove(&idx) {
                            self.state.toggled_turns.insert(idx);
                        }
                    }
                }
            }
            KeyCode::Enter | KeyCode::Char('e') | KeyCode::Char('b') => {
                self.edit_and_branch_selected_turn().await;
            }
            KeyCode::Char('y') => self.copy_selected_turn(),
            KeyCode::Char('f') => {
                if let Some(sel_id) = self.state.selected_turn.as_deref() {
                    if let Some(anchor) = self
                        .state
                        .turn_anchors
                        .iter()
                        .find(|a| a.user_entry_id == sel_id)
                    {
                        let group_id = crate::transcript::turn_group_id(anchor.turn_idx);
                        let has_group = self.state.changes.as_ref().is_some_and(|c| {
                            c.groups.get(&group_id).is_some_and(|f| !f.is_empty())
                        });
                        if has_group && !self.state.toggled_changes.remove(&group_id) {
                            self.state.toggled_changes.insert(group_id);
                        }
                    }
                }
            }
            KeyCode::Char('d') => self.open_drawer(DrawerKind::Changes).await,
            KeyCode::Char('t') => self.open_tree_overlay().await,
            KeyCode::Char('[') => self.cycle_selected_turn_branch(-1).await,
            KeyCode::Char(']') => self.cycle_selected_turn_branch(1).await,
            _ => {}
        }
    }

    async fn handle_ask_key(&mut self, key: KeyEvent) {
        let Some(questions) = self
            .state
            .chat
            .as_ref()
            .and_then(|c| c.live.questions.first())
            .cloned()
        else {
            self.state.focus = Focus::Composer;
            return;
        };
        let q_blocks = AskDraft::question_blocks(&questions);
        let q_count = q_blocks.len();

        let alt = key.modifiers.contains(KeyModifiers::ALT);
        if alt && key.code == KeyCode::Enter {
            self.submit_ask_answers(&questions).await;
            return;
        }
        if key.code == KeyCode::Esc {
            self.state.focus = Focus::Composer;
            return;
        }

        let Some(draft) = self.state.ask_draft.as_mut() else {
            return;
        };

        if draft.active_question >= q_count {
            match key.code {
                KeyCode::Enter | KeyCode::Char(' ') => {
                    self.submit_ask_answers(&questions).await;
                }
                KeyCode::Up => {
                    draft.active_question = q_count.saturating_sub(1);
                    draft.option_cursor = 0;
                }
                _ => {}
            }
            return;
        }

        let active_block = q_blocks[draft.active_question];
        match active_block {
            ChatAskBlock::Choice {
                id, options, multi, ..
            } => match key.code {
                KeyCode::Up => {
                    if draft.option_cursor > 0 {
                        draft.option_cursor -= 1;
                    } else if draft.active_question > 0 {
                        draft.active_question -= 1;
                        draft.option_cursor = 0;
                    }
                }
                KeyCode::Down => {
                    if draft.option_cursor + 1 < options.len() {
                        draft.option_cursor += 1;
                    } else {
                        draft.active_question = (draft.active_question + 1).min(q_count);
                        draft.option_cursor = 0;
                    }
                }
                KeyCode::Char(' ') => {
                    if let Some(opt) = options.get(draft.option_cursor) {
                        let ans = draft.answers.entry(id.clone()).or_default();
                        if *multi {
                            if let Some(pos) = ans.selected.iter().position(|v| v == &opt.value) {
                                ans.selected.remove(pos);
                            } else {
                                ans.selected.push(opt.value.clone());
                            }
                        } else {
                            ans.selected = vec![opt.value.clone()];
                        }
                    }
                }
                KeyCode::Enter => {
                    if let Some(opt) = options.get(draft.option_cursor) {
                        let ans = draft.answers.entry(id.clone()).or_default();
                        if !*multi || ans.selected.is_empty() {
                            ans.selected = vec![opt.value.clone()];
                        }
                        ans.answered = true;
                    }
                    draft.active_question = (draft.active_question + 1).min(q_count);
                    draft.option_cursor = 0;
                }
                _ => {}
            },
            ChatAskBlock::Text { id, .. } | ChatAskBlock::Number { id, .. } => match key.code {
                KeyCode::Enter => {
                    draft.answers.entry(id.clone()).or_default().answered = true;
                    draft.active_question = (draft.active_question + 1).min(q_count);
                    draft.option_cursor = 0;
                }
                KeyCode::Up => {
                    draft.active_question = draft.active_question.saturating_sub(1);
                }
                KeyCode::Down => {
                    draft.active_question = (draft.active_question + 1).min(q_count);
                }
                _ => {
                    let entry = draft.answers.entry(id.clone()).or_default();
                    edit_line_input(&mut entry.text, key);
                }
            },
            ChatAskBlock::Markdown { .. } => {}
        }
    }

    async fn submit_ask_answers(&mut self, questions: &axome_protocol::chat::ChatQuestions) {
        let Some(draft) = self.state.ask_draft.as_ref() else {
            return;
        };
        let Some(sid) = self.state.session_id().map(ToOwned::to_owned) else {
            return;
        };
        let answers = draft.build_answers(questions);
        let call_id = questions.call_id.clone();
        if let Err(err) = self
            .backend
            .in_folder(&self.state.folder, async |c, folder| {
                c.chat_answer(folder, sid, call_id, answers).await
            })
            .await
        {
            self.state.set_toast(format!("Answer failed: {err}"), true);
        } else {
            self.state.focus = Focus::Composer;
        }
    }

    async fn handle_review_key(&mut self, key: KeyEvent) {
        let Some(draft) = self.state.review_draft.as_mut() else {
            self.state.focus = Focus::Composer;
            return;
        };
        if let Some(field) = draft.editing_field {
            match key.code {
                KeyCode::Esc | KeyCode::Enter => {
                    draft.editing_field = None;
                }
                _ => match field {
                    ReviewField::SaveAs => {
                        edit_line_input(&mut draft.save_as, key);
                    }
                    ReviewField::Feedback => {
                        edit_line_input(&mut draft.feedback, key);
                    }
                },
            }
            return;
        }

        match key.code {
            KeyCode::Esc => self.state.focus = Focus::Composer,
            KeyCode::Left => draft.cycle(-1),
            KeyCode::Right => draft.cycle(1),
            KeyCode::Char('s') if draft.is_plan => {
                draft.editing_field = Some(ReviewField::SaveAs);
            }
            KeyCode::Char('y') => self.copy_selected_turn(),
            KeyCode::Char('f') => {
                draft.editing_field = Some(ReviewField::Feedback);
            }
            KeyCode::Char('e') if draft.is_plan => {
                self.open_plan_draft_in_editor().await;
            }
            KeyCode::Enter => {
                self.execute_review_action().await;
            }
            _ => {}
        }
    }

    /// Runs the selected review action. Failures keep the draft (it lives
    /// until the host retires the call) and leave focus on the card.
    async fn execute_review_action(&mut self) {
        let Some(draft) = self.state.review_draft.as_ref() else {
            return;
        };
        let Some(action) = draft.selected() else {
            return;
        };
        // axo refuses to settle a review mid-turn; Dismiss only leaves the mode.
        if self.state.is_running() && !matches!(action, ReviewAction::Dismiss) {
            self.state.set_toast("Wait for the turn to finish", false);
            return;
        }
        let Some(sid) = self.state.session_id().map(ToOwned::to_owned) else {
            return;
        };
        let call_id = draft.call_id.clone();
        let folder = self.state.folder.clone();
        let revised = matches!(action, ReviewAction::Revise);
        let result = match action {
            ReviewAction::AcceptPlan(accept) => {
                let save_as = draft.save_as.clone();
                self.accept_reviewed_plan(accept, sid, call_id, save_as)
                    .await
            }
            ReviewAction::Revise => {
                let (default, failed) = if draft.is_plan {
                    ("Please revise the plan.", "Revision failed")
                } else {
                    ("Please revise.", "Revise failed")
                };
                let feedback = if draft.feedback.trim().is_empty() {
                    default.to_owned()
                } else {
                    draft.feedback.clone()
                };
                self.backend
                    .in_folder(&folder, async |c, folder| {
                        c.chat_revise_result(folder, sid, call_id, feedback).await
                    })
                    .await
                    .map_err(|err| format!("{failed}: {err}"))
            }
            ReviewAction::AcceptResult => self
                .backend
                .in_folder(&folder, async |c, folder| {
                    c.chat_accept_result(folder, sid, call_id).await
                })
                .await
                .map_err(|err| format!("Accept failed: {err}")),
            ReviewAction::Dismiss => {
                // Dismiss always returns focus; a failure leaves nothing to retry here.
                let _ = self
                    .backend
                    .in_folder(&folder, async |c, folder| {
                        c.chat_dismiss(folder, sid, call_id).await
                    })
                    .await;
                Ok(())
            }
        };
        match result {
            Ok(()) => {
                // Request Changes keeps the review until the agent yields again.
                if let Some(draft) = self.state.review_draft.as_mut().filter(|_| revised) {
                    draft.feedback.clear();
                }
                self.state.focus = Focus::Composer;
            }
            Err(message) => self.state.set_toast(message, true),
        }
    }

    /// Accepts the plan once; only a successful save opens a new session when
    /// requested, and a failed open still reports where the plan was saved.
    async fn accept_reviewed_plan(
        &mut self,
        accept: PlanAccept,
        sid: String,
        call_id: String,
        save_as: String,
    ) -> Result<(), String> {
        let then = accept.then();
        let saved = self
            .backend
            .in_folder(&self.state.folder, async |c, folder| {
                c.chat_accept_plan(folder, sid, call_id, save_as, then)
                    .await
            })
            .await
            .map_err(|err| {
                let failed = match accept {
                    PlanAccept::Work => "Accept plan failed",
                    PlanAccept::CompactWork => "Compact & Work failed",
                    PlanAccept::WorkInNewSession | PlanAccept::SaveOnly => "Save plan failed",
                };
                format!("{failed}: {err}")
            })?;
        match accept {
            PlanAccept::WorkInNewSession => {
                if let Err(err) = self.new_chat(plan_work_parts(&saved)).await {
                    self.state.set_toast(
                        format!("Saved plan to {saved}, but opening a new session failed: {err}"),
                        true,
                    );
                }
            }
            PlanAccept::SaveOnly => {
                self.state
                    .set_toast(format!("Saved plan to {saved}"), false);
            }
            PlanAccept::Work | PlanAccept::CompactWork => {}
        }
        Ok(())
    }

    async fn handle_artifact_key(&mut self, key: KeyEvent) {
        let Some(draft) = self.state.artifact_draft.as_mut() else {
            self.state.focus = Focus::Composer;
            return;
        };
        if draft.editing_slug {
            match key.code {
                KeyCode::Esc | KeyCode::Enter => {
                    draft.editing_slug = false;
                }
                _ => {
                    edit_line_input(&mut draft.custom_slug, key);
                }
            }
            return;
        }
        match key.code {
            KeyCode::Esc => self.state.focus = Focus::Composer,
            KeyCode::Char(' ') if draft.allow_auto_approve => {
                draft.auto_approve = !draft.auto_approve;
            }
            KeyCode::Tab => {
                draft.cycle_expiry(1);
            }
            KeyCode::BackTab => {
                draft.cycle_expiry(-1);
            }
            KeyCode::Char('s') if draft.can_customize_slug => {
                draft.editing_slug = true;
            }
            KeyCode::Enter => {
                self.submit_artifact_approval().await;
            }
            _ => {}
        }
    }

    async fn submit_artifact_approval(&mut self) {
        let Some((call_id, input)) = self
            .state
            .artifact_draft
            .as_ref()
            .map(|d| (d.call_id.clone(), d.to_input()))
        else {
            return;
        };
        let Some(sid) = self.state.session_id().map(ToOwned::to_owned) else {
            return;
        };
        if let Err(err) = self
            .backend
            .in_folder(&self.state.folder, async |c, folder| {
                c.chat_artifact_approve(folder, sid, call_id, input).await
            })
            .await
        {
            self.state
                .set_toast(format!("Artifact publish failed: {err}"), true);
        } else {
            self.state.focus = Focus::Composer;
        }
    }

    async fn decline_artifact_approval(&mut self) {
        let Some(call_id) = self
            .state
            .artifact_draft
            .as_ref()
            .map(|d| d.call_id.clone())
        else {
            return;
        };
        let Some(sid) = self.state.session_id().map(ToOwned::to_owned) else {
            return;
        };
        if let Err(err) = self
            .backend
            .in_folder(&self.state.folder, async |c, folder| {
                c.chat_artifact_decline(folder, sid, call_id, None).await
            })
            .await
        {
            self.state
                .set_toast(format!("Artifact decline failed: {err}"), true);
        } else {
            self.state.focus = Focus::Composer;
        }
    }
}
