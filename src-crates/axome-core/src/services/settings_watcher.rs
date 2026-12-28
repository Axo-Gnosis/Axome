use crate::events::{deliver, EventSink, HostEvent};
use crate::services::settings::{existing_watch_parent, writable_existing_target};
use crate::services::settings_resolution::resolve_effective_settings_for_folder_path;
use axome_protocol::settings::{
    is_valid_background_id, SettingsChangedEvent, SettingsDiagnostic, SettingsLayerKind,
};
use notify::{
    event::{AccessKind, AccessMode},
    EventKind, RecommendedWatcher, RecursiveMode, Watcher,
};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc,
};
use std::time::Duration;

struct FolderSettingsWatcher {
    watcher: RecommendedWatcher,
    watching_axome_dir: bool,
    directory_generation: Arc<AtomicU64>,
    registered_generation: u64,
}

struct ExternalThemeWatcher {
    target: PathBuf,
    _watcher: RecommendedWatcher,
}

pub struct SettingsWatcherService {
    dirs: crate::HostDirs,
    events: EventSink<HostEvent>,
    generation: Arc<AtomicU64>,
    on_models_file: Arc<dyn Fn() + Send + Sync>,
    on_global_settings: Arc<dyn Fn() + Send + Sync>,
    global_watcher: Mutex<Option<RecommendedWatcher>>,
    theme_external_watcher: Arc<Mutex<Option<ExternalThemeWatcher>>>,
    theme_debounce_armed: Arc<AtomicBool>,
    backgrounds_debounce_armed: Arc<AtomicBool>,
    folder_watchers: Mutex<HashMap<PathBuf, Arc<Mutex<Option<FolderSettingsWatcher>>>>>,
}

impl SettingsWatcherService {
    pub fn new(
        events: EventSink<HostEvent>,
        dirs: crate::HostDirs,
        on_models_file: Arc<dyn Fn() + Send + Sync>,
        on_global_settings: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        Self {
            events,
            dirs,
            generation: Arc::new(AtomicU64::new(0)),
            on_models_file,
            on_global_settings,
            global_watcher: Mutex::new(None),
            theme_external_watcher: Arc::new(Mutex::new(None)),
            theme_debounce_armed: Arc::new(AtomicBool::new(false)),
            backgrounds_debounce_armed: Arc::new(AtomicBool::new(false)),
            folder_watchers: Mutex::new(HashMap::new()),
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn notify(&self, layer: SettingsLayerKind, folder: Option<&Path>) {
        if matches!(layer, SettingsLayerKind::Global) {
            (self.on_global_settings)();
        }
        emit_settings_changed(&self.dirs, &self.events, &self.generation, layer, folder);
    }

    pub fn notify_theme(&self) {
        deliver(&self.events, HostEvent::ThemeChanged);
    }

    /// Watches the canonical target parent of `theme.jsonc` in its own watcher when
    /// `theme.jsonc` is a writable symlink pointing outside `~/.config/axome/` (e.g.
    /// `~/.cache/matugen/axome.jsonc`). Skips read-only targets such as `/nix/store`
    /// and never alters the primary global watcher's path table.
    pub fn sync_theme_external_watch(&self) {
        sync_theme_external_watch(
            &self.dirs,
            &self.events,
            &self.theme_external_watcher,
            &self.theme_debounce_armed,
        );
    }

    pub fn is_watching(&self, folder: &Path) -> bool {
        if !self
            .global_watcher
            .try_lock()
            .is_some_and(|slot| slot.is_some())
        {
            return false;
        }
        self.folder_watchers.lock().get(folder).is_some_and(|slot| {
            slot.try_lock().is_some_and(|watcher| {
                watcher.as_ref().is_some_and(|watcher| {
                    watcher.registered_generation
                        == watcher.directory_generation.load(Ordering::Acquire)
                })
            })
        })
    }

    pub fn watch_global(&self) -> Result<(), String> {
        let mut slot = self.global_watcher.lock();
        if slot.is_some() {
            return Ok(());
        }

        let settings_file = self.dirs.settings_path();
        let watch_path = existing_watch_parent(&settings_file)
            .ok_or_else(|| format!("No existing parent for {}", settings_file.display()))?;
        let events = Arc::clone(&self.events);
        let generation = Arc::clone(&self.generation);
        let settings_file_for_events = settings_file.clone();
        let dirs = self.dirs.clone();
        let models_file = self.dirs.models_path();
        let theme_file = self.dirs.theme_path();
        let backgrounds_dir = self.dirs.backgrounds_dir();
        let external_watcher = Arc::clone(&self.theme_external_watcher);
        let theme_debounce = Arc::clone(&self.theme_debounce_armed);
        let backgrounds_debounce = Arc::clone(&self.backgrounds_debounce_armed);
        let on_models_file = Arc::clone(&self.on_models_file);
        let on_global_settings = Arc::clone(&self.on_global_settings);

        let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let Ok(event) = res else { return };
            if event.paths.iter().any(|path| path == &models_file) {
                on_models_file();
            }
            if is_theme_event(&event, &theme_file) {
                sync_theme_external_watch(&dirs, &events, &external_watcher, &theme_debounce);
                schedule_debounced(&events, &theme_debounce, || HostEvent::ThemeChanged);
            }
            if is_backgrounds_event(&event, &backgrounds_dir) {
                schedule_debounced(&events, &backgrounds_debounce, || {
                    HostEvent::BackgroundsChanged
                });
            }
            if !event
                .paths
                .iter()
                .any(|path| is_settings_event_path(path, &settings_file_for_events))
            {
                return;
            }
            on_global_settings();
            emit_settings_changed(&dirs, &events, &generation, SettingsLayerKind::Global, None);
        })
        .map_err(|error| format!("Failed to create global settings watcher: {error}"))?;

        watcher
            .watch(&watch_path, RecursiveMode::Recursive)
            .map_err(|error| format!("Failed to watch {}: {error}", watch_path.display()))?;
        *slot = Some(watcher);
        drop(slot);
        self.sync_theme_external_watch();
        // The first watch is the service startup read of the global file.
        warn_global_diagnostics(
            &resolve_effective_settings_for_folder_path(&self.dirs, None).diagnostics,
        );
        Ok(())
    }

    pub fn watch_folder(&self, folder_path: &Path) -> Result<(), String> {
        let slot = Arc::clone(
            self.folder_watchers
                .lock()
                .entry(folder_path.to_path_buf())
                .or_default(),
        );
        let mut slot = slot.lock();
        if let Some(folder_watcher) = slot.as_mut() {
            let generation = folder_watcher.directory_generation.load(Ordering::Acquire);
            if folder_watcher.registered_generation == generation {
                return Ok(());
            }
            folder_watcher.watching_axome_dir = false;
            ensure_axome_watch(
                folder_watcher,
                &folder_path.join(crate::dirs::FOLDER_CONFIG_DIR),
            )?;
            folder_watcher.registered_generation = generation;
            return Ok(());
        }
        let folder_path = folder_path.to_path_buf();
        let axome_dir = folder_path.join(crate::dirs::FOLDER_CONFIG_DIR);

        let settings_file = crate::dirs::folder_settings_path(&folder_path);
        let events = Arc::clone(&self.events);
        let generation = Arc::clone(&self.generation);
        let settings_file_for_events = settings_file.clone();
        let folder_path_for_events = folder_path.clone();
        let directory_generation = Arc::new(AtomicU64::new(0));
        let watch_generation = Arc::clone(&directory_generation);
        let watched_dir = axome_dir.clone();
        let dirs = self.dirs.clone();

        let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let Ok(event) = res else { return };
            if event.paths.iter().any(|path| path == &watched_dir) {
                // Deletion/recreation invalidates the old inotify watch even
                // when the directory exists again before the next request.
                watch_generation.fetch_add(1, Ordering::Release);
            }
            if !event
                .paths
                .iter()
                .any(|path| is_settings_event_path(path, &settings_file_for_events))
            {
                return;
            }
            emit_settings_changed(
                &dirs,
                &events,
                &generation,
                SettingsLayerKind::Folder,
                Some(folder_path_for_events.as_path()),
            );
        })
        .map_err(|error| format!("Failed to create folder settings watcher: {error}"))?;

        watcher
            .watch(&folder_path, RecursiveMode::NonRecursive)
            .map_err(|error| format!("Failed to watch {}: {error}", folder_path.display()))?;

        let mut folder_watcher = FolderSettingsWatcher {
            watcher,
            watching_axome_dir: false,
            directory_generation,
            registered_generation: 0,
        };
        ensure_axome_watch(&mut folder_watcher, &axome_dir)?;
        *slot = Some(folder_watcher);
        Ok(())
    }

    pub fn stop(&self, folder_path: &Path) {
        let watcher = self.folder_watchers.lock().remove(folder_path);
        drop(watcher);
    }
}

fn ensure_axome_watch(watcher: &mut FolderSettingsWatcher, axome_dir: &Path) -> Result<(), String> {
    if watcher.watching_axome_dir || !axome_dir.exists() {
        return Ok(());
    }

    watcher
        .watcher
        .watch(axome_dir, RecursiveMode::NonRecursive)
        .map_err(|error| format!("Failed to watch .axome/: {error}"))?;
    watcher.watching_axome_dir = true;
    Ok(())
}

fn is_settings_event_path(path: &Path, settings_file: &Path) -> bool {
    path == settings_file || Some(path) == settings_file.parent()
}

fn is_mutating_event(kind: &EventKind) -> bool {
    matches!(
        kind,
        EventKind::Create(_)
            | EventKind::Modify(_)
            | EventKind::Remove(_)
            | EventKind::Access(AccessKind::Close(AccessMode::Write))
            | EventKind::Any
            | EventKind::Other
    )
}

fn is_theme_event(event: &notify::Event, target_file: &Path) -> bool {
    if !is_mutating_event(&event.kind) {
        return false;
    }
    event.paths.iter().any(|path| {
        path == target_file
            || (matches!(event.kind, EventKind::Remove(_))
                && Some(path.as_path()) == target_file.parent())
    })
}

fn is_backgrounds_event(event: &notify::Event, backgrounds_dir: &Path) -> bool {
    if !is_mutating_event(&event.kind) {
        return false;
    }
    event.paths.iter().any(|path| {
        path == backgrounds_dir
            || (path.parent() == Some(backgrounds_dir)
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(is_valid_background_id))
            || (matches!(event.kind, EventKind::Remove(_))
                && backgrounds_dir.parent().is_some_and(|p| path == p))
    })
}

/// Coalesces rapid filesystem events (such as truncate + write + close) into one host event.
fn schedule_debounced(
    events: &EventSink<HostEvent>,
    armed: &Arc<AtomicBool>,
    make_event: fn() -> HostEvent,
) {
    if armed.swap(true, Ordering::AcqRel) {
        return;
    }
    let events = Arc::clone(events);
    let armed = Arc::clone(armed);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(60));
        armed.store(false, Ordering::Release);
        deliver(&events, make_event());
    });
}

fn sync_theme_external_watch(
    dirs: &crate::HostDirs,
    events: &EventSink<HostEvent>,
    slot: &Arc<Mutex<Option<ExternalThemeWatcher>>>,
    debounce: &Arc<AtomicBool>,
) {
    let theme_file = dirs.theme_path();
    let desired_target = (|| -> Option<PathBuf> {
        // Read-only targets (like `/nix/store` Home Manager symlinks) never mutate in place;
        // Home Manager replaces the symlink inside `~/.config/axome/` instead.
        let resolved = writable_existing_target(&theme_file)?;
        let target_parent = resolved.parent()?;
        let watch_parent = existing_watch_parent(&theme_file)?;
        let canonical_watch = std::fs::canonicalize(&watch_parent).unwrap_or(watch_parent);
        if target_parent.starts_with(&canonical_watch) {
            return None;
        }
        Some(resolved)
    })();

    let mut guard = slot.lock();
    if guard.as_ref().map(|entry| &entry.target) == desired_target.as_ref() {
        return;
    }
    *guard = None;

    let Some(target) = desired_target else {
        return;
    };
    let Some(target_parent) = target.parent().map(Path::to_path_buf) else {
        return;
    };
    let target_for_events = target.clone();
    let events = Arc::clone(events);
    let debounce = Arc::clone(debounce);
    let Ok(mut watcher) =
        notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let Ok(event) = res else { return };
            if is_theme_event(&event, &target_for_events) {
                schedule_debounced(&events, &debounce, || HostEvent::ThemeChanged);
            }
        })
    else {
        return;
    };
    if watcher
        .watch(&target_parent, RecursiveMode::NonRecursive)
        .is_ok()
    {
        *guard = Some(ExternalThemeWatcher {
            target,
            _watcher: watcher,
        });
    }
}

/// Global settings apply with no window open, so their problems (an unknown
/// key such as a stale `remotes`, a parse error) must reach the service log.
fn warn_global_diagnostics(diagnostics: &[SettingsDiagnostic]) {
    for diagnostic in diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.layer == SettingsLayerKind::Global)
    {
        tracing::warn!(
            path = %diagnostic.path,
            pointer = %diagnostic.pointer,
            "global settings: {}",
            diagnostic.message
        );
    }
}

fn emit_settings_changed(
    dirs: &crate::HostDirs,
    events: &EventSink<HostEvent>,
    generation: &AtomicU64,
    layer: SettingsLayerKind,
    folder_path: Option<&Path>,
) {
    let generation = generation.fetch_add(1, Ordering::AcqRel) + 1;
    let diagnostics = resolve_effective_settings_for_folder_path(dirs, folder_path).diagnostics;
    if matches!(layer, SettingsLayerKind::Global) {
        warn_global_diagnostics(&diagnostics);
    }
    deliver(
        events,
        HostEvent::SettingsChanged(SettingsChangedEvent {
            layer,
            folder_path: folder_path.map(|path| path.to_string_lossy().into_owned()),
            generation,
            diagnostics,
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{CreateKind, ModifyKind, RemoveKind};

    fn event(kind: EventKind, paths: &[&str]) -> notify::Event {
        notify::Event {
            kind,
            paths: paths.iter().map(PathBuf::from).collect(),
            attrs: Default::default(),
        }
    }

    #[test]
    fn filters_background_events_to_direct_valid_files() {
        let dir = Path::new("/cfg/axome/backgrounds");
        assert!(is_backgrounds_event(
            &event(
                EventKind::Create(CreateKind::File),
                &["/cfg/axome/backgrounds/rain-ripples.html"]
            ),
            dir
        ));
        assert!(is_backgrounds_event(
            &event(
                EventKind::Modify(ModifyKind::Any),
                &["/cfg/axome/backgrounds"]
            ),
            dir
        ));
        assert!(is_backgrounds_event(
            &event(EventKind::Remove(RemoveKind::Folder), &["/cfg/axome"]),
            dir
        ));
        assert!(!is_backgrounds_event(
            &event(
                EventKind::Create(CreateKind::File),
                &["/cfg/axome/backgrounds/.hidden.html"]
            ),
            dir
        ));
        assert!(!is_backgrounds_event(
            &event(
                EventKind::Create(CreateKind::File),
                &["/cfg/axome/backgrounds/sub/nested.html"]
            ),
            dir
        ));
    }
}
