//! Interactive fullscreen TUI event loop and session lifecycle.

mod clipboard;
mod commands;
mod drawer;
mod input;
mod inspector;
mod overlays;
mod preview;
mod render;
mod settings;
mod shell;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::launch::LaunchOptions;
use crate::markdown::MarkdownRenderer;
use anyhow::{Context, Result};
use axome_protocol::{
    axo::AxoLoginStatus,
    chat::{ChatEvent, ChatModelCatalog},
};
use crossterm::event::EventStream;
use futures_util::StreamExt;

use crate::backend::{Backend, ChatSubscription, HostNotice};
use crate::composer::{scan_project_files, CompletionContext, Composer};
use crate::images::{
    prepare_image_base64, prepare_image_file, ImageSource, ImageStore, PreparedImage,
};
use crate::overlays::{resolve_model_roles, Overlay};
use crate::state::{AppState, DrawerKind};
use crate::stipple::STIPPLE_FRAME_MS;
use crate::terminal::FullscreenTerminal;
use crate::theme::{load_cli_prefs, Palette};

pub struct InteractiveOptions {
    pub folder: String,
    pub config_dir: Option<PathBuf>,
    pub initial_prompt: Option<String>,
    pub launch: LaunchOptions,
}

struct FolderData {
    folder: String,
    catalog: Option<ChatModelCatalog>,
    settings: Option<axome_protocol::settings::EffectiveSettingsPayload>,
    sessions: Option<axome_protocol::session::SessionIndexSnapshot>,
    nix: Option<axome_protocol::nix_env::NixDetection>,
    git_brief: Option<axome_protocol::git::GitBrief>,
    bank: Option<String>,
    notes: Vec<axome_protocol::notes::Note>,
    files: Vec<String>,
}

impl FolderData {
    async fn load(backend: &Backend, folder: String) -> Self {
        let scan = folder.clone();
        let (catalog, settings, sessions, nix, git_brief, bank, notes, files) = tokio::join!(
            backend.chat_models(folder.clone()),
            backend.settings_get_effective(Some(folder.clone())),
            backend.session_index_get(folder.clone()),
            backend.nix_detect(folder.clone()),
            backend.git_get_brief(folder.clone()),
            backend.memory_folder(folder.clone()),
            backend.notes_list(folder.clone()),
            tokio::task::spawn_blocking(move || scan_project_files(Path::new(&scan), 4000)),
        );
        Self {
            folder,
            catalog: catalog.ok(),
            settings: settings.ok(),
            sessions: sessions.ok(),
            nix: nix.ok(),
            git_brief: git_brief.ok(),
            bank: bank.ok().flatten(),
            notes: notes.unwrap_or_default(),
            files: files.unwrap_or_default(),
        }
    }
}

async fn open_or_create(
    existing: Option<String>,
    create: impl std::future::Future<Output = Result<String>>,
) -> Result<String> {
    match existing {
        Some(id) => Ok(id),
        None => create.await,
    }
}

struct App<'a> {
    backend: &'a Backend,
    config_dir: Option<PathBuf>,
    term: FullscreenTerminal,
    palette: Palette,
    rich: MarkdownRenderer,
    images: ImageStore,
    image_tx: tokio::sync::mpsc::UnboundedSender<(String, Option<PreparedImage>)>,
    image_rx: tokio::sync::mpsc::UnboundedReceiver<(String, Option<PreparedImage>)>,
    state: AppState,
    composer: Composer,
    overlay: Option<Overlay>,
    chat_sub: Option<ChatSubscription>,
    child_sub: Option<ChatSubscription>,
    active_shell: Option<shell::ActiveShell>,
    should_quit: bool,
    last_predict_rev: u64,
    transcript_top_row: usize,
    transcript_height: usize,
    transcript_width: usize,
    composer_start_row: usize,
    composer_height: usize,
    stipple_epoch: Instant,
    stipple_rows: usize,
}

pub async fn run_interactive(backend: &Backend, opts: InteractiveOptions) -> Result<()> {
    let term = FullscreenTerminal::enter()?;
    let prefs = load_cli_prefs(opts.config_dir.as_deref());
    let mut palette = Palette::with_mode(prefs.theme);
    if prefs.project_colors {
        palette.set_project(Some(&opts.folder));
    }
    let rich = palette.markdown_renderer();
    let images = ImageStore::new(palette.caps.color_depth, prefs.show_images);
    let (image_tx, image_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut state = AppState::new(opts.folder);
    state.show_images = prefs.show_images;
    state.images_supported = images.supported();
    state.project_colors = prefs.project_colors;
    let mut app = App {
        backend,
        config_dir: opts.config_dir,
        term,
        palette,
        rich,
        images,
        image_tx,
        image_rx,
        state,
        composer: Composer::new(),
        overlay: None,
        chat_sub: None,
        child_sub: None,
        active_shell: None,
        should_quit: false,
        last_predict_rev: u64::MAX,
        transcript_top_row: 1,
        transcript_height: 16,
        transcript_width: 80,
        composer_start_row: 20,
        composer_height: 3,
        stipple_epoch: Instant::now(),
        stipple_rows: 0,
    };

    app.bootstrap(opts.launch, opts.initial_prompt).await;
    app.paint();

    let mut host_events = backend.subscribe_host_events();
    let mut term_events = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(180));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut stipple_tick = tokio::time::interval(Duration::from_millis(STIPPLE_FRAME_MS));
    stipple_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    while !app.should_quit {
        let dirty = tokio::select! {
            maybe_ev = term_events.next() => {
                match maybe_ev {
                    Some(Ok(ev)) => {
                        app.handle_terminal_event(ev).await;
                        true
                    }
                    Some(Err(_)) | None => {
                        app.should_quit = true;
                        false
                    }
                }
            }
            maybe_chat = recv_opt(&mut app.chat_sub) => {
                match maybe_chat {
                    Ok(ev) => app.handle_chat_event(ev).await,
                    Err(message) => {
                        app.chat_sub = None;
                        app.child_sub = None;
                        app.state.close_chat();
                        app.invalidate_completions();
                        app.state.set_toast(format!("Session closed: {message}"), true);
                    }
                }
                true
            }
            maybe_child = recv_opt(&mut app.child_sub) => {
                match maybe_child {
                    Ok(ev) => app.state.apply_child_event(ev),
                    Err(message) => {
                        app.child_sub = None;
                        app.state.close_child();
                        app.state.set_toast(format!("Child session closed: {message}"), true);
                    }
                }
                true
            }
            Ok(notice) = host_events.recv() => {
                app.handle_host_notice(notice).await;
                true
            }
            maybe_shell = shell::recv_shell(&mut app.active_shell) => {
                match maybe_shell {
                    Some(ev) => app.handle_shell_event(ev),
                    None => app.active_shell = None,
                }
                true
            }
            Some((key, prepared)) = app.image_rx.recv() => {
                app.images.install_prepared(key, prepared);
                true
            }
            _ = tick.tick() => {
                app.handle_tick().await
            }
            _ = stipple_tick.tick(), if app.stipple_animating() => {
                true
            }
        };

        if dirty && !app.should_quit {
            app.maybe_refresh_predict().await;
            app.paint();
        }
    }

    Ok(())
}

async fn recv_opt(sub: &mut Option<ChatSubscription>) -> Result<ChatEvent, String> {
    let Some(sub) = sub else {
        return std::future::pending().await;
    };
    match sub.events.recv().await {
        Some(ChatEvent::Closed { message, .. }) => Err(message),
        Some(event) => Ok(event),
        None => Err("event stream ended".into()),
    }
}

impl App<'_> {
    async fn bootstrap(&mut self, launch: LaunchOptions, prompt: Option<String>) {
        let backend = self.backend;
        let folder = self.state.folder.clone();
        let (data, usage, status, ()) = tokio::join!(
            FolderData::load(backend, folder),
            backend.axo_usage(),
            backend.memory_status(),
            self.touch_project(),
        );
        self.install_folder(data);
        self.state.usage = usage.unwrap_or_default();
        self.state.memory_status = status.ok();

        let id = match launch.target(self.state.sessions.as_ref()) {
            Some(id) => id,
            None => {
                let Some(catalog) = self
                    .state
                    .catalog
                    .as_ref()
                    .filter(|catalog| launch.model(catalog).is_some())
                else {
                    self.open_providers_overlay().await;
                    self.state.set_toast(
                        "No configured model found. Set an API key or log in with OAuth.",
                        false,
                    );
                    return;
                };
                match launch.create(backend, &self.state.folder, catalog).await {
                    Ok(id) => id,
                    Err(err) => {
                        self.state
                            .set_toast(format!("Failed to create chat: {err}"), true);
                        return;
                    }
                }
            }
        };
        if let Err(err) = self.attach_session(id.clone()).await {
            self.state.set_toast(format!("Attach failed: {err}"), true);
        } else if let Err(err) = launch
            .setup(backend, &self.state.folder, &id, prompt, false)
            .await
        {
            self.state.set_toast(format!("Setup failed: {err}"), true);
        }
    }

    fn install_folder(&mut self, data: FolderData) {
        self.state.folder = data.folder;
        self.palette.set_project(
            self.state
                .project_colors
                .then_some(self.state.folder.as_str()),
        );
        self.rich = self.palette.markdown_renderer();
        self.state.catalog = data.catalog;
        self.state.settings = data.settings;
        self.state.sessions = data.sessions;
        self.state.nix = data.nix;
        self.state.git_brief = data.git_brief;
        self.state.memory_bank = data.bank;
        self.state.notes = data.notes;
        self.composer.project_files = data.files;
        self.state.providers = None;
        self.state.extensions = None;
        self.state.worktrees = None;
    }

    async fn touch_project(&mut self) {
        let projects = match self.backend.project_touch(self.state.folder.clone()).await {
            Ok(projects) => projects,
            Err(_) => match self.backend.projects_list().await {
                Ok(projects) => projects,
                Err(_) => return,
            },
        };
        self.state.saved_projects = projects;
    }

    async fn switch_folder(&mut self, folder: String, existing: Option<String>) -> Result<()> {
        if folder == self.state.folder {
            if let Some(id) = existing {
                return self.attach_session(id).await;
            }
            return self.new_chat(None).await;
        }
        let data = FolderData::load(self.backend, folder).await;
        let id = open_or_create(existing, async {
            LaunchOptions::default()
                .create(
                    self.backend,
                    &data.folder,
                    data.catalog.as_ref().context("Model catalog unavailable")?,
                )
                .await
        })
        .await?;
        let (snapshot, sub) = self.backend.chat_attach(data.folder.clone(), id).await?;
        self.state.close_chat();
        self.install_folder(data);
        self.install_session(snapshot, sub).await;
        self.touch_project().await;
        Ok(())
    }

    async fn new_chat(&mut self, prompt: Option<String>) -> Result<()> {
        let launch = LaunchOptions::default();
        let id = launch
            .create(
                self.backend,
                &self.state.folder,
                self.state
                    .catalog
                    .as_ref()
                    .context("Model catalog unavailable")?,
            )
            .await?;
        self.attach_session(id.clone()).await?;
        self.state.git_brief = self
            .backend
            .git_get_brief(self.state.folder.clone())
            .await
            .ok();
        launch
            .setup(self.backend, &self.state.folder, &id, prompt, false)
            .await
    }

    async fn attach_session(&mut self, session_id: String) -> Result<()> {
        let (snapshot, sub) = self
            .backend
            .chat_attach(self.state.folder.clone(), session_id)
            .await?;
        self.install_session(snapshot, sub).await;
        Ok(())
    }

    fn invalidate_completions(&mut self) {
        self.composer.ghost = None;
        self.composer.keywords.clear();
        self.composer.popup = None;
        self.last_predict_rev = u64::MAX;
    }

    async fn install_session(
        &mut self,
        snapshot: Box<axome_protocol::chat::ChatState>,
        sub: ChatSubscription,
    ) {
        if self.state.session_id() != Some(&snapshot.session_id) {
            self.child_sub = None;
            self.images.clear_resident();
            self.invalidate_completions();
        }
        self.state.install_chat(snapshot);
        self.chat_sub = Some(sub);
        self.show_pending_plan();
        let visible = self.state.drawer.open.then_some(self.state.drawer.active);
        self.refresh_reads(true, true, visible).await;
    }

    async fn reload_settings(&mut self) {
        let folder = self.state.folder.clone();
        self.state.settings = self
            .backend
            .settings_get_effective(Some(folder.clone()))
            .await
            .ok();
        self.state.catalog = self.backend.chat_models(folder).await.ok();
    }

    fn show_pending_plan(&mut self) {
        if self
            .state
            .review_draft
            .as_ref()
            .is_some_and(|draft| draft.is_plan)
        {
            self.state.drawer.open = true;
            self.state.drawer.active = DrawerKind::Plan;
            self.state.drawer.reset_selection();
        }
    }

    async fn handle_chat_event(&mut self, ev: ChatEvent) {
        let branch = matches!(ev, ChatEvent::Snapshot { .. });
        let incoming = match &ev {
            ChatEvent::Snapshot { state } => Some(&state.live),
            ChatEvent::Live { live } => Some(live.as_ref()),
            _ => None,
        };
        let mut files_changed = false;
        let mut review_changed = false;
        if let (Some(live), Some(chat)) = (incoming, &self.state.chat) {
            files_changed = chat.live.files_revision != live.files_revision;
            let old = chat.live.reviews.first();
            let new = live.reviews.first();
            review_changed = old.and_then(crate::state::review_target)
                != new.and_then(crate::state::review_target);
        }
        self.state.apply_chat_event(ev);
        if review_changed {
            self.show_pending_plan();
        }
        if branch || files_changed {
            self.refresh_reads(true, files_changed, None).await;
        }
        if review_changed && !files_changed {
            self.refresh_preview().await;
        }

        if let Some(title) = self
            .state
            .chat
            .as_ref()
            .and_then(|c| c.live.title.as_deref())
        {
            self.term.set_title(&format!("Axome CLI — {title}"));
        }
    }

    async fn handle_host_notice(&mut self, notice: HostNotice) {
        let folder = self.state.folder.clone();
        match notice {
            HostNotice::ModelsChanged => {
                self.state.catalog = self.backend.chat_models(folder).await.ok();
            }
            HostNotice::UsageChanged => {
                if let Ok(u) = self.backend.axo_usage().await {
                    self.state.usage = u;
                }
            }
            HostNotice::ExtensionsChanged => {
                self.state.extensions = self.backend.axo_extensions_get(Some(folder)).await.ok();
            }
            HostNotice::SessionsChanged => {
                self.state.sessions = self.backend.session_index_get(folder).await.ok();
            }
            HostNotice::NotesChanged => {
                if let Ok(notes) = self.backend.notes_list(folder).await {
                    self.state.notes = notes;
                }
            }
            HostNotice::NixChanged => {
                self.state.nix = self.backend.nix_detect(folder).await.ok();
            }
            HostNotice::MemoryCaptureChanged(run) => self.state.update_capture(run),
            HostNotice::ExtensionStopped { id, problem } => {
                self.state.set_toast(
                    format!("Extension '{id}' stopped: {}", problem.message),
                    true,
                );
            }
            HostNotice::SettingsChanged => {
                self.reload_settings().await;
            }
        }
    }

    async fn handle_tick(&mut self) -> bool {
        let mut dirty = self.poll_preview().await;
        self.state.tick = self.state.tick.wrapping_add(1);
        if self.state.is_running() {
            dirty = true;
        }
        if self
            .state
            .toast
            .as_ref()
            .is_some_and(|t| t.until <= std::time::Instant::now())
        {
            self.state.toast = None;
            dirty = true;
        }

        let poll_id = match &self.overlay {
            Some(Overlay::Providers {
                login: Some(active),
                ..
            }) if matches!(active.status, AxoLoginStatus::Pending { .. }) => {
                Some(active.login_id.clone())
            }
            _ => None,
        };
        if let Some(login_id) = poll_id {
            if let Ok(status) = self.backend.axo_login_status(login_id).await {
                if let Some(Overlay::Providers {
                    login: Some(active),
                    ..
                }) = self.overlay.as_mut()
                {
                    let done = matches!(status, AxoLoginStatus::Done);
                    active.status = status;
                    dirty = true;
                    if done {
                        self.reload_providers().await;
                    }
                }
            }
        }
        dirty
    }

    async fn maybe_refresh_predict(&mut self) {
        let rev = self.composer.editor.text_revision();
        if rev == self.last_predict_rev {
            return;
        }
        self.last_predict_rev = rev;

        let text = self.composer.text().to_owned();
        let cursor = self.composer.editor.cursor().min(text.len());
        if text.is_empty() || text.starts_with('/') || text.trim_start().starts_with('!') {
            self.composer.ghost = None;
            self.composer.keywords.clear();
            return;
        }
        if let Some(sid) = self.state.session_id().map(ToOwned::to_owned) {
            if let Ok(mut matches) = self
                .backend
                .chat_keyword_matches(self.state.folder.clone(), sid, vec![text.clone()])
                .await
            {
                self.composer.keywords = matches.pop().unwrap_or_default();
            }
        }
        if cursor != text.len() {
            self.composer.ghost = None;
            return;
        }
        if let Ok(Some(sug)) = self.backend.predict_complete(text, String::new()).await {
            self.composer.ghost = Some(sug.text);
        } else {
            self.composer.ghost = None;
        }
    }

    pub(super) fn spawn_pending_image_loads(&mut self) {
        let pending = self.images.take_pending_loads();
        if pending.is_empty() {
            return;
        }
        for source in pending {
            let tx = self.image_tx.clone();
            match source {
                ImageSource::Base64 { key, data } => {
                    tokio::spawn(async move {
                        let prepared =
                            tokio::task::spawn_blocking(move || prepare_image_base64(&data))
                                .await
                                .ok()
                                .flatten();
                        let _ = tx.send((key, prepared));
                    });
                }
                ImageSource::LocalPath { key, path } => {
                    tokio::spawn(async move {
                        let prepared =
                            tokio::task::spawn_blocking(move || prepare_image_file(&path))
                                .await
                                .ok()
                                .flatten();
                        let _ = tx.send((key, prepared));
                    });
                }
                ImageSource::SavedUrl {
                    key,
                    session_id,
                    url,
                } => {
                    let backend = self.backend.clone();
                    let folder = self.state.folder.clone();
                    tokio::spawn(async move {
                        let prepared =
                            match backend.chat_resolve_link(folder, session_id, url).await {
                                Ok(axome_protocol::chat::ChatLinkTarget::File {
                                    path,
                                    is_dir: false,
                                }) => tokio::task::spawn_blocking(move || {
                                    prepare_image_file(Path::new(&path))
                                })
                                .await
                                .ok()
                                .flatten(),
                                _ => None,
                            };
                        let _ = tx.send((key, prepared));
                    });
                }
            }
        }
    }

    fn refresh_composer_popup(&mut self) {
        let commands = self
            .state
            .chat
            .as_ref()
            .map(|c| c.commands.as_slice())
            .unwrap_or_default();
        let roles = resolve_model_roles(&self.state);
        let sessions = self
            .state
            .sessions
            .as_ref()
            .map(|s| s.sessions.as_slice())
            .unwrap_or(&[]);
        let toolbox = self.state.chat.as_ref().map(|c| &c.toolbox);
        let current_model = self
            .state
            .chat
            .as_ref()
            .and_then(|c| c.live.selected.model.as_deref());
        let ctx = CompletionContext {
            commands,
            catalog: self.state.catalog.as_ref(),
            roles: &roles,
            toolbox,
            sessions,
            notes: &self.state.notes,
            current_model,
            running: self.state.is_running(),
        };
        self.composer.refresh_popup(&ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn folder_target_only_creates_for_worktrees() {
        let calls = std::cell::Cell::new(0);
        let create = || async {
            calls.set(calls.get() + 1);
            Ok("new".to_owned())
        };
        assert_eq!(
            open_or_create(Some("chosen".into()), create())
                .await
                .unwrap(),
            "chosen"
        );
        assert_eq!(calls.get(), 0);
        assert_eq!(open_or_create(None, create()).await.unwrap(), "new");
        assert_eq!(calls.get(), 1);
    }
}
