use axome_protocol::files::FilesChangedEvent;
use axome_protocol::git::GitChangedEvent;
use axome_protocol::settings::{SettingsChangedEvent, ThemeFilePayload};
use std::path::PathBuf;
use std::sync::Arc;

/// Delivery completes synchronously. Sinks must not re-enter the emitting
/// service or wait for asynchronous delivery while its state is locked.
pub type EventSink<T> = Arc<dyn Fn(T) -> Result<(), String> + Send + Sync + 'static>;

pub(crate) fn deliver(events: &EventSink<HostEvent>, event: HostEvent) {
    if let Err(error) = events(event) {
        tracing::warn!("host event delivery failed after commit: {error}");
    }
}

/// In-process host notifications; desktop audiences and IPC encoding stay in
/// the adapter. This is not a network protocol envelope.
pub enum HostEvent {
    FilesChanged(FilesChangedEvent),
    GitChanged(GitChangedEvent),
    SettingsChanged(SettingsChangedEvent),
    /// `~/.config/axome/theme.jsonc` changed on disk or through RPC.
    ThemeChanged(ThemeFilePayload),
    /// `~/.config/axome/backgrounds/` changed on disk.
    BackgroundsChanged,
    ActiveWorkChanged,
    TasksChanged(String),
    NixChanged(String),
    ChatsChanged,
    ProjectsChanged,
    NotesChanged(String),
    BrowserPresented(axome_protocol::browser::BrowserPresentedEvent),
    FileMoved {
        folder_path: PathBuf,
        old_path: PathBuf,
        new_path: PathBuf,
        replace_destination: bool,
    },
    FileDeleted(PathBuf),
    /// The model registry changed: models, providers, or credentials.
    ModelsChanged,
    /// Account usage limits changed (refresh or observed response headers).
    UsageChanged,
    /// Shared artifacts or share host state changed.
    SharesChanged,
    ExtensionsChanged,
    MemoryCaptureChanged(axome_protocol::memory::MemoryCaptureChangedEvent),
    ExtensionStopped {
        id: String,
        folder: Option<String>,
        problem: axome_protocol::axo::AxoExtensionProblem,
    },
}
