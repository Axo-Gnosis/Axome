//! Bottom-sheet overlay openers, key routers, and model/role selection handlers.

use axome_protocol::{
    axo::AxoLoginStatus,
    git::{GitWorktreeCheckout, GitWorktreeOp, GitWorktreeResult},
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;

use crate::composer::edit_line_input;
use crate::overlays::{
    bounded_model_index, filter_palette, filter_sessions, model_choice_at, model_choices,
    model_effort, provider_action, provider_label, provider_selection, provider_target,
    visible_tree_rows, ActiveLogin, KeyPrompt, ModelChoice, Overlay, ProviderAction,
};
use crate::settings_view::SettingsModal;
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
                selected,
            } => {
                let rows =
                    |filter, query: &str| visible_tree_rows(tree, &self.state, filter, query);
                match (ctrl, alt, key.code) {
                    (false, false, KeyCode::Esc) => keep = false,
                    (false, false, KeyCode::Tab) => {
                        *filter = filter.next();
                        let updated = rows(*filter, query);
                        *selected = updated
                            .iter()
                            .position(|r| r.is_active_leaf)
                            .unwrap_or_else(|| updated.len().saturating_sub(1));
                    }
                    (true, false, KeyCode::Char(c @ ('d' | 'u' | 't' | 'a'))) => {
                        *filter = match c {
                            'u' => TreeFilter::UserOnly,
                            't' => TreeFilter::NoTools,
                            'a' => TreeFilter::All,
                            _ => TreeFilter::Default,
                        };
                        *selected = rows(*filter, query).len().saturating_sub(1);
                    }
                    // Ctrl+Left / Ctrl+Right jump between branches!
                    (true, false, KeyCode::Left) => {
                        *selected = jump_branch(&rows(*filter, query), *selected, false);
                    }
                    (true, false, KeyCode::Right) => {
                        *selected = jump_branch(&rows(*filter, query), *selected, true);
                    }
                    (false, false, KeyCode::Up) => *selected = selected.saturating_sub(1),
                    (false, false, KeyCode::Down) => {
                        *selected =
                            (*selected + 1).min(rows(*filter, query).len().saturating_sub(1));
                    }
                    (false, false, KeyCode::Left) | (false, false, KeyCode::PageUp) => {
                        *selected = selected.saturating_sub(10);
                    }
                    (false, false, KeyCode::Right) | (false, false, KeyCode::PageDown) => {
                        *selected =
                            (*selected + 10).min(rows(*filter, query).len().saturating_sub(1));
                    }
                    (false, false, KeyCode::Char('f')) if query.is_empty() => {
                        let rows = rows(*filter, query);
                        if let Some(row) = rows.get((*selected).min(rows.len().saturating_sub(1))) {
                            keep = false;
                            self.fork_entry(row.entry_id.clone()).await;
                        }
                    }
                    (false, false, KeyCode::Enter) => {
                        let rows = rows(*filter, query);
                        if let Some(row) = rows.get((*selected).min(rows.len().saturating_sub(1))) {
                            let entry_id = row.entry_id.clone();
                            if let Some(sid) = self.state.session_id().map(ToOwned::to_owned) {
                                keep = false;
                                match self
                                    .backend
                                    .chat_navigate(self.state.folder.clone(), sid, Some(entry_id))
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
                            .chat_set_title(self.state.folder.clone(), sid, title)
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
                            .notes_save(self.state.folder.clone(), note_input)
                            .await
                        {
                            Ok(saved) => {
                                if let Ok(notes) =
                                    self.backend.notes_list(self.state.folder.clone()).await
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
                let filtered = filter_sessions(
                    &self.state,
                    all_projects.then_some(cross_project_sessions.as_slice()),
                    query,
                );
                *selected = (*selected).min(filtered.len().saturating_sub(1));
                match (ctrl, alt, key.code) {
                    (false, false, KeyCode::Esc) => keep = false,
                    (true, false, KeyCode::Char('n')) => {
                        keep = false;
                        self.start_new_session().await;
                    }
                    (false, false, KeyCode::Tab) => {
                        *all_projects = !*all_projects;
                        *selected = 0;
                        if *all_projects && cross_project_sessions.is_empty() {
                            for proj in &self.state.saved_projects {
                                if let Ok(snap) =
                                    self.backend.session_index_get(proj.path.clone()).await
                                {
                                    for s in snap.sessions {
                                        cross_project_sessions.push((proj.path.clone(), s));
                                    }
                                }
                            }
                        }
                    }
                    (false, false, KeyCode::Up) => *selected = selected.saturating_sub(1),
                    (false, false, KeyCode::Down) => {
                        *selected = (*selected + 1).min(filtered.len().saturating_sub(1));
                    }
                    (false, true, KeyCode::Char(key @ ('a' | 'p'))) => {
                        if let Some(&(folder, session)) = filtered.get(*selected) {
                            let folder = folder.to_owned();
                            let sid = session.session_id.clone();
                            let result = if key == 'p' {
                                self.backend
                                    .session_index_set_pinned(folder.clone(), sid, !session.pinned)
                                    .await
                            } else {
                                self.backend
                                    .session_index_set_archived(
                                        folder.clone(),
                                        sid,
                                        !session.archived,
                                    )
                                    .await
                            };
                            match result {
                                Ok(snapshot) => {
                                    if !cross_project_sessions.is_empty() {
                                        cross_project_sessions.retain(|(path, _)| path != &folder);
                                        if folder == self.state.folder {
                                            cross_project_sessions.extend(
                                                snapshot
                                                    .sessions
                                                    .iter()
                                                    .cloned()
                                                    .map(|s| (folder.clone(), s)),
                                            );
                                        }
                                    }
                                    if folder == self.state.folder {
                                        self.state.sessions = Some(snapshot);
                                    } else {
                                        cross_project_sessions.extend(
                                            snapshot
                                                .sessions
                                                .into_iter()
                                                .map(|s| (folder.clone(), s)),
                                        );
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
                        if let Some((_, session)) = filtered.get(*selected) {
                            let sid = session.session_id.clone();
                            if let Err(err) = self.backend.chat_close(sid).await {
                                self.state.set_toast(format!("Close failed: {err}"), true);
                            } else {
                                self.state.set_toast("Closed chat session on host.", false);
                            }
                        }
                    }
                    (false, false, KeyCode::Enter) => {
                        if let Some(&(folder, session)) = filtered.get(*selected) {
                            let (folder, sid) = (folder.to_owned(), session.session_id.clone());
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
                        self.backend.axo_models_refresh().await?;
                        self.backend.chat_models(self.state.folder.clone()).await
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
                    self.open_settings_overlay(0).await;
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

            Overlay::Providers {
                selected,
                login,
                key_prompt,
            } => {
                if let Some(kp) = key_prompt.as_mut() {
                    match key.code {
                        KeyCode::Esc => *key_prompt = None,
                        KeyCode::Enter => {
                            let KeyPrompt {
                                provider,
                                label,
                                scope,
                                input,
                            } = key_prompt.take().expect("key prompt is open");
                            let val = input.trim().to_owned();
                            if !val.is_empty() {
                                match self
                                    .backend
                                    .axo_provider_set_key(provider, val, scope)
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
                        _ => {
                            edit_line_input(&mut kp.input, key);
                        }
                    }
                } else if let Some(active) = login.as_mut() {
                    match key.code {
                        KeyCode::Esc => {
                            let lid = active.login_id.clone();
                            *login = None;
                            let _ = self.backend.axo_login_cancel(lid).await;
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
                                        axome_protocol::axo::AxoLoginQuestionKind::Prompt {
                                            ..
                                        } => std::mem::take(&mut active.answer_input),
                                        axome_protocol::axo::AxoLoginQuestionKind::Select {
                                            options,
                                        } => options
                                            .get(active.option_idx)
                                            .map(|o| o.id.clone())
                                            .unwrap_or_default(),
                                    };
                                    let _ = self
                                        .backend
                                        .axo_login_submit(active.login_id.clone(), q.id, answer)
                                        .await;
                                }
                            } else {
                                *login = None;
                            }
                        }
                        _ => {
                            edit_line_input(&mut active.answer_input, key);
                        }
                    }
                } else {
                    let providers = self
                        .state
                        .providers
                        .as_ref()
                        .map_or(&[][..], |p| p.providers.as_slice());
                    let current = provider_selection(providers, *selected).unwrap_or(0);
                    let last = providers.len().saturating_sub(1);
                    match key.code {
                        KeyCode::Esc => keep = false,
                        KeyCode::Up => *selected = current.saturating_sub(1),
                        KeyCode::Down => *selected = (current + 1).min(last),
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
                                provider_target(providers, *selected, height).and_then(|p| {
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
                                    let result = self.backend.axo_provider_remove(id, scope).await;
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
                                    *key_prompt = Some(KeyPrompt {
                                        provider,
                                        label,
                                        scope,
                                        input: String::new(),
                                    });
                                }
                                Some((ProviderAction::Login, id, label, scope)) => {
                                    match self.backend.axo_login_start(id, scope).await {
                                        // The tick poll is the only status reader, so a
                                        // terminal status is consumed exactly once.
                                        Ok(started) => {
                                            *login = Some(Box::new(ActiveLogin {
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
                                            self.state
                                                .set_toast(format!("Login failed: {err}"), true);
                                        }
                                    }
                                }
                                None => {}
                            }
                        }
                    }
                }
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
                        let _ = self.backend.nix_clear(self.state.folder.clone()).await;
                        self.state.nix = self
                            .backend
                            .nix_detect(self.state.folder.clone())
                            .await
                            .ok();
                        self.state.set_toast("Cleared Nix environment.", false);
                    }
                    KeyCode::Enter => {
                        if let Some(file) = files.get(*selected).cloned() {
                            let folder = self.state.folder.clone();
                            self.state.set_toast(format!("Evaluating {file}…"), false);
                            self.paint();
                            if let Err(err) =
                                self.backend.nix_select(folder.clone(), file.clone()).await
                            {
                                self.state
                                    .set_toast(format!("Nix select failed: {err}"), true);
                            } else {
                                match self.backend.nix_evaluate(folder.clone()).await {
                                    Ok(rec) => self
                                        .state
                                        .set_toast(format!("Nix ready: {}", rec.nix_file), false),
                                    Err(err) => {
                                        self.state
                                            .set_toast(format!("Nix eval failed: {err}"), true);
                                    }
                                }
                            }
                            self.state.nix = self.backend.nix_detect(folder).await.ok();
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
                                match self
                                    .backend
                                    .git_worktree_default_path(
                                        folder.clone(),
                                        checkout.clone(),
                                        None,
                                    )
                                    .await
                                {
                                    Ok(dest) => {
                                        match self
                                            .backend
                                            .git_worktree(
                                                folder,
                                                GitWorktreeOp::Add {
                                                    destination: dest,
                                                    checkout,
                                                },
                                            )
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
                                    let res = self
                                        .backend
                                        .git_worktree(
                                            self.state.folder.clone(),
                                            GitWorktreeOp::Remove {
                                                worktree_path: wt.path.clone(),
                                                force: false,
                                            },
                                        )
                                        .await;
                                    match res {
                                        Ok(_) => {
                                            self.state.worktrees = self
                                                .backend
                                                .git_worktree_list(self.state.folder.clone())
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
        let Some(sid) = self.state.session_id() else {
            self.state.set_toast("No active session.", true);
            return false;
        };
        let folder = self.state.folder.clone();
        let result = match choice {
            ModelChoice::Role(name, resolved, _) => {
                let selector = format!("@{name}");
                self.backend
                    .chat_run_command(
                        folder,
                        sid.to_owned(),
                        "model".into(),
                        json!({ "model": selector }),
                    )
                    .await
                    .map(|()| {
                        let info = resolved.as_deref().unwrap_or("default");
                        format!("Role {selector} ({info})")
                    })
                    .map_err(|err| format!("Role switch failed: {err}"))
            }
            ModelChoice::Model(model) => {
                let selector = model.selector.clone();
                let effort = model_effort(model, effort_idx);
                match self
                    .backend
                    .chat_run_command(
                        folder,
                        sid.to_owned(),
                        "model".into(),
                        json!({ "model": selector }),
                    )
                    .await
                {
                    Err(err) => Err(format!("Model switch failed: {err}")),
                    Ok(()) => {
                        let result = if let Some(effort) = effort {
                            self.backend
                                .chat_run_command(
                                    self.state.folder.clone(),
                                    sid.to_owned(),
                                    "thinking".into(),
                                    json!({ "level": thinking_label(effort) }),
                                )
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
                    .chat_set_agent(folder, sid.to_owned(), agent)
                    .await
                    .map(|()| format!("Persona: {}", name.unwrap_or("Default")))
                    .map_err(|err| format!("Persona switch failed: {err}"))
            }
            ModelChoice::Tier(tier, _) => {
                let label = tier_label(tier);
                self.backend
                    .chat_run_command(
                        folder,
                        sid.to_owned(),
                        "tier".into(),
                        json!({ "tier": label }),
                    )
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
        let tree = match self.backend.chat_tree(sid).await {
            Ok(Some(t)) => t,
            _ => self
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
            selected,
        });
    }

    pub(super) async fn open_settings_overlay(&mut self, tab: usize) {
        self.reload_settings().await;
        self.overlay = Some(Overlay::Settings(Box::new(SettingsModal {
            tab,
            selected: 0,
            edit_prompt: None,
        })));
    }

    pub(super) async fn open_sessions_overlay(&mut self) {
        self.state.sessions = self
            .backend
            .session_index_refresh(self.state.folder.clone())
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
        self.overlay = Some(Overlay::Providers {
            selected: 0,
            login: None,
            key_prompt: None,
        });
    }

    /// Rereads providers, the model catalog and cached usage; never asks a
    /// provider for a fresh usage report.
    pub(super) async fn reload_providers(&mut self) {
        let folder = self.state.folder.clone();
        self.state.providers = self.backend.axo_providers(Some(folder.clone())).await.ok();
        self.state.catalog = self.backend.chat_models(folder).await.ok();
        let _ = self.read_cached_usage().await;
    }

    /// Asks every usage-reporting provider on the host for a fresh report, then
    /// rereads the cache even after partial failure. Failures go to an error
    /// toast naming the failed provider IDs; returns whether everything succeeded.
    pub(super) async fn refresh_usage(&mut self) -> bool {
        let mut failures = Vec::new();
        match self.backend.axo_usage_refresh().await {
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
        self.state.usage = self.backend.axo_usage().await?;
        Ok(())
    }
}
