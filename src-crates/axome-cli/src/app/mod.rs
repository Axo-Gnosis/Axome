//! Interactive fullscreen TUI event loop and session lifecycle.

mod clipboard;
mod commands;
mod drawer;
mod input;
mod inspector;
mod overlays;
mod prefs;
mod preview;
mod render;
mod settings;
mod shell;

use std::path::Path;
use std::time::{Duration, Instant};

use crate::launch::LaunchOptions;
use anyhow::{Context, Result};
use axome_protocol::{
    axo::AxoLoginStatus,
    chat::{ChatEvent, ChatHandoffOutcome, ChatModelCatalog, ChatPart},
};
use crossterm::event::EventStream;
use futures_util::StreamExt;

use crate::backend::{Backend, ChatSubscription, HostNotice, HostNotices};
use crate::composer::{scan_folder_files, CompletionContext, Composer};
use crate::images::{
    prepare_image_base64, prepare_image_file, ImageSource, ImageStore, PreparedImage,
};
use crate::overlays::{ActiveLogin, Overlay};
use crate::state::AppState;
use crate::stipple::STIPPLE_FRAME_MS;
use crate::terminal::FullscreenTerminal;
use crate::theme::Palette;
use inspector::InspectorReads;
use prefs::CliPrefs;

pub struct InteractiveOptions {
    pub folder: String,
    pub initial_prompt: Option<String>,
    pub launch: LaunchOptions,
}

struct FolderData {
    folder: String,
    catalog: Option<ChatModelCatalog>,
    settings: Option<axome_protocol::settings::EffectiveSettingsPayload>,
    nix: Option<axome_protocol::nix_env::NixDetection>,
    git_brief: Option<axome_protocol::git::GitBrief>,
    bank: Option<String>,
    notes: Vec<axome_protocol::notes::Note>,
    files: Vec<String>,
}

impl FolderData {
    async fn load(backend: &Backend, folder: String) -> Self {
        let scan = folder.clone();
        let (catalog, settings, nix, git_brief, bank, notes, files) = tokio::join!(
            backend.in_folder(&folder, async |c, folder| c.chat_models(folder).await),
            backend.in_folder(&folder, async |c, folder| c
                .settings_get_effective(Some(folder))
                .await),
            backend.in_folder(&folder, async |c, folder| c.nix_detect(folder).await),
            backend.in_folder(&folder, async |c, folder| c.git_get_brief(folder).await),
            backend.in_folder(&folder, async |c, folder| c.memory_folder(folder).await),
            backend.in_folder(&folder, async |c, folder| c.notes_list(folder).await),
            tokio::task::spawn_blocking(move || scan_folder_files(Path::new(&scan), 4000)),
        );
        Self {
            folder,
            catalog: catalog.ok(),
            settings: settings.ok(),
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
    term: FullscreenTerminal,
    palette: Palette,
    images: ImageStore,
    image_tx: tokio::sync::mpsc::UnboundedSender<(String, Option<PreparedImage>)>,
    image_rx: tokio::sync::mpsc::UnboundedReceiver<(String, Option<PreparedImage>)>,
    state: AppState,
    composer: Composer,
    overlay: Option<Overlay>,
    chat_sub: Option<ChatSubscription>,
    child_sub: Option<ChatSubscription>,
    /// The attached chat whose stream closed under us, until the list shows
    /// whether it was marked Done (normal) or something else ended it.
    closed_chat: Option<String>,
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
    let prefs = CliPrefs::load(backend.config_dir());
    let mut palette = Palette::with_mode(prefs.theme);
    if prefs.folder_colors {
        palette.set_folder_tone(Some(&opts.folder));
    }
    let images = ImageStore::new(palette.caps.color_depth, prefs.show_images);
    let (image_tx, image_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut state = AppState::new(opts.folder);
    state.show_images = prefs.show_images;
    state.images_supported = images.supported();
    state.folder_colors = prefs.folder_colors;
    let mut app = App {
        backend,
        term,
        palette,
        images,
        image_tx,
        image_rx,
        state,
        composer: Composer::new(),
        overlay: None,
        chat_sub: None,
        child_sub: None,
        closed_chat: None,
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

    let mut host_events = backend.subscribe_host_events().await?;
    app.bootstrap(opts.launch, opts.initial_prompt, &mut host_events)
        .await?;
    app.paint();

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
                        // The attached chat can notice a quit before the event stream does.
                        if backend.client.closed_by_quit() {
                            return Err(crate::backend::ServiceQuit.into());
                        }
                        app.closed_chat = app.state.session_id().map(str::to_owned);
                        app.drop_chat();
                        app.state.set_toast(format!("Session closed: {message}"), true);
                        // Done persists before eviction, but ChatsChanged may arrive
                        // after the stream closes. Check the list now.
                        app.refresh_chats().await;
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
            notice = host_events.recv() => {
                app.handle_host_notice(notice.context("Axome service event stream closed")?).await;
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
    async fn bootstrap(
        &mut self,
        launch: LaunchOptions,
        prompt: Option<String>,
        notices: &mut HostNotices,
    ) -> Result<()> {
        let backend = self.backend;
        let folder = self.state.folder.clone();
        backend.set_folder(&folder, None).await?;
        self.state.chats = if launch.reads_list() {
            crate::launch::settled_chats(backend, &folder, notices).await?
        } else {
            backend.chats().await.unwrap_or_default()
        };
        let (data, usage, status) = tokio::join!(
            FolderData::load(backend, folder),
            backend.call(async |c| c.axo_usage().await),
            backend.call(async |c| c.memory_status().await),
        );
        self.install_folder(data);
        self.state.usage = usage.unwrap_or_default();
        self.state.memory_status = status.ok();

        let id = match launch.target(&self.state.chats, &self.state.folder) {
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
                    return Ok(());
                };
                match launch.create(backend, &self.state.folder, catalog).await {
                    Ok(id) => id,
                    Err(err) => {
                        self.state
                            .set_toast(format!("Failed to create chat: {err}"), true);
                        return Ok(());
                    }
                }
            }
        };
        if let Err(err) = self
            .open_session(
                self.state.folder.clone(),
                id.clone(),
                launch.resume.is_some(),
            )
            .await
        {
            self.state.set_toast(format!("Attach failed: {err}"), true);
        } else if let Err(err) = launch
            .setup(
                backend,
                &self.state.folder,
                &id,
                prompt
                    .map(|text| ChatPart::Text { text })
                    .into_iter()
                    .collect(),
                false,
            )
            .await
        {
            self.state.set_toast(format!("Setup failed: {err}"), true);
        }
        Ok(())
    }

    fn install_folder(&mut self, data: FolderData) {
        self.state.folder = data.folder;
        self.palette.set_folder_tone(
            self.state
                .folder_colors
                .then_some(self.state.folder.as_str()),
        );
        self.state.catalog = data.catalog;
        self.state.settings = data.settings;
        self.state.nix = data.nix;
        self.state.git_brief = data.git_brief;
        self.state.memory_bank = data.bank;
        self.state.notes = data.notes;
        self.composer.folder_files = data.files;
        self.state.providers = None;
        self.state.extensions = None;
        self.state.worktrees = None;
    }

    async fn switch_folder(&mut self, folder: String, existing: Option<String>) -> Result<()> {
        if folder == self.state.folder {
            if let Some(id) = existing {
                return self.attach_session(id).await;
            }
            return self.new_chat(Vec::new()).await;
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
        self.backend
            .set_folder(&data.folder, Some(&self.state.folder))
            .await?;
        self.state.close_chat();
        self.install_folder(data);
        self.install_session(snapshot, sub).await;
        Ok(())
    }

    /// Creates and attaches a fresh session, then sends `parts` as its first message
    /// (none when empty).
    async fn new_chat(&mut self, parts: Vec<ChatPart>) -> Result<()> {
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
            .in_folder(&self.state.folder, async |c, folder| {
                c.git_get_brief(folder).await
            })
            .await
            .ok();
        launch
            .setup(self.backend, &self.state.folder, &id, parts, false)
            .await
    }

    /// Detaches from the open chat and clears its view.
    fn drop_chat(&mut self) {
        self.chat_sub = None;
        self.child_sub = None;
        self.state.close_chat();
        self.refresh_tree();
        self.invalidate_completions();
    }

    /// The open chat was marked Done, here or elsewhere: leave it and start fresh.
    pub(super) async fn leave_done_chat(&mut self) {
        self.closed_chat = None;
        self.drop_chat();
        match self.new_chat(Vec::new()).await {
            Ok(()) => self
                .state
                .set_toast("Chat marked Done. Started a new chat.", false),
            Err(err) => self
                .state
                .set_toast(format!("Chat marked Done. New chat failed: {err}"), true),
        }
    }

    async fn open_session(&mut self, folder: String, id: String, resume: bool) -> Result<()> {
        if resume {
            self.backend.resume(&folder, &id).await?;
        }
        self.switch_folder(folder, Some(id)).await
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
        self.closed_chat = None;
        if self.state.session_id() != Some(&snapshot.session_id) {
            self.child_sub = None;
            self.images.clear_resident();
            self.invalidate_completions();
        }
        self.state.install_chat(snapshot);
        self.refresh_tree();
        self.chat_sub = Some(sub);
        self.mark_open_chat_seen().await;
        self.sync_title();
        self.state.show_pending_plan();
        self.read_inspector(InspectorReads::attach(self.state.drawer.visible()))
            .await;
    }

    async fn reload_settings(&mut self) {
        let folder = &self.state.folder;
        let settings = self.backend.in_folder(folder, async |c, folder| {
            c.settings_get_effective(Some(folder)).await
        });
        let catalog = self
            .backend
            .in_folder(folder, async |c, folder| c.chat_models(folder).await);
        self.state.settings = settings.await.ok();
        self.state.catalog = catalog.await.ok();
    }

    async fn handle_chat_event(&mut self, ev: ChatEvent) {
        if let ChatEvent::HandedOff {
            session_id,
            outcome,
        } = ev
        {
            return self.follow_handoff(session_id, outcome).await;
        }
        let reshaped = matches!(ev, ChatEvent::Entry { .. } | ChatEvent::Snapshot { .. });
        let changed = self.state.apply_chat_event(ev);
        if reshaped {
            self.refresh_tree();
        }
        if changed.review {
            self.state.show_pending_plan();
        }
        self.read_inspector(InspectorReads::invalidated(
            changed,
            self.state.drawer.visible(),
        ))
        .await;
        if changed.title {
            self.sync_title();
        }
    }

    /// The open chat moved to another backend: attach the new session the server opened.
    async fn follow_handoff(&mut self, session_id: String, outcome: ChatHandoffOutcome) {
        let note = match outcome {
            ChatHandoffOutcome::EmptySwap => "Switched backend in a fresh session.",
            ChatHandoffOutcome::FullHistory => "Handed off to a new session with the full history.",
            ChatHandoffOutcome::Summarized => {
                "Handed off to a new session with a summary of earlier turns."
            }
            ChatHandoffOutcome::Excerpt => {
                "Handed off to a new session with recent turns only (summary failed)."
            }
        };
        match self.attach_session(session_id).await {
            Ok(()) => self.state.set_toast(note, false),
            Err(err) => self
                .state
                .set_toast(format!("Attach handed-off session failed: {err}"), true),
        }
    }

    /// Re-flattens an open Session Tree against the current active branch.
    fn refresh_tree(&mut self) {
        if let Some(overlay) = self.overlay.as_mut() {
            overlay.refresh_tree(&self.state);
        }
    }

    /// Writes the session title to the terminal; untitled or closed sessions keep the last one.
    pub(super) fn sync_title(&mut self) {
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
        let (backend, folder) = (self.backend, self.state.folder.as_str());
        match notice {
            HostNotice::ModelsChanged => {
                let catalog =
                    backend.in_folder(folder, async |c, folder| c.chat_models(folder).await);
                self.state.catalog = catalog.await.ok();
            }
            HostNotice::UsageChanged => {
                if let Ok(u) = backend.call(async |c| c.axo_usage().await).await {
                    self.state.usage = u;
                }
            }
            HostNotice::ExtensionsChanged => {
                let extensions = backend.in_folder(folder, async |c, folder| {
                    c.axo_extensions_get(Some(folder)).await
                });
                self.state.extensions = extensions.await.ok();
            }
            HostNotice::ChatsChanged => self.refresh_chats().await,
            HostNotice::NotesChanged => {
                let notes = backend.in_folder(folder, async |c, folder| c.notes_list(folder).await);
                if let Ok(notes) = notes.await {
                    self.state.notes = notes;
                }
            }
            HostNotice::NixChanged => {
                let nix = backend.in_folder(folder, async |c, folder| c.nix_detect(folder).await);
                self.state.nix = nix.await.ok();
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
            HostNotice::Resync => {
                use HostNotice::*;
                for notice in [
                    ChatsChanged,
                    SettingsChanged,
                    ModelsChanged,
                    UsageChanged,
                    ExtensionsChanged,
                    NotesChanged,
                    NixChanged,
                ] {
                    Box::pin(self.handle_host_notice(notice)).await;
                }
            }
        }
    }

    async fn mark_open_chat_seen(&mut self) {
        let Some(id) = self.state.session_id() else {
            return;
        };
        let run_id = self
            .state
            .chats
            .iter()
            .find(|row| row.session_id == id)
            .and_then(|row| row.unseen_run_id.clone());
        let Some(run_id) = run_id else {
            return;
        };
        let id = id.to_owned();
        if let Err(err) = self
            .backend
            .call(async |c| c.chat_seen(id, run_id).await)
            .await
        {
            self.state
                .set_toast(format!("Could not mark chat seen: {err}"), true);
        }
    }

    /// Re-reads the chat list, then applies the desktop's rules to the open chat:
    /// an unseen row on screen counts as seen, and a chat whose stream closed
    /// because it was marked Done is left normally.
    async fn refresh_chats(&mut self) {
        let Ok(chats) = self.backend.chats().await else {
            return;
        };
        let done = self
            .closed_chat
            .as_deref()
            .is_some_and(|id| chats.iter().any(|row| row.session_id == id && row.done));
        self.state.chats = chats;
        self.mark_open_chat_seen().await;
        if done {
            self.leave_done_chat().await;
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

        if let Some(login_id) = self.pending_login().map(|login| login.login_id.clone()) {
            let status = self
                .backend
                .call(async |c| c.axo_login_status(login_id).await);
            if let Ok(status) = status.await {
                if let Some(active) = self.pending_login() {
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

    /// The Providers login the tick polls, if one is still pending.
    fn pending_login(&mut self) -> Option<&mut ActiveLogin> {
        match self.overlay.as_mut()? {
            Overlay::Providers(sheet) => sheet.pending_login(),
            _ => None,
        }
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
            let texts = vec![text.clone()];
            let matches = self
                .backend
                .in_folder(&self.state.folder, async |c, folder| {
                    c.chat_keyword_matches(folder, sid, texts).await
                });
            if let Ok(mut matches) = matches.await {
                self.composer.keywords = matches.pop().unwrap_or_default();
            }
        }
        if cursor != text.len() {
            self.composer.ghost = None;
            return;
        }
        let suggestion = self
            .backend
            .call(async |c| c.predict_complete(text, String::new()).await);
        if let Ok(Some(sug)) = suggestion.await {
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
                        let _ = tx.send((key.into_owned(), prepared));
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
                    let client = self.backend.client.clone();
                    let folder = self.state.folder.clone();
                    tokio::spawn(async move {
                        let prepared = match client.chat_resolve_link(folder, session_id, url).await
                        {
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
        let toolbox = self.state.chat.as_ref().map(|c| &c.toolbox);
        let ctx = CompletionContext {
            commands,
            catalog: self.state.catalog.as_ref(),
            settings: &self.state.effective_settings().axo,
            toolbox,
            folder_chats: self.state.folder_chats().collect(),
            notes: &self.state.notes,
            running: self.state.is_running(),
            models: self.state.models().collect(),
            thinking: self
                .state
                .selected_model()
                .map_or(&[], |sel| self.state.thinking_levels(sel)),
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
