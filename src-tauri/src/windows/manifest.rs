use super::{LiveWindowRecord, WindowCoordinatorService};
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};
use tauri::{
    AppHandle, PhysicalPosition, PhysicalSize, WebviewWindow, WebviewWindowBuilder, WindowEvent,
    Wry,
};

const MANIFEST_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WindowBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WindowManifestEntry {
    pub label: String,
    pub bounds: Option<WindowBounds>,
    pub maximized: bool,
    pub focus_order: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WindowManifest {
    #[serde(default = "default_manifest_version")]
    pub version: u32,
    #[serde(default)]
    pub windows: Vec<WindowManifestEntry>,
}

const fn default_manifest_version() -> u32 {
    MANIFEST_VERSION
}

impl Default for WindowManifest {
    fn default() -> Self {
        Self {
            version: MANIFEST_VERSION,
            windows: Vec::new(),
        }
    }
}

impl LiveWindowRecord {
    pub(super) fn manifest_entry(&self) -> WindowManifestEntry {
        WindowManifestEntry {
            label: self.label.clone(),
            bounds: self.bounds.clone(),
            maximized: self.maximized,
            focus_order: self.focus_order,
        }
    }
}

impl WindowCoordinatorService {
    pub fn load_manifest(path: &Path) -> io::Result<WindowManifest> {
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("window manifest parse failed: {error}"),
                )
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(WindowManifest::default()),
            Err(error) => Err(error),
        }
    }

    pub fn save_manifest(&self, path: &Path) -> io::Result<()> {
        // Serialize the snapshot with its write: native close callbacks run concurrently.
        let _writer = self.manifest_write.lock();
        let bytes = serde_json::to_vec(&self.current_manifest())?;
        fs::create_dir_all(path.parent().expect("manifest has a desktop directory"))?;
        let temp = path.with_extension("tmp");
        fs::write(&temp, bytes)?;
        fs::rename(temp, path)
    }

    pub(super) fn current_manifest(&self) -> WindowManifest {
        let records = self.records.lock();
        let mut windows: Vec<_> = records
            .windows
            .values()
            .map(LiveWindowRecord::manifest_entry)
            .collect();
        // Tauri requests automatic exit after the final window is destroyed.
        if windows.is_empty() {
            windows.extend(records.final_window.clone());
        }
        windows.sort_by_key(|entry| entry.focus_order);
        WindowManifest {
            version: MANIFEST_VERSION,
            windows,
        }
    }

    pub(super) fn record_bounds(&self, label: &str, window: &WebviewWindow, event: &WindowEvent) {
        let minimized = window.is_minimized().unwrap_or(false);
        let maximized = window.is_maximized().unwrap_or(false);
        let mut records = self.records.lock();
        let Some(record) = records.windows.get_mut(label) else {
            return;
        };
        record.maximized = maximized;
        if minimized || maximized {
            return;
        }
        if record.bounds.is_none() {
            let (Ok(position), Ok(size)) = (window.outer_position(), window.inner_size()) else {
                return;
            };
            record.bounds = Some(WindowBounds {
                x: position.x,
                y: position.y,
                width: size.width,
                height: size.height,
            });
        }
        if let Some(bounds) = record.bounds.as_mut() {
            match event {
                WindowEvent::Moved(pos) => {
                    bounds.x = pos.x;
                    bounds.y = pos.y;
                }
                WindowEvent::Resized(size) => {
                    bounds.width = size.width;
                    bounds.height = size.height;
                }
                _ => {}
            }
        }
    }
}

pub(super) fn restore_bounds<'a>(
    app: &AppHandle,
    mut builder: WebviewWindowBuilder<'a, Wry, AppHandle>,
    bounds: Option<&WindowBounds>,
) -> (
    WebviewWindowBuilder<'a, Wry, AppHandle>,
    Option<WindowBounds>,
) {
    let mut valid_bounds = None;
    if let Some((bounds, monitor)) = bounds
        .and_then(|bounds| bounds_intersect_monitor(app, bounds).map(|monitor| (bounds, monitor)))
    {
        let mon_pos = monitor.position();
        let mon_size = monitor.size();
        let width = bounds.width.min(mon_size.width);
        let height = bounds.height.min(mon_size.height);
        let x = bounds
            .x
            .clamp(mon_pos.x, mon_pos.x + mon_size.width as i32 - width as i32);
        let y = bounds.y.clamp(
            mon_pos.y,
            mon_pos.y + mon_size.height as i32 - height as i32,
        );
        let sf = monitor.scale_factor();
        builder = builder
            .position(x as f64 / sf, y as f64 / sf)
            .inner_size(width as f64 / sf, height as f64 / sf);
        valid_bounds = Some(WindowBounds {
            x,
            y,
            width,
            height,
        });
    } else {
        builder = builder.inner_size(1200.0, 800.0);
    }
    (builder, valid_bounds)
}

fn bounds_intersect_monitor(
    app: &tauri::AppHandle,
    bounds: &WindowBounds,
) -> Option<tauri::Monitor> {
    app.available_monitors()
        .ok()?
        .into_iter()
        .find(|monitor| bounds_intersect_rect(bounds, monitor.position(), monitor.size()))
}

fn bounds_intersect_rect(
    bounds: &WindowBounds,
    position: &PhysicalPosition<i32>,
    size: &PhysicalSize<u32>,
) -> bool {
    let left = i64::from(bounds.x);
    let top = i64::from(bounds.y);
    let right = left + i64::from(bounds.width);
    let bottom = top + i64::from(bounds.height);
    let monitor_left = i64::from(position.x);
    let monitor_top = i64::from(position.y);
    let monitor_right = monitor_left + i64::from(size.width);
    let monitor_bottom = monitor_top + i64::from(size.height);
    left < monitor_right && right > monitor_left && top < monitor_bottom && bottom > monitor_top
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_manifest_defaults_but_invalid_data_and_io_errors_propagate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("windows.json");
        let manifest = WindowCoordinatorService::load_manifest(&path).unwrap();
        assert!(manifest.windows.is_empty());
        assert_eq!(manifest.version, MANIFEST_VERSION);

        fs::write(&path, "invalid JSON").unwrap();
        let error = WindowCoordinatorService::load_manifest(&path).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(WindowCoordinatorService::load_manifest(dir.path()).is_err());
    }

    #[test]
    fn test_bounds_intersection_monitor_fallback() {
        let position = PhysicalPosition::new(0, 0);
        let size = PhysicalSize::new(1920, 1080);
        let visible = WindowBounds {
            x: 100,
            y: 100,
            width: 800,
            height: 600,
        };
        let offscreen = WindowBounds {
            x: 2500,
            y: 100,
            width: 800,
            height: 600,
        };

        assert!(bounds_intersect_rect(&visible, &position, &size));
        assert!(!bounds_intersect_rect(&offscreen, &position, &size));
    }
}
