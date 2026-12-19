//! Bottom-sheet overlay openers, key routers, and model/role selection handlers.

use axome_protocol::{
    axo::{AxoLoginQuestionKind, AxoLoginStatus},
    git::{GitWorktreeCheckout, GitWorktreeOp, GitWorktreeResult},
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;

use crate::composer::edit_line_input;
use crate::overlays::{
    bounded_model_index, filter_palette, filter_sessions, model_choice_at, model_choices,
    model_effort, provider_action, provider_label, provider_selection, provider_target,
    visible_tree_rows, ActiveLogin, KeyPrompt, ModelChoice, Overlay, ProviderAction, ProvidersMode,
    ProvidersSheet,
};
use crate::state::{thinking_label, tier_label};
use crate::tree::{jump_branch, SessionTree, TreeFilter};

use super::App;

impl App<'_> {
    pub(super) async fn handle_overlay_key(&mut self, key: KeyEvent) {
        let Some(mut overlay) = self.overlay.take() else {
            return;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let mut keep = true;

        match &mut overlay {
            Overlay::Tree {
                tree,
                filter,
                query,
                rows,
                selected,
            } => {
                match (ctrl, alt, key.code) {
                    (false, false, KeyCode::Esc) => keep = false,
                    (false, false, KeyCode::Tab) => {
                        *filter = filter.next();
                        *rows = visible_tree_rows(tree, &self.state, *filter, query);
                        *selected = rows
                            .iter()
                            .position(|r| r.is_active_leaf)
                            .unwrap_or_else(|| rows.len().saturating_sub(1));
                    }
                    (true, false, KeyCode::Char(c @ ('d' | 'u' | 't' | 'a'))) => {
                        *filter = match c {
                            'u' => TreeFilter::UserOnly,
                            't' => TreeFilter::NoTools,
                            'a' => TreeFilter::All,
                            _ => TreeFilter::Default,
                        };
                        *rows = visible_tree_rows(tree, &self.state, *filter, query);
                        *selected = rows.len().saturating_sub(1);
                    }
                    // Ctrl+Left / Ctrl+Right jump between branches!
                    (true, false, KeyCode::Left) => {
                        *selected = jump_branch(rows, *selected, false);
                    }
                    (true, false, KeyCode::Right) => {
                        *selected = jump_branch(rows, *selected, true);
                    }
                    (false, false, KeyCode::Up) => *selected = selected.saturating_sub(1),
                    (false, false, KeyCode::Down) => {
                        *selected = (*selected + 1).min(rows.len().saturating_sub(1));
                    }
                    (false, false, KeyCode::Left) | (false, false, KeyCode::PageUp) => {
                        *selected = selected.saturating_sub(10);
                    }
                    (false, false, KeyCode::Right) | (false, false, KeyCode::PageDown) => {
                        *selected = (*selected + 10).min(rows.len().saturating_sub(1));
                    }
                    (false, false, KeyCode::Char('f')) if query.is_empty() => {
                        if let Some(row) = rows.get((*selected).min(rows.len().saturating_sub(1))) {
                            keep = false;
                            self.fork_entry(row.entry_id.clone()).await;
                        }
                    }
                    (false, false, KeyCode::Enter) => {
                        if let Some(row) = rows.get((*selected).min(rows.len().saturating_sub(1))) {
                            let entry_id = row.entry_id.clone();
                            if let Some(sid) = self.state.session_id().map(ToOwned::to_owned) {
                                keep = false;
                                match self
                                    .backend
                                    .in_folder(&self.state.folder, async |c, folder| {
                                        c.chat_navigate(folder, sid, Some(entry_id)).await
                                    })
                                    .await
                                {
                                    Ok(()) => {
                                        self.state.scroll.scroll_to_bottom();
                                        self.state.set_toast("Switched active tree node.", false);
                                    }
                                    Err(err) => {
                                        self.state
                                            .set_toast(format!("Navigate failed: {err}"), true);
                                    }
                                }
                            }
                        }
                    }
                    _ => {
                        if edit_line_input(query, key) {
                            *rows = visible_tree_rows(tree, &self.state, *filter, query);
                            *selected = 0;
                        }
                    }
                }
            }

            Overlay::Settings(modal) => {
                keep = self.handle_settings_key(modal, key).await;
            }

            Overlay::Help => {
                if matches!(key.code, KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q')) {
                    keep = false;
                }
            }

            Overlay::RenameTitle { input } => match key.code {
                KeyCode::Esc => keep = false,
                KeyCode::Enter => {
                    let title = if input.trim().is_empty() {
                        None
                    } else {
                        Some(input.trim().to_owned())
                    };
                    if let Some(sid) = self.state.session_id().map(ToOwned::to_owned) {
                        let _ = self
                            .backend
                            .in_folder(&self.state.folder, async |c, folder| {
                                c.chat_set_title(folder, sid, title).await
                            })
                            .await;
                    }
                    keep = false;
                }
                _ => {
                    edit_line_input(input, key);
                }
            },

            Overlay::JotNote { input } => match key.code {
                KeyCode::Esc => keep = false,
                KeyCode::Enter => {
                    let text = input.trim().to_owned();
                    keep = false;
                    if !text.is_empty() {
                        let note_input = axome_protocol::notes::NoteInput {
                            id: None,
                            parts: vec![axome_protocol::chat::ChatPart::Text { text }],
                            tags: Vec::new(),
                            color: None,
                            pinned: false,
                        };
                        match self
                            .backend
                            .in_folder(&self.state.folder, async |c, folder| {
                                c.notes_save(folder, note_input).await
                            })
                            .await
                        {
                            Ok(saved) => {
                                if let Ok(notes) = self
                                    .backend
                                    .in_folder(&self.state.folder, async |c, folder| {
                                        c.notes_list(folder).await
                                    })
                                    .await
                                {
                                    self.state.notes = notes;
                                }
                                self.state.set_toast(
                                    format!("Saved note (note://{}).", saved.note.id),
                                    false,
                                );
                            }
                            Err(err) => {
                                self.state
                                    .set_toast(format!("Save note failed: {err}"), true);
                            }
                        }
                    }
                }
                _ => {
                    edit_line_input(input, key);
                }
            },

            Overlay::Palette { query, selected } => match key.code {
                KeyCode::Esc => keep = false,
                KeyCode::Up => *selected = selected.saturating_sub(1),
                KeyCode::Down => {
                    let max = filter_palette(query).len().saturating_sub(1);
                    *selected = (*selected + 1).min(max);
                }
                KeyCode::Enter => {
                    let items = filter_palette(query);
                    if let Some((_, _, _, action)) = items.get(*selected).copied() {
                        keep = false;
                        self.run_palette_action(*action).await;
                    }
                }
                _ => {
                    if edit_line_input(query, key) {
                        *selected = 0;
                    }
                }
            },

            Overlay::Sessions {
                query,
                selected,
                all_projects,
                cross_project_sessions,
            } => {
                // Rows are filtered and sorted only for keys that use them,
                // with the selection clamped to the current matches first.
                let rows = |state, selected: &mut usize| {
                    let rows = filter_sessions(
                        state,
                        all_projects.then_some(cross_project_sessions.as_slice()),
                        query,
                    );
                    *selected = (*selected).min(rows.len().saturating_sub(1));
                    rows
                };
                match (ctrl, alt, key.code) {
                    (false, false, KeyCode::Esc) => keep = false,
                    (true, false, KeyCode::Char('n')) => {
                        keep = false;
                        self.start_new_session().await;
                    }
                    (false, false, KeyCode::Tab) => {
                        *all_projects = !*all_projects;
                        *selected = 0;
                        // Fetched once per sheet; retried while no project had sessions.
                        if *all_projects && cross_project_sessions.is_empty() {
                            for proj in &self.state.saved_projects {
                                if let Ok(snap) = self
                                    .backend
                                    .in_folder(&proj.path, async |c, folder| {
                                        c.session_index_get(folder).await
                                    })
                                    .await
                                {
                                    if !snap.sessions.is_empty() {
                                        cross_project_sessions
                                            .push((proj.path.clone(), snap.sessions));
                                    }
                                }
                            }
                        }
                    }
                    (false, false, KeyCode::Up) => {
                        rows(&self.state, selected);
                        *selected = selected.saturating_sub(1);
                    }
                    (false, false, KeyCode::Down) => {
                        let len = rows(&self.state, selected).len();
                        *selected = (*selected + 1).min(len.saturating_sub(1));
                    }
                    (false, true, KeyCode::Char(key @ ('a' | 'p'))) => {
                        let target =
                            rows(&self.state, selected)
                                .get(*selected)
                                .map(|&(folder, s)| {
                                    let sid = s.session_id.clone();
                                    (folder.to_owned(), sid, !s.pinned, !s.archived)
                                });
                        if let Some((folder, sid, pinned, archived)) = target {
                            let result = if key == 'p' {
                                self.backend
                                    .in_folder(&folder, async |c, folder| {
                                        c.session_index_set_pinned(folder, sid, pinned).await
                                    })
                                    .await
                            } else {
                                self.backend
                                    .in_folder(&folder, async |c, folder| {
                                        c.session_index_set_archived(folder, sid, archived).await
                                    })
                                    .await
                            };
                            match result {
                                Ok(snapshot) => {
                                    // Re-append the mutated project so equal-date ties stay
                                    // stable; the current folder joins only a fetched cache.
                                    let cached = !cross_project_sessions.is_empty();
                                    cross_project_sessions.retain(|(path, _)| path != &folder);
                                    if folder == self.state.folder {
                                        if cached && !snapshot.sessions.is_empty() {
                                            cross_project_sessions
                                                .push((folder, snapshot.sessions.clone()));
                                        }
                                        self.state.sessions = Some(snapshot);
                                    } else if !snapshot.sessions.is_empty() {
                                        cross_project_sessions.push((folder, snapshot.sessions));
                                    }
                                    let len = filter_sessions(
                                        &self.state,
                                        all_projects.then_some(cross_project_sessions.as_slice()),
                                        query,
                                    )
                                    .len();
                                    *selected = (*selected).min(len.saturating_sub(1));
                                }
                                Err(error) => self
                                    .state
                                    .set_toast(format!("Session update failed: {error}"), true),
                            }
                        }
                    }
                    (false, true, KeyCode::Char('x')) => {
                        let target = rows(&self.state, selected)
                            .get(*selected)
                            .map(|&(folder, s)| (folder.to_owned(), s.session_id.clone()));
                        if let Some((folder, sid)) = target {
                            if let Err(err) = self
                                .backend
                                .call(async |c| c.chat_close(folder, sid).await)
                                .await
                            {
                                self.state.set_toast(format!("Close failed: {err}"), true);
                            } else {
                                self.state.set_toast("Closed chat session on host.", false);
                            }
                        }
                    }
                    (false, false, KeyCode::Enter) => {
                        let target = rows(&self.state, selected)
                            .get(*selected)
                            .map(|&(folder, s)| (folder.to_owned(), s.session_id.clone()));
                        if let Some((folder, sid)) = target {
                            keep = false;
                            if let Err(err) = self.switch_folder(folder, Some(sid)).await {
                                self.state.set_toast(format!("Open failed: {err}"), true);
                            }
                        }
                    }
                    _ => {
                        if edit_line_input(query, key) {
                            *selected = 0;
                        }
                    }
                }
            }

            Overlay::Models {
                tab,
                query,
                selected,
                effort_idx,
            } => match (ctrl, key.code) {
                (false, KeyCode::Esc) => keep = false,
                (false, KeyCode::Tab) => {
                    *tab = (*tab + 1) % 4;
                    *selected = 0;
                }
                (true, KeyCode::Char('r')) => {
                    let refreshed = async {
                        self.backend
                            .call(async |c| c.axo_models_refresh().await)
                            .await?;
                        self.backend
                            .in_folder(&self.state.folder, async |c, folder| {
                                c.chat_models(folder).await
                            })
                            .await
                    }
                    .await;
                    match refreshed {
                        Ok(catalog) => {
                            self.state.catalog = Some(catalog);
                            self.state.set_toast("Model catalog refreshed.", false);
                        }
                        Err(err) => self
                            .state
                            .set_toast(format!("Model catalog refresh failed: {err}"), true),
                    }
                    let len = model_choices(&self.state, *tab, query).len();
                    *selected = bounded_model_index(*selected, len);
                }
                (false, KeyCode::Char('e')) if *tab == 0 && query.is_empty() => {
                    keep = false;
                    self.open_settings_overlay().await;
                }
                (false, code @ (KeyCode::Up | KeyCode::Down)) => {
                    let len = model_choices(&self.state, *tab, query).len();
                    let index = bounded_model_index(*selected, len);
                    *selected = if code == KeyCode::Up {
                        index.saturating_sub(1)
                    } else {
                        bounded_model_index(index.saturating_add(1), len)
                    };
                }
                (false, code @ (KeyCode::Left | KeyCode::Right)) if *tab == 1 => {
                    let choices = model_choices(&self.state, *tab, query);
                    *selected = bounded_model_index(*selected, choices.len());
                    if let Some(ModelChoice::Model(model)) = choices.get(*selected) {
                        let len = model.thinking.len();
                        let index = bounded_model_index(*effort_idx, len);
                        *effort_idx = if code == KeyCode::Left {
                            index.saturating_sub(1)
                        } else {
                            bounded_model_index(index.saturating_add(1), len)
                        };
                    }
                }
                (false, KeyCode::Enter) => {
                    keep = !self
                        .apply_model_overlay_selection(*tab, query, *selected, *effort_idx)
                        .await;
                }
                _ => {
                    if edit_line_input(query, key) {
                        *selected = 0;
                    }
                }
            },

            Overlay::Providers(sheet) => {
                keep = self.handle_providers_key(sheet, key).await;
            }

            Overlay::Nix { selected } => {
                let files = self
                    .state
                    .nix
                    .as_ref()
                    .map(|n| n.detected_files.clone())
                    .unwrap_or_default();
                match key.code {
                    KeyCode::Esc => keep = false,
                    KeyCode::Up => *selected = selected.saturating_sub(1),
                    KeyCode::Down => *selected = (*selected + 1).min(files.len().saturating_sub(1)),
                    KeyCode::Char('c') => {
                        let _ = self
                            .backend
                            .in_folder(&self.state.folder, async |c, folder| {
                                c.nix_clear(folder).await
                            })
                            .await;
                        self.state.nix = self
                            .backend
                            .in_folder(&self.state.folder, async |c, folder| {
                                c.nix_detect(folder).await
                            })
                            .await
                            .ok();
                        self.state.set_toast("Cleared Nix environment.", false);
                    }
                    KeyCode::Enter => {
                        if let Some(file) = files.get(*selected).cloned() {
                            let folder = self.state.folder.clone();
                            self.state.set_toast(format!("Evaluating {file}…"), false);
                            self.paint();
                            if let Err(err) = self
                                .backend
                                .in_folder(&folder, async |c, folder| {
                                    c.nix_select(folder, file).await
                                })
                                .await
                            {
                                self.state
                                    .set_toast(format!("Nix select failed: {err}"), true);
                            } else {
                                match self
                                    .backend
                                    .in_folder(&folder, async |c, folder| {
                                        c.nix_evaluate(folder).await
                                    })
                                    .await
                                {
                                    Ok(rec) => self
                                        .state
                                        .set_toast(format!("Nix ready: {}", rec.nix_file), false),
                                    Err(err) => {
                                        self.state
                                            .set_toast(format!("Nix eval failed: {err}"), true);
                                    }
                                }
                            }
                            self.state.nix = self
                                .backend
                                .in_folder(&folder, async |c, folder| c.nix_detect(folder).await)
                                .await
                                .ok();
                            keep = false;
                        }
                    }
                    _ => {}
                }
            }

            Overlay::Worktrees {
                selected,
                new_branch,
            } => {
                if let Some(branch) = new_branch.as_mut() {
                    match key.code {
                        KeyCode::Esc => *new_branch = None,
                        KeyCode::Enter => {
                            let name = branch.trim().to_owned();
                            *new_branch = None;
                            if !name.is_empty() {
                                let checkout = GitWorktreeCheckout::NewBranch {
                                    name: name.clone(),
                                    base: "HEAD".into(),
                                };
                                let folder = self.state.folder.clone();
                                let path_checkout = checkout.clone();
                                match self
                                    .backend
                                    .in_folder(&folder, async |c, folder| {
                                        c.git_worktree_default_path(folder, path_checkout, None)
                                            .await
                                    })
                                    .await
                                {
                                    Ok(dest) => {
                                        match self
                                            .backend
                                            .in_folder(&folder, async |c, folder| {
                                                c.git_worktree(
                                                    folder,
                                                    GitWorktreeOp::Add {
                                                        destination: dest,
                                                        checkout,
                                                    },
                                                )
                                                .await
                                            })
                                            .await
                                        {
                                            Ok(GitWorktreeResult::Added { path, .. }) => {
                                                keep = false;
                                                match self.switch_folder(path, None).await {
                                                Ok(()) => self.state.set_toast(
                                                    format!("Created worktree {}", self.state.folder),
                                                    false,
                                                ),
                                                Err(err) => self.state.set_toast(
                                                    format!("Created worktree, but open failed: {err}"),
                                                    true,
                                                ),
                                            }
                                            }
                                            Ok(_) => {}
                                            Err(err) => self.state.set_toast(
                                                format!("Create worktree failed: {err}"),
                                                true,
                                            ),
                                        }
                                    }
                                    Err(err) => self
                                        .state
                                        .set_toast(format!("Default path failed: {err}"), true),
                                }
                            }
                        }
                        _ => {
                            edit_line_input(branch, key);
                        }
                    }
                } else {
                    let items = self
                        .state
                        .worktrees
                        .as_ref()
                        .map(|w| w.worktrees.clone())
                        .unwrap_or_default();
                    match key.code {
                        KeyCode::Esc => keep = false,
                        KeyCode::Up => *selected = selected.saturating_sub(1),
                        KeyCode::Down => {
                            *selected = (*selected + 1).min(items.len().saturating_sub(1));
                        }
                        KeyCode::Char('n') => *new_branch = Some(String::new()),
                        KeyCode::Char('d') => {
                            if let Some(wt) = items.get(*selected) {
                                if !wt.is_main {
                                    let op = GitWorktreeOp::Remove {
                                        worktree_path: wt.path.clone(),
                                        force: false,
                                    };
                                    let res = self
                                        .backend
                                        .in_folder(&self.state.folder, async |c, folder| {
                                            c.git_worktree(folder, op).await
                                        })
                                        .await;
                                    match res {
                                        Ok(_) => {
                                            self.state.worktrees = self
                                                .backend
                                                .in_folder(&self.state.folder, async |c, folder| {
                                                    c.git_worktree_list(folder).await
                                                })
                                                .await
                                                .ok();
                                            self.state.set_toast("Removed worktree.", false);
                                        }
                                        Err(err) => {
                                            self.state
                                                .set_toast(format!("Remove failed: {err}"), true);
                                        }
                                    }
                                }
                            }
                        }
                        KeyCode::Enter => {
                            if let Some(wt) = items.get(*selected) {
                                keep = false;
                                match self.switch_folder(wt.path.clone(), None).await {
                                    Ok(()) => {
                                        self.state.set_toast("Started new chat session.", false)
                                    }
                                    Err(err) => self
                                        .state
                                        .set_toast(format!("Open worktree failed: {err}"), true),
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        if keep && self.overlay.is_none() {
            self.overlay = Some(overlay);
        }
    }

    /// Routes a key to the Providers sheet's open flow; `false` closes the sheet.
    async fn handle_providers_key(&mut self, sheet: &mut ProvidersSheet, key: KeyEvent) -> bool {
        match &mut sheet.mode {
            ProvidersMode::Key(prompt) => match key.code {
                KeyCode::Esc => sheet.mode = ProvidersMode::List,
                KeyCode::Enter => {
                    if let ProvidersMode::Key(KeyPrompt {
                        provider,
                        label,
                        scope,
                        input,
                    }) = std::mem::take(&mut sheet.mode)
                    {
                        let val = input.trim().to_owned();
                        if !val.is_empty() {
                            match self
                                .backend
                                .call(async |c| c.axo_provider_set_key(provider, val, scope).await)
                                .await
                            {
                                Ok(()) => {
                                    self.state
                                        .set_toast(format!("Saved key for {label}"), false);
                                    self.reload_providers().await;
                                }
                                Err(err) => {
                                    self.state
                                        .set_toast(format!("Save key failed: {err}"), true);
                                }
                            }
                        }
                    }
                }
                _ => {
                    edit_line_input(&mut prompt.input, key);
                }
            },
            ProvidersMode::Login(active) => match key.code {
                KeyCode::Esc => {
                    let lid = active.login_id.clone();
                    sheet.mode = ProvidersMode::List;
                    let _ = self
                        .backend
                        .call(async |c| c.axo_login_cancel(lid).await)
                        .await;
                }
                KeyCode::Up => {
                    active.option_idx = active.option_idx.saturating_sub(1);
                }
                KeyCode::Down => {
                    active.option_idx = active.option_idx.saturating_add(1);
                }
                KeyCode::Enter => {
                    if let AxoLoginStatus::Pending { view } = &active.status {
                        if let Some(q) = view.question.as_ref() {
                            let answer = match &q.kind {
                                AxoLoginQuestionKind::Prompt { .. } => {
                                    std::mem::take(&mut active.answer_input)
                                }
                                AxoLoginQuestionKind::Select { options } => options
                                    .get(active.option_idx)
                                    .map(|o| o.id.clone())
                                    .unwrap_or_default(),
                            };
                            let (lid, qid) = (active.login_id.clone(), q.id);
                            let _ = self
                                .backend
                                .call(async |c| c.axo_login_submit(lid, qid, answer).await)
                                .await;
                        }
                    } else {
                        sheet.mode = ProvidersMode::List;
                    }
                }
                _ => {
                    edit_line_input(&mut active.answer_input, key);
                }
            },
            ProvidersMode::List => {
                let providers = self
                    .state
                    .providers
                    .as_ref()
                    .map_or(&[][..], |p| p.providers.as_slice());
                let current = provider_selection(providers, sheet.selected).unwrap_or(0);
                let last = providers.len().saturating_sub(1);
                match key.code {
                    KeyCode::Esc => return false,
                    KeyCode::Up => sheet.selected = current.saturating_sub(1),
                    KeyCode::Down => sheet.selected = (current + 1).min(last),
                    KeyCode::Char('r') => {
                        if self.refresh_usage().await {
                            self.state.set_toast("Refreshed subscription usage.", false);
                        }
                    }
                    code => {
                        // Credential actions follow the highlighted row; none
                        // when no row renders. Project calls only reach
                        // project winners; everything else is the host's.
                        let (_, height) = self.term.size();
                        let target =
                            provider_target(providers, sheet.selected, height).and_then(|p| {
                                let scope = p.origin_project.then(|| self.state.folder.clone());
                                Some((
                                    provider_action(p, code)?,
                                    p.id.clone(),
                                    provider_label(p),
                                    scope,
                                ))
                            });
                        match target {
                            Some((ProviderAction::Remove, id, label, scope)) => {
                                let result = self
                                    .backend
                                    .call(async |c| c.axo_provider_remove(id, scope).await)
                                    .await;
                                self.reload_providers().await;
                                match result {
                                    Ok(()) => self.state.set_toast(
                                        format!("Removed credentials for {label}"),
                                        false,
                                    ),
                                    Err(err) => self.state.set_toast(
                                        format!("Remove failed for {label}: {err}"),
                                        true,
                                    ),
                                }
                            }
                            Some((ProviderAction::SetKey, provider, label, scope)) => {
                                sheet.mode = ProvidersMode::Key(KeyPrompt {
                                    provider,
                                    label,
                                    scope,
                                    input: String::new(),
                                });
                            }
                            Some((ProviderAction::Login, id, label, scope)) => {
                                match self
                                    .backend
                                    .call(async |c| c.axo_login_start(id, scope).await)
                                    .await
                                {
                                    // The tick poll is the only status reader, so a
                                    // terminal status is consumed exactly once.
                                    Ok(started) => {
                                        sheet.mode = ProvidersMode::Login(Box::new(ActiveLogin {
                                            label,
                                            login_id: started.login_id,
                                            status: AxoLoginStatus::Pending {
                                                view: Default::default(),
                                            },
                                            answer_input: String::new(),
                                            option_idx: 0,
                                        }));
                                    }
                                    Err(err) => {
                                        self.state.set_toast(format!("Login failed: {err}"), true);
                                    }
                                }
                            }
                            None => {}
                        }
                    }
                }
            }
        }
        true
    }

    async fn apply_model_overlay_selection(
        &mut self,
        tab: usize,
        query: &str,
        selected: usize,
        effort_idx: usize,
    ) -> bool {
        let Some(choice) = model_choice_at(model_choices(&self.state, tab, query), selected) else {
            return false;
        };
        let Some(sid) = self.state.session_id().map(ToOwned::to_owned) else {
            self.state.set_toast("No active session.", true);
            return false;
        };
        let folder = self.state.folder.clone();
        let result = match choice {
            ModelChoice::Role(role) => {
                let selector = format!("@{}", role.name);
                let info = role
                    .model
                    .unwrap_or_else(|| role.missing_target())
                    .to_owned();
                let args = json!({ "model": selector });
                self.backend
                    .in_folder(&folder, async |c, folder| {
                        c.chat_run_command(folder, sid, "model".into(), args).await
                    })
                    .await
                    .map(|()| format!("Role {selector} ({info})"))
                    .map_err(|err| format!("Role switch failed: {err}"))
            }
            ModelChoice::Model(model) => {
                let selector = model.selector.clone();
                let effort = model_effort(model, effort_idx);
                let (model_sid, args) = (sid.clone(), json!({ "model": selector }));
                match self
                    .backend
                    .in_folder(&folder, async |c, folder| {
                        c.chat_run_command(folder, model_sid, "model".into(), args)
                            .await
                    })
                    .await
                {
                    Err(err) => Err(format!("Model switch failed: {err}")),
                    Ok(()) => {
                        let result = if let Some(effort) = effort {
                            let args = json!({ "level": thinking_label(effort) });
                            self.backend
                                .in_folder(&folder, async |c, folder| {
                                    c.chat_run_command(folder, sid, "thinking".into(), args)
                                        .await
                                })
                                .await
                        } else {
                            Ok(())
                        };
                        result
                            .map(|()| format!("Model: {selector}"))
                            .map_err(|err| {
                                format!("Model: {selector}; effort switch failed: {err}")
                            })
                    }
                }
            }
            ModelChoice::Persona(name, _) => {
                let agent = name.map(str::to_owned);
                self.backend
                    .in_folder(&folder, async |c, folder| {
                        c.chat_set_agent(folder, sid, agent).await
                    })
                    .await
                    .map(|()| format!("Persona: {}", name.unwrap_or("Default")))
                    .map_err(|err| format!("Persona switch failed: {err}"))
            }
            ModelChoice::Tier(tier, _) => {
                let label = tier_label(tier);
                let args = json!({ "tier": label });
                self.backend
                    .in_folder(&folder, async |c, folder| {
                        c.chat_run_command(folder, sid, "tier".into(), args).await
                    })
                    .await
                    .map(|()| format!("Tier: {label}"))
                    .map_err(|err| format!("Tier switch failed: {err}"))
            }
        };
        match result {
            Ok(message) => self.state.set_toast(message, false),
            Err(message) => self.state.set_toast(message, true),
        }
        true
    }

    pub(super) async fn open_tree_overlay(&mut self) {
        let Some(sid) = self.state.session_id().map(ToOwned::to_owned) else {
            self.state.set_toast("No active session.", false);
            return;
        };
        let journal = self
            .backend
            .in_folder(&self.state.folder, async |c, folder| {
                c.chat_tree(folder, sid).await
            })
            .await;
        let tree = match journal.ok().flatten().and_then(SessionTree::from_journal) {
            Some(tree) => tree,
            None => self
                .state
                .chat
                .as_ref()
                .map(|c| SessionTree::from_active_entries(&c.entries))
                .unwrap_or_default(),
        };
        let rows = visible_tree_rows(&tree, &self.state, TreeFilter::Default, "");
        let selected = rows
            .iter()
            .position(|r| r.is_active_leaf)
            .unwrap_or_else(|| rows.len().saturating_sub(1));
        self.overlay = Some(Overlay::Tree {
            tree,
            filter: TreeFilter::Default,
            query: String::new(),
            rows,
            selected,
        });
    }

    pub(super) async fn open_settings_overlay(&mut self) {
        self.reload_settings().await;
        self.overlay = Some(Overlay::Settings(Box::default()));
    }

    pub(super) async fn open_sessions_overlay(&mut self) {
        self.state.sessions = self
            .backend
            .in_folder(&self.state.folder, async |c, folder| {
                c.session_index_refresh(folder).await
            })
            .await
            .ok();
        self.overlay = Some(Overlay::Sessions {
            query: String::new(),
            selected: 0,
            all_projects: false,
            cross_project_sessions: Vec::new(),
        });
    }

    pub(super) fn open_models_overlay(&mut self, tab: usize) {
        self.overlay = Some(Overlay::Models {
            tab,
            query: String::new(),
            selected: 0,
            effort_idx: 2,
        });
    }

    pub(super) async fn open_providers_overlay(&mut self) {
        self.reload_providers().await;
        self.overlay = Some(Overlay::Providers(ProvidersSheet::default()));
    }

    /// Rereads providers, the model catalog and cached usage; never asks a
    /// provider for a fresh usage report.
    pub(super) async fn reload_providers(&mut self) {
        let folder = &self.state.folder;
        let providers = self.backend.in_folder(folder, async |c, folder| {
            c.axo_providers(Some(folder)).await
        });
        let catalog = self
            .backend
            .in_folder(folder, async |c, folder| c.chat_models(folder).await);
        self.state.providers = providers.await.ok();
        self.state.catalog = catalog.await.ok();
        let _ = self.read_cached_usage().await;
    }

    /// Asks every usage-reporting provider on the host for a fresh report, then
    /// rereads the cache even after partial failure. Failures go to an error
    /// toast naming the failed provider IDs; returns whether everything succeeded.
    pub(super) async fn refresh_usage(&mut self) -> bool {
        let mut failures = Vec::new();
        match self
            .backend
            .call(async |c| c.axo_usage_refresh(None).await)
            .await
        {
            Ok(failed) if failed.is_empty() => {}
            // Only IDs: a provider's error text is not ours to vouch for.
            Ok(failed) => failures.push(format!(
                "Usage refresh failed for {}",
                failed.into_keys().collect::<Vec<_>>().join(", ")
            )),
            Err(err) => failures.push(format!("Usage refresh failed: {err}")),
        }
        if let Err(err) = self.read_cached_usage().await {
            failures.push(format!("Usage read failed: {err}"));
        }
        if failures.is_empty() {
            return true;
        }
        self.state.set_toast(failures.join("; "), true);
        false
    }

    /// Replaces the cached usage only on a successful read.
    async fn read_cached_usage(&mut self) -> anyhow::Result<()> {
        self.state.usage = self.backend.call(async |c| c.axo_usage().await).await?;
        Ok(())
    }
}
