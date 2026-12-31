//! Native child-webview browser pane manager (`WebKitGTK` on Linux via Tauri 2.13).
//!
//! Each workbench `BrowserTab` maps to at most one child `Webview` attached to its parent
//! `tauri::Window`, using an isolated persistent profile directory separate from Axome's own UI
//! webview storage (`<dirs.data>/desktop/browser-webview` in release builds and
//! `<dirs.data>/desktop/browser-webview-dev` in `.debug` builds). Child webviews have zero Tauri
//! IPC capabilities (`capabilities/default.json` is scoped strictly to `"webviews": ["workbench-*"]`).

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axome_protocol::browser::{
    BrowserColorScheme, BrowserConsoleEntry, BrowserNetworkEntry, BrowserTelemetry,
    BrowserThemeSync,
};
use axome_protocol::browser_kit;
use axome_protocol::errors::ApiError;
use axome_protocol::local::HostDirs;
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use tauri::webview::{Color, NewWindowResponse, WebviewBuilder};
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, Position, Rect, Size, WebviewUrl,
    Window,
};
use url::Url;

const MAX_TELEMETRY_ENTRIES: usize = 200;
const MAX_CONSOLE_TEXT_CHARS: usize = 2000;
const MAX_CONSOLE_PER_SEC: usize = 100;
const NEW_TAB_COOLDOWN: Duration = Duration::from_millis(250);
const MAX_VIEWS_PER_WINDOW: usize = 24;

/// Injected at DocumentStart into the top frame of every browser child webview on Linux to forward
/// `console.log`/`info`/`warn`/`error`/`assert`, `window.onerror`, and `unhandledrejection` to
/// Rust via WebKit's `UserContentManager`.
#[cfg(target_os = "linux")]
const CONSOLE_CAPTURE_SCRIPT: &str = r#"(function () {
  if (window.__axomeConsoleHooked) return;
  window.__axomeConsoleHooked = true;
  function send(level, text) {
    try {
      var h = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.axomeConsole;
      if (!h) return;
      var s = String(text == null ? '' : text);
      if (s.length > 2000) s = s.slice(0, 2000) + '…';
      h.postMessage(JSON.stringify({ level: level, text: s }));
    } catch (_) {}
  }
  function fmt(arg) {
    if (typeof arg === 'string') return arg;
    if (arg instanceof Error) return arg.stack || arg.message || String(arg);
    try { return JSON.stringify(arg); } catch (_) { return String(arg); }
  }
  var levels = ['log', 'info', 'warn', 'error'];
  for (var i = 0; i < levels.length; i++) {
    (function (lvl) {
      var orig = console[lvl];
      if (typeof orig !== 'function') return;
      console[lvl] = function () {
        var parts = [];
        for (var j = 0; j < arguments.length; j++) parts.push(fmt(arguments[j]));
        send(lvl, parts.join(' '));
        return orig.apply(console, arguments);
      };
    })(levels[i]);
  }
  var origAssert = console.assert;
  if (typeof origAssert === 'function') {
    console.assert = function (cond) {
      if (!cond) {
        var parts = ['Assertion failed:'];
        for (var j = 1; j < arguments.length; j++) parts.push(fmt(arguments[j]));
        send('error', parts.join(' '));
      }
      return origAssert.apply(console, arguments);
    };
  }
  window.addEventListener('error', function (e) {
    var msg = (e && e.error && (e.error.stack || e.error.message)) || (e && e.message) || 'Uncaught error';
    send('error', msg);
  });
  window.addEventListener('unhandledrejection', function (e) {
    var r = e && e.reason;
    var msg = (r instanceof Error ? (r.stack || r.message) : fmt(r));
    send('error', 'Unhandled promise rejection: ' + msg);
  });
})();"#;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserViewBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserViewState {
    pub id: String,
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub devtools_open: bool,
    pub color_scheme: BrowserColorScheme,
    pub console_errors: usize,
    pub failed_requests: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserViewNewTabEvent {
    pub source_id: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserViewTelemetryEvent {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub console_entry: Option<BrowserConsoleEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_entry: Option<BrowserNetworkEntry>,
    #[serde(default)]
    pub cleared: bool,
    pub console_errors: usize,
    pub failed_requests: usize,
}

fn is_console_error(entry: &BrowserConsoleEntry) -> bool {
    entry.level.eq_ignore_ascii_case("error")
}

fn is_network_failure(entry: &BrowserNetworkEntry) -> bool {
    entry.failure.is_some() || entry.status.is_some_and(|s| s >= 400)
}

fn sanitize_console_entry(level: String, text: String) -> BrowserConsoleEntry {
    let clean_level = match level.to_ascii_lowercase().as_str() {
        "log" => "log",
        "info" => "info",
        "warn" => "warn",
        "error" => "error",
        "assert" => "error",
        _ => "log",
    }
    .to_owned();
    let clean_text = if text.chars().count() > MAX_CONSOLE_TEXT_CHARS {
        let mut s: String = text.chars().take(MAX_CONSOLE_TEXT_CHARS).collect();
        s.push('…');
        s
    } else {
        text
    };
    BrowserConsoleEntry {
        level: clean_level,
        text: clean_text,
    }
}

#[derive(Debug, Default)]
struct ViewTelemetry {
    console: VecDeque<BrowserConsoleEntry>,
    network: VecDeque<BrowserNetworkEntry>,
    console_errors: usize,
    failed_requests: usize,
    console_window_start: Option<Instant>,
    console_window_count: usize,
}

impl ViewTelemetry {
    fn try_push_console(&mut self, entry: BrowserConsoleEntry, now: Instant) -> bool {
        match self.console_window_start {
            Some(start) if now.saturating_duration_since(start) < Duration::from_secs(1) => {
                if self.console_window_count >= MAX_CONSOLE_PER_SEC {
                    return false;
                }
                self.console_window_count += 1;
            }
            _ => {
                self.console_window_start = Some(now);
                self.console_window_count = 1;
            }
        }
        if self.console.len() >= MAX_TELEMETRY_ENTRIES {
            if let Some(evicted) = self.console.pop_front() {
                if is_console_error(&evicted) {
                    self.console_errors = self.console_errors.saturating_sub(1);
                }
            }
        }
        if is_console_error(&entry) {
            self.console_errors += 1;
        }
        self.console.push_back(entry);
        true
    }

    fn push_network(&mut self, entry: BrowserNetworkEntry) {
        if self.network.len() >= MAX_TELEMETRY_ENTRIES {
            if let Some(evicted) = self.network.pop_front() {
                if is_network_failure(&evicted) {
                    self.failed_requests = self.failed_requests.saturating_sub(1);
                }
            }
        }
        if is_network_failure(&entry) {
            self.failed_requests += 1;
        }
        self.network.push_back(entry);
    }

    fn counts(&self) -> (usize, usize) {
        (self.console_errors, self.failed_requests)
    }

    fn snapshot(&self) -> BrowserTelemetry {
        BrowserTelemetry {
            console: self.console.iter().cloned().collect(),
            network: self.network.iter().cloned().collect(),
        }
    }

    fn clear(&mut self) {
        self.console.clear();
        self.network.clear();
        self.console_errors = 0;
        self.failed_requests = 0;
    }
}

#[derive(Debug, Clone)]
struct ViewMeta {
    url: String,
    title: String,
    loading: bool,
    can_go_back: bool,
    can_go_forward: bool,
    devtools_open: bool,
    error: Option<String>,
    last_bounds: Option<BrowserViewBounds>,
    applied_bounds: Option<BrowserViewBounds>,
    visible: bool,
}

struct BrowserViewRecord {
    webview_label: String,
    window_label: String,
    tab_id: String,
    color_scheme: Mutex<BrowserColorScheme>,
    meta: Mutex<ViewMeta>,
    telemetry: Mutex<ViewTelemetry>,
    last_new_tab: Mutex<Option<Instant>>,
}

impl BrowserViewRecord {
    fn state(&self) -> BrowserViewState {
        let meta = self.meta.lock().clone();
        let color_scheme = *self.color_scheme.lock();
        let (console_errors, failed_requests) = self.telemetry.lock().counts();
        BrowserViewState {
            id: self.tab_id.clone(),
            url: meta.url,
            title: meta.title,
            loading: meta.loading,
            can_go_back: meta.can_go_back,
            can_go_forward: meta.can_go_forward,
            devtools_open: meta.devtools_open,
            color_scheme,
            console_errors,
            failed_requests,
            error: meta.error,
        }
    }

    fn emit_state(&self, app: &AppHandle) {
        let _ = app.emit_to(
            self.window_label.as_str(),
            "browser-view-state",
            self.state(),
        );
    }

    fn emit_telemetry_delta(
        &self,
        app: &AppHandle,
        console_entry: Option<BrowserConsoleEntry>,
        network_entry: Option<BrowserNetworkEntry>,
        cleared: bool,
        console_errors: usize,
        failed_requests: usize,
    ) {
        let _ = app.emit_to(
            self.window_label.as_str(),
            "browser-view-telemetry",
            BrowserViewTelemetryEvent {
                id: self.tab_id.clone(),
                console_entry,
                network_entry,
                cleared,
                console_errors,
                failed_requests,
            },
        );
    }
}

enum ViewSlot {
    Creating {
        bounds: BrowserViewBounds,
        visible: bool,
        closed: bool,
        pending_url: Option<Url>,
        color_scheme: BrowserColorScheme,
        url: String,
    },
    Ready(Arc<BrowserViewRecord>),
}

pub struct BrowserViews {
    data_dir: PathBuf,
    theme: Arc<RwLock<BrowserThemeSync>>,
    views: Arc<Mutex<HashMap<(String, String), ViewSlot>>>,
}

impl BrowserViews {
    pub fn new(app: &AppHandle, dirs: &HostDirs) -> Self {
        let dev = app.config().identifier.ends_with(".debug");
        let dir_name = if dev {
            "browser-webview-dev"
        } else {
            "browser-webview"
        };
        Self {
            data_dir: dirs.data.join("desktop").join(dir_name),
            theme: Arc::new(RwLock::new(browser_kit::default_theme_sync())),
            views: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn get_ready(&self, window_label: &str, tab_id: &str) -> Option<Arc<BrowserViewRecord>> {
        match self
            .views
            .lock()
            .get(&(window_label.to_owned(), tab_id.to_owned()))
        {
            Some(ViewSlot::Ready(record)) => Some(Arc::clone(record)),
            _ => None,
        }
    }

    /// Tears down every child browser webview belonging to `window_label`.
    /// Called on main workbench document reload and on `WindowEvent::Destroyed`.
    pub fn close_window(&self, app: &AppHandle, window_label: &str) {
        let removed: Vec<Arc<BrowserViewRecord>> = {
            let mut map = self.views.lock();
            let keys: Vec<(String, String)> = map
                .keys()
                .filter(|(w, _)| w == window_label)
                .cloned()
                .collect();
            let mut out = Vec::new();
            for key in keys {
                if let Some(ViewSlot::Ready(record)) = map.remove(&key) {
                    out.push(record);
                }
            }
            out
        };
        for record in removed {
            if let Some(wv) = app.get_webview(&record.webview_label) {
                let _ = wv.close();
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn ensure_view(
        &self,
        window: &Window,
        tab_id: String,
        raw_url: &str,
        bounds: BrowserViewBounds,
        visible: bool,
        color_scheme: BrowserColorScheme,
        reload_if_existing: bool,
    ) -> Result<BrowserViewState, ApiError> {
        let window_label = window.label().to_owned();
        let parsed = parse_allowed_url(raw_url)?;
        let initial_url = parsed.to_string();
        let key = (window_label.clone(), tab_id.clone());

        {
            let mut map = self.views.lock();
            match map.get_mut(&key) {
                Some(ViewSlot::Ready(existing)) => {
                    let record = Arc::clone(existing);
                    drop(map);
                    self.apply_bounds_to_record(window.app_handle(), &record, bounds, visible)?;
                    if reload_if_existing && record.meta.lock().url.starts_with("file://") {
                        let _ = self.reload_view(window, &tab_id);
                    }
                    return Ok(record.state());
                }
                Some(ViewSlot::Creating {
                    bounds: slot_bounds,
                    visible: slot_visible,
                    closed,
                    pending_url,
                    color_scheme: slot_scheme,
                    url: slot_url,
                }) => {
                    *slot_bounds = bounds;
                    *slot_visible = visible;
                    *closed = false;
                    if *slot_url != initial_url {
                        *pending_url = Some(parsed);
                        *slot_url = initial_url.clone();
                    }
                    *slot_scheme = color_scheme;
                    return Ok(BrowserViewState {
                        id: tab_id,
                        url: initial_url.clone(),
                        title: String::new(),
                        loading: initial_url != "about:blank",
                        can_go_back: false,
                        can_go_forward: false,
                        devtools_open: false,
                        color_scheme,
                        console_errors: 0,
                        failed_requests: 0,
                        error: None,
                    });
                }
                None => {
                    let count = map.keys().filter(|(w, _)| w == &window_label).count();
                    if count >= MAX_VIEWS_PER_WINDOW {
                        return Err(ApiError::InvalidArgument(format!(
                            "Browser tab limit reached ({MAX_VIEWS_PER_WINDOW} active views in this window)"
                        )));
                    }
                    map.insert(
                        key.clone(),
                        ViewSlot::Creating {
                            bounds,
                            visible,
                            closed: false,
                            pending_url: None,
                            color_scheme,
                            url: initial_url.clone(),
                        },
                    );
                }
            }
        }

        let wv_label = make_webview_label(&window_label, &tab_id);
        let record = Arc::new(BrowserViewRecord {
            webview_label: wv_label.clone(),
            window_label: window_label.clone(),
            tab_id: tab_id.clone(),
            color_scheme: Mutex::new(color_scheme),
            meta: Mutex::new(ViewMeta {
                url: initial_url.clone(),
                title: String::new(),
                loading: initial_url != "about:blank",
                can_go_back: false,
                can_go_forward: false,
                devtools_open: false,
                error: None,
                last_bounds: Some(bounds),
                applied_bounds: Some(bounds),
                visible,
            }),
            telemetry: Mutex::new(ViewTelemetry::default()),
            last_new_tab: Mutex::new(None),
        });

        let bg_color = {
            let theme = self.theme.read();
            let slot = browser_kit::slot_for(&theme, color_scheme);
            slot.colors
                .get("ground")
                .and_then(|hex| parse_hex_color(hex))
                .unwrap_or(Color(19, 19, 19, 255))
        };

        let app_for_new_win = window.app_handle().clone();
        let win_for_new_win = window_label.clone();
        let tab_for_new_win = tab_id.clone();
        let rec_for_nav = Arc::clone(&record);
        let rec_for_new_win = Arc::clone(&record);
        let views_for_new_win = Arc::clone(&self.views);

        // Start on `about:blank` so Linux hooks, console capture, and kit UserScripts are installed
        // on the GTK main thread before the target URL begins loading.
        let blank_url = Url::parse("about:blank").expect("about:blank is a valid URL");
        let builder = WebviewBuilder::new(&wv_label, WebviewUrl::External(blank_url))
            .data_directory(self.data_dir.clone())
            .devtools(true)
            .background_color(bg_color)
            .on_navigation(move |target| {
                let current = rec_for_nav.meta.lock().url.clone();
                is_allowed_for_opener(&current, target)
            })
            .on_new_window(move |target_url, _features| {
                let current = rec_for_new_win.meta.lock().url.clone();
                if is_allowed_for_opener(&current, &target_url)
                    && allow_new_tab_burst(&rec_for_new_win, &views_for_new_win, &win_for_new_win)
                {
                    let _ = app_for_new_win.emit_to(
                        win_for_new_win.as_str(),
                        "browser-view-new-tab",
                        BrowserViewNewTabEvent {
                            source_id: tab_for_new_win.clone(),
                            url: target_url.to_string(),
                        },
                    );
                }
                NewWindowResponse::Deny
            });

        let pos = LogicalPosition::new(bounds.x.max(0.0), bounds.y.max(0.0));
        let size = LogicalSize::new(bounds.width.max(1.0), bounds.height.max(1.0));
        let webview = match window.add_child(builder, pos, size) {
            Ok(wv) => wv,
            Err(err) => {
                self.views.lock().remove(&key);
                return Err(ApiError::Internal(format!(
                    "Failed to create browser view: {err}"
                )));
            }
        };

        if !visible {
            let _ = webview.hide();
        }

        // Reconcile any bounds, navigation, or close calls that raced while `add_child` ran.
        let (final_bounds, final_visible, final_url) = {
            let mut map = self.views.lock();
            match map.remove(&key) {
                Some(ViewSlot::Creating {
                    bounds: b,
                    visible: v,
                    closed: false,
                    pending_url,
                    color_scheme: cs,
                    ..
                }) => {
                    *record.color_scheme.lock() = cs;
                    let url_to_load = pending_url.unwrap_or(parsed);
                    record.meta.lock().url = url_to_load.to_string();
                    map.insert(key, ViewSlot::Ready(Arc::clone(&record)));
                    (b, v, url_to_load)
                }
                _ => {
                    drop(map);
                    let _ = webview.close();
                    return Ok(record.state());
                }
            }
        };

        let _ =
            self.apply_bounds_to_record(window.app_handle(), &record, final_bounds, final_visible);

        let load_str = final_url.to_string();
        #[cfg(target_os = "linux")]
        install_linux_hooks(
            &webview,
            window.app_handle().clone(),
            Arc::clone(&record),
            Arc::clone(&self.theme),
            load_str,
        );
        #[cfg(not(target_os = "linux"))]
        if load_str != "about:blank" {
            let _ = webview.navigate(final_url);
        }

        Ok(record.state())
    }

    pub(crate) fn set_bounds(
        &self,
        window: &Window,
        tab_id: &str,
        bounds: BrowserViewBounds,
        visible: bool,
    ) -> Result<(), ApiError> {
        let key = (window.label().to_owned(), tab_id.to_owned());
        let record = {
            let mut map = self.views.lock();
            match map.get_mut(&key) {
                Some(ViewSlot::Ready(rec)) => Some(Arc::clone(rec)),
                Some(ViewSlot::Creating {
                    bounds: slot_bounds,
                    visible: slot_visible,
                    ..
                }) => {
                    *slot_bounds = bounds;
                    *slot_visible = visible;
                    return Ok(());
                }
                None => return Ok(()),
            }
        };
        if let Some(rec) = record {
            self.apply_bounds_to_record(window.app_handle(), &rec, bounds, visible)?;
        }
        Ok(())
    }

    pub(crate) fn navigate_view(
        &self,
        window: &Window,
        tab_id: &str,
        url: &str,
    ) -> Result<(), ApiError> {
        let parsed = parse_allowed_url(url)?;
        let key = (window.label().to_owned(), tab_id.to_owned());
        let record = {
            let mut map = self.views.lock();
            match map.get_mut(&key) {
                Some(ViewSlot::Ready(rec)) => Arc::clone(rec),
                Some(ViewSlot::Creating {
                    pending_url,
                    url: slot_url,
                    ..
                }) => {
                    *slot_url = parsed.to_string();
                    *pending_url = Some(parsed);
                    return Ok(());
                }
                None => {
                    return Err(ApiError::NotFound(format!(
                        "Browser view '{tab_id}' not found"
                    )))
                }
            }
        };
        let Some(webview) = window.app_handle().get_webview(&record.webview_label) else {
            return Err(ApiError::NotFound(format!(
                "Browser view '{tab_id}' not found"
            )));
        };
        // Update `meta.url` before calling `webview.navigate` so `on_navigation` knows this
        // navigation was initiated directly from Axome's address bar (allowing `file://` targets).
        {
            let mut meta = record.meta.lock();
            meta.error = None;
            meta.loading = true;
            meta.url = parsed.to_string();
        }
        record.emit_state(window.app_handle());
        webview
            .navigate(parsed)
            .map_err(|err| ApiError::Internal(format!("Navigation failed: {err}")))
    }

    pub(crate) fn go_back(&self, window: &Window, tab_id: &str) -> Result<(), ApiError> {
        let Some(record) = self.get_ready(window.label(), tab_id) else {
            return Ok(());
        };
        let Some(webview) = window.app_handle().get_webview(&record.webview_label) else {
            return Ok(());
        };
        #[cfg(target_os = "linux")]
        {
            use webkit2gtk::WebViewExt;
            let _ = webview.with_webview(|wv| {
                wv.inner().go_back();
            });
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = webview.eval("history.back()");
        }
        Ok(())
    }

    pub(crate) fn go_forward(&self, window: &Window, tab_id: &str) -> Result<(), ApiError> {
        let Some(record) = self.get_ready(window.label(), tab_id) else {
            return Ok(());
        };
        let Some(webview) = window.app_handle().get_webview(&record.webview_label) else {
            return Ok(());
        };
        #[cfg(target_os = "linux")]
        {
            use webkit2gtk::WebViewExt;
            let _ = webview.with_webview(|wv| {
                wv.inner().go_forward();
            });
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = webview.eval("history.forward()");
        }
        Ok(())
    }

    pub(crate) fn reload_view(&self, window: &Window, tab_id: &str) -> Result<(), ApiError> {
        let Some(record) = self.get_ready(window.label(), tab_id) else {
            return Ok(());
        };
        let Some(webview) = window.app_handle().get_webview(&record.webview_label) else {
            return Ok(());
        };
        {
            let mut meta = record.meta.lock();
            meta.error = None;
            meta.loading = true;
        }
        record.emit_state(window.app_handle());
        webview
            .reload()
            .map_err(|err| ApiError::Internal(format!("Reload failed: {err}")))
    }

    pub(crate) fn set_color_scheme(
        &self,
        window: &Window,
        tab_id: &str,
        scheme: BrowserColorScheme,
    ) -> Result<(), ApiError> {
        let key = (window.label().to_owned(), tab_id.to_owned());
        let record = {
            let mut map = self.views.lock();
            match map.get_mut(&key) {
                Some(ViewSlot::Ready(rec)) => Arc::clone(rec),
                Some(ViewSlot::Creating {
                    color_scheme: slot_scheme,
                    ..
                }) => {
                    *slot_scheme = scheme;
                    return Ok(());
                }
                None => return Ok(()),
            }
        };
        *record.color_scheme.lock() = scheme;
        let is_file = record.meta.lock().url.starts_with("file://");
        if let Some(webview) = window.app_handle().get_webview(&record.webview_label) {
            if is_file {
                let js = browser_kit::build_apply_script(&self.theme.read(), scheme);
                let _ = webview.eval(&js);
            } else {
                let _ = webview.eval(browser_kit::build_web_color_scheme_script(scheme));
            }
        }
        record.emit_state(window.app_handle());
        Ok(())
    }

    pub(crate) fn toggle_devtools(&self, window: &Window, tab_id: &str) -> Result<bool, ApiError> {
        let Some(record) = self.get_ready(window.label(), tab_id) else {
            return Ok(false);
        };
        let Some(webview) = window.app_handle().get_webview(&record.webview_label) else {
            return Ok(false);
        };
        let next_open = if webview.is_devtools_open() {
            webview.close_devtools();
            false
        } else {
            webview.open_devtools();
            true
        };
        record.meta.lock().devtools_open = next_open;
        record.emit_state(window.app_handle());
        Ok(next_open)
    }

    pub(crate) fn telemetry(
        &self,
        window: &Window,
        tab_id: &str,
        clear: bool,
    ) -> Result<BrowserTelemetry, ApiError> {
        let Some(record) = self.get_ready(window.label(), tab_id) else {
            return Ok(BrowserTelemetry::default());
        };
        let snapshot = {
            let mut telemetry = record.telemetry.lock();
            let snap = telemetry.snapshot();
            if clear {
                telemetry.clear();
            }
            snap
        };
        if clear {
            record.emit_telemetry_delta(window.app_handle(), None, None, true, 0, 0);
            record.emit_state(window.app_handle());
        }
        Ok(snapshot)
    }

    pub(crate) fn close_view(&self, window: &Window, tab_id: &str) -> Result<(), ApiError> {
        let key = (window.label().to_owned(), tab_id.to_owned());
        let removed = {
            let mut map = self.views.lock();
            match map.get_mut(&key) {
                Some(ViewSlot::Creating { closed, .. }) => {
                    *closed = true;
                    None
                }
                Some(ViewSlot::Ready(_)) => match map.remove(&key) {
                    Some(ViewSlot::Ready(rec)) => Some(rec),
                    _ => None,
                },
                None => None,
            }
        };
        if let Some(record) = removed {
            if let Some(webview) = window.app_handle().get_webview(&record.webview_label) {
                let _ = webview.close();
            }
        }
        Ok(())
    }

    pub(crate) fn sync_theme(&self, app: &AppHandle, theme: BrowserThemeSync) {
        let init_script: Arc<str> = Arc::from(browser_kit::build_init_script(&theme));
        *self.theme.write() = theme;
        let records: Vec<Arc<BrowserViewRecord>> = {
            let map = self.views.lock();
            map.values()
                .filter_map(|slot| match slot {
                    ViewSlot::Ready(rec) => Some(Arc::clone(rec)),
                    ViewSlot::Creating { .. } => None,
                })
                .collect()
        };
        let mut apply_cache: [Option<String>; 3] = [None, None, None];
        for record in records {
            let Some(webview) = app.get_webview(&record.webview_label) else {
                continue;
            };
            #[cfg(target_os = "linux")]
            {
                use webkit2gtk::WebViewExt;
                let script = Arc::clone(&init_script);
                let _ = webview.with_webview(move |wv| {
                    if let Some(ucm) = wv.inner().user_content_manager() {
                        refresh_linux_user_scripts(&ucm, &script);
                    }
                });
            }
            let is_file = record.meta.lock().url.starts_with("file://");
            if is_file {
                let scheme = *record.color_scheme.lock();
                let idx = match scheme {
                    BrowserColorScheme::Auto => 0,
                    BrowserColorScheme::Dark => 1,
                    BrowserColorScheme::Light => 2,
                };
                let js = apply_cache[idx].get_or_insert_with(|| {
                    browser_kit::build_apply_script(&self.theme.read(), scheme)
                });
                let _ = webview.eval(js.as_str());
            }
        }
    }

    fn apply_bounds_to_record(
        &self,
        app: &AppHandle,
        record: &BrowserViewRecord,
        bounds: BrowserViewBounds,
        visible: bool,
    ) -> Result<(), ApiError> {
        let Some(webview) = app.get_webview(&record.webview_label) else {
            return Ok(());
        };
        let (need_resize, vis_changed) = {
            let mut meta = record.meta.lock();
            let vc = meta.visible != visible;
            meta.last_bounds = Some(bounds);
            meta.visible = visible;
            let nr = visible
                && meta.applied_bounds != Some(bounds)
                && bounds.width >= 1.0
                && bounds.height >= 1.0;
            if nr {
                meta.applied_bounds = Some(bounds);
            }
            (nr, vc)
        };
        if need_resize {
            let rect = Rect {
                position: Position::Logical(LogicalPosition::new(
                    bounds.x.max(0.0),
                    bounds.y.max(0.0),
                )),
                size: Size::Logical(LogicalSize::new(
                    bounds.width.max(1.0),
                    bounds.height.max(1.0),
                )),
            };
            webview.set_bounds(rect).map_err(|err| {
                ApiError::Internal(format!("Failed to resize browser view: {err}"))
            })?;
        }
        if vis_changed {
            let res = if visible {
                webview.show()
            } else {
                webview.hide()
            };
            res.map_err(|err| {
                ApiError::Internal(format!("Failed to update browser view visibility: {err}"))
            })?;
        }
        Ok(())
    }
}

fn make_webview_label(window_label: &str, tab_id: &str) -> String {
    let win_suffix: String = window_label
        .chars()
        .rev()
        .take(8)
        .collect::<String>()
        .chars()
        .rev()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let tab_clean: String = tab_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(40)
        .collect();
    format!("browser-{win_suffix}-{tab_clean}")
}

fn is_allowed_navigation(url: &Url) -> bool {
    match url.scheme() {
        "http" | "https" | "file" => true,
        "about" => url.as_str() == "about:blank",
        _ => false,
    }
}

/// Blocks web (`http://`/`https://`) pages from navigating or opening `file://` URLs while still
/// permitting direct local-file browsing and same-scheme navigation.
fn is_allowed_for_opener(opener_url: &str, target: &Url) -> bool {
    if !is_allowed_navigation(target) {
        return false;
    }
    if target.scheme() == "file"
        && (opener_url.starts_with("http://") || opener_url.starts_with("https://"))
    {
        return false;
    }
    true
}

fn allow_new_tab_burst(
    record: &BrowserViewRecord,
    views: &Mutex<HashMap<(String, String), ViewSlot>>,
    window_label: &str,
) -> bool {
    let active_in_window = views
        .lock()
        .keys()
        .filter(|(w, _)| w == window_label)
        .count();
    if active_in_window >= MAX_VIEWS_PER_WINDOW {
        return false;
    }
    let now = Instant::now();
    let mut last = record.last_new_tab.lock();
    if let Some(prev) = *last {
        if now.saturating_duration_since(prev) < NEW_TAB_COOLDOWN {
            return false;
        }
    }
    *last = Some(now);
    true
}

/// Validates and normalizes a user- or agent-provided browser URL.
///
/// Allows `about:blank`, `http://`, `https://`, `file://`, and absolute local paths (converted to
/// `file://`). Rejects `javascript:`, `data:`, `tauri:`, `asset:`, `ipc:`, etc.
pub fn parse_allowed_url(raw: &str) -> Result<Url, ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("about:blank") {
        return Url::parse("about:blank").map_err(|err| ApiError::InvalidArgument(err.to_string()));
    }

    if trimmed.starts_with('/') {
        let (path_part, suffix) = match trimmed.find(['?', '#']) {
            Some(idx) => (&trimmed[..idx], Some(&trimmed[idx..])),
            None => (trimmed, None),
        };
        let mut url = Url::from_file_path(Path::new(path_part)).map_err(|()| {
            ApiError::InvalidArgument(format!("Invalid local file path: {trimmed}"))
        })?;
        if let Some(rest) = suffix {
            if let Some(q) = rest.strip_prefix('?') {
                let (query, frag) = match q.split_once('#') {
                    Some((q, f)) => (q, Some(f)),
                    None => (q, None),
                };
                url.set_query(Some(query));
                url.set_fragment(frag);
            } else if let Some(f) = rest.strip_prefix('#') {
                url.set_fragment(Some(f));
            }
        }
        return Ok(url);
    }

    let parsed = Url::parse(trimmed)
        .map_err(|err| ApiError::InvalidArgument(format!("Invalid URL '{trimmed}': {err}")))?;
    if !is_allowed_navigation(&parsed) {
        return Err(ApiError::InvalidArgument(format!(
            "Blocked URL scheme '{}': only http, https, file, and about:blank are allowed",
            parsed.scheme()
        )));
    }
    Ok(parsed)
}

fn parse_hex_color(hex: &str) -> Option<Color> {
    let s = hex.trim().strip_prefix('#')?;
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some(Color(r, g, b, 255))
}

#[cfg(target_os = "linux")]
fn refresh_linux_user_scripts(ucm: &webkit2gtk::UserContentManager, kit_init_script: &str) {
    use webkit2gtk::{
        UserContentInjectedFrames, UserContentManagerExt, UserScript, UserScriptInjectionTime,
    };

    ucm.remove_all_scripts();
    let console_script = UserScript::new(
        CONSOLE_CAPTURE_SCRIPT,
        UserContentInjectedFrames::TopFrame,
        UserScriptInjectionTime::Start,
        &[],
        &[],
    );
    ucm.add_script(&console_script);

    let kit_script = UserScript::new(
        kit_init_script,
        UserContentInjectedFrames::TopFrame,
        UserScriptInjectionTime::Start,
        &[],
        &[],
    );
    ucm.add_script(&kit_script);
}

#[cfg(target_os = "linux")]
fn install_linux_hooks(
    webview: &tauri::Webview,
    app: AppHandle,
    record: Arc<BrowserViewRecord>,
    theme: Arc<RwLock<BrowserThemeSync>>,
    initial_url: String,
) {
    use javascriptcore::ValueExt;
    use webkit2gtk::{
        LoadEvent, NetworkError, PolicyError, SettingsExt, URIRequestExt, URIResponseExt,
        UserContentManagerExt, WebResourceExt, WebViewExt,
    };

    let _ = webview.with_webview(move |platform_wv| {
        let inner = platform_wv.inner();

        if let Some(settings) = inner.settings() {
            settings.set_enable_developer_extras(true);
        }

        if let Some(ucm) = inner.user_content_manager() {
            ucm.register_script_message_handler("axomeConsole");
            let rec = Arc::clone(&record);
            let app_c = app.clone();
            ucm.connect_script_message_received(Some("axomeConsole"), move |_ucm, js_result| {
                let Some(val) = js_result.js_value() else {
                    return;
                };
                let raw = val.to_str();
                #[derive(Deserialize)]
                struct ConsoleMsg {
                    level: String,
                    text: String,
                }
                let Ok(msg) = serde_json::from_str::<ConsoleMsg>(raw.as_str()) else {
                    return;
                };
                let entry = sanitize_console_entry(msg.level, msg.text);
                let is_error = is_console_error(&entry);
                let pushed = {
                    let mut lock = rec.telemetry.lock();
                    if lock.try_push_console(entry.clone(), Instant::now()) {
                        Some(lock.counts())
                    } else {
                        None
                    }
                };
                let Some((ce, fr)) = pushed else {
                    return;
                };
                rec.emit_telemetry_delta(&app_c, Some(entry), None, false, ce, fr);
                if is_error {
                    rec.emit_state(&app_c);
                }
            });
            let init_js = browser_kit::build_init_script(&theme.read());
            refresh_linux_user_scripts(&ucm, &init_js);
        }

        // Track all non-`data:`/`blob:` resource loads (ignoring statusless `file://` finishes).
        {
            let rec = Arc::clone(&record);
            let app_n = app.clone();
            inner.connect_resource_load_started(move |_wv, resource, request| {
                let url = request.uri().map(|u| u.to_string()).unwrap_or_default();
                if url.is_empty() || url.starts_with("data:") || url.starts_with("blob:") {
                    return;
                }
                let method = request
                    .http_method()
                    .map(|m| m.to_string())
                    .unwrap_or_else(|| "GET".to_owned());

                let failed_flag = Arc::new(AtomicBool::new(false));
                {
                    let rec_f = Arc::clone(&rec);
                    let app_f = app_n.clone();
                    let url_f = url.clone();
                    let method_f = method.clone();
                    let flag_f = Arc::clone(&failed_flag);
                    resource.connect_failed(move |_res, err| {
                        if err.matches(NetworkError::Cancelled) {
                            return;
                        }
                        flag_f.store(true, Ordering::Release);
                        let entry = BrowserNetworkEntry {
                            method: method_f.clone(),
                            url: url_f.clone(),
                            status: None,
                            failure: Some(err.message().to_string()),
                        };
                        let (ce, fr) = {
                            let mut lock = rec_f.telemetry.lock();
                            lock.push_network(entry.clone());
                            lock.counts()
                        };
                        rec_f.emit_telemetry_delta(&app_f, None, Some(entry), false, ce, fr);
                        rec_f.emit_state(&app_f);
                    });
                }
                {
                    let rec_ok = Arc::clone(&rec);
                    let app_ok = app_n.clone();
                    let url_ok = url;
                    let method_ok = method;
                    let flag_ok = failed_flag;
                    resource.connect_finished(move |res| {
                        if flag_ok.load(Ordering::Acquire) {
                            return;
                        }
                        let raw_status = res.response().map(|r| r.status_code()).unwrap_or(0);
                        let status = (raw_status > 0 && raw_status <= u32::from(u16::MAX))
                            .then_some(raw_status as u16);
                        if status.is_none() && url_ok.starts_with("file://") {
                            return;
                        }
                        let entry = BrowserNetworkEntry {
                            method: method_ok.clone(),
                            url: url_ok.clone(),
                            status,
                            failure: None,
                        };
                        let is_err = is_network_failure(&entry);
                        let (ce, fr) = {
                            let mut lock = rec_ok.telemetry.lock();
                            lock.push_network(entry.clone());
                            lock.counts()
                        };
                        rec_ok.emit_telemetry_delta(&app_ok, None, Some(entry), false, ce, fr);
                        if is_err {
                            rec_ok.emit_state(&app_ok);
                        }
                    });
                }
            });
        }

        {
            let rec = Arc::clone(&record);
            let app_l = app.clone();
            let theme_l = Arc::clone(&theme);
            inner.connect_load_changed(move |wv, event| {
                let uri = wv.uri().map(|u| u.to_string());
                let title = wv.title().map(|t| t.to_string());
                let can_back = wv.can_go_back();
                let can_fwd = wv.can_go_forward();
                let current_url = {
                    let mut meta = rec.meta.lock();
                    if let Some(u) = uri {
                        if !u.is_empty() {
                            meta.url = u;
                        }
                    }
                    if let Some(t) = title {
                        meta.title = t;
                    }
                    meta.can_go_back = can_back;
                    meta.can_go_forward = can_fwd;
                    match event {
                        LoadEvent::Started | LoadEvent::Redirected | LoadEvent::Committed => {
                            meta.loading = true;
                            meta.error = None;
                        }
                        LoadEvent::Finished => {
                            meta.loading = false;
                        }
                        _ => {}
                    }
                    meta.url.clone()
                };
                rec.emit_state(&app_l);

                // Never overwrite `style.colorScheme` on `http(s)://` pages in default `Auto` mode;
                // `file://` pages already receive the current `Auto` slot via the DocumentStart script.
                if matches!(event, LoadEvent::Committed | LoadEvent::Finished) {
                    let scheme = *rec.color_scheme.lock();
                    if scheme != BrowserColorScheme::Auto {
                        if let Some(twv) = app_l.get_webview(&rec.webview_label) {
                            if current_url.starts_with("file://") {
                                let js = browser_kit::build_apply_script(&theme_l.read(), scheme);
                                let _ = twv.eval(&js);
                            } else {
                                let _ =
                                    twv.eval(browser_kit::build_web_color_scheme_script(scheme));
                            }
                        }
                    }
                }
            });
        }

        {
            let rec = Arc::clone(&record);
            let app_u = app.clone();
            inner.connect_uri_notify(move |wv| {
                let Some(u) = wv.uri().map(|u| u.to_string()) else {
                    return;
                };
                if u.is_empty() {
                    return;
                }
                let can_back = wv.can_go_back();
                let can_fwd = wv.can_go_forward();
                let changed = {
                    let mut meta = rec.meta.lock();
                    let c = meta.url != u
                        || meta.can_go_back != can_back
                        || meta.can_go_forward != can_fwd;
                    meta.url = u;
                    meta.can_go_back = can_back;
                    meta.can_go_forward = can_fwd;
                    c
                };
                if changed {
                    rec.emit_state(&app_u);
                }
            });
        }

        {
            let rec = Arc::clone(&record);
            let app_t = app.clone();
            inner.connect_title_notify(move |wv| {
                let title = wv.title().map(|t| t.to_string()).unwrap_or_default();
                let changed = {
                    let mut meta = rec.meta.lock();
                    let c = meta.title != title;
                    meta.title = title;
                    c
                };
                if changed {
                    rec.emit_state(&app_t);
                }
            });
        }

        {
            let rec = Arc::clone(&record);
            let app_e = app.clone();
            inner.connect_load_failed(move |_wv, _event, failed_uri, err| {
                if err.matches(NetworkError::Cancelled)
                    || err.matches(PolicyError::FrameLoadInterruptedByPolicyChange)
                {
                    return false;
                }
                {
                    let mut meta = rec.meta.lock();
                    if !failed_uri.is_empty() {
                        meta.url = failed_uri.to_owned();
                    }
                    meta.loading = false;
                    meta.error = Some(err.message().to_string());
                }
                rec.emit_state(&app_e);
                // Return true so WebKit suppresses its built-in error page (which would emit
                // LoadEvent::Committed and immediately clear `meta.error`).
                true
            });
        }

        if !initial_url.is_empty() && initial_url != "about:blank" {
            inner.load_uri(&initial_url);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_allowed_url_permits_web_file_and_blank_and_blocks_unsafe_schemes() {
        assert_eq!(parse_allowed_url("").unwrap().as_str(), "about:blank");
        assert_eq!(
            parse_allowed_url("about:blank").unwrap().as_str(),
            "about:blank"
        );
        assert_eq!(
            parse_allowed_url("http://localhost:5173/app?x=1#top")
                .unwrap()
                .as_str(),
            "http://localhost:5173/app?x=1#top"
        );
        assert_eq!(
            parse_allowed_url("https://svelte.dev/docs")
                .unwrap()
                .as_str(),
            "https://svelte.dev/docs"
        );
        assert_eq!(
            parse_allowed_url("/tmp/demo.html?v=2#sec")
                .unwrap()
                .as_str(),
            "file:///tmp/demo.html?v=2#sec"
        );
        assert_eq!(
            parse_allowed_url("file:///tmp/test.html").unwrap().as_str(),
            "file:///tmp/test.html"
        );

        for blocked in [
            "javascript:alert(1)",
            "data:text/html,<h1>hi</h1>",
            "tauri://localhost",
            "asset://localhost/etc/passwd",
            "ipc://localhost",
            "about:config",
        ] {
            assert!(
                parse_allowed_url(blocked).is_err(),
                "expected {blocked} to be rejected"
            );
        }
    }

    #[test]
    fn opener_scheme_blocks_web_to_file_and_allows_local_to_file() {
        let file_target = Url::parse("file:///etc/passwd").unwrap();
        let web_target = Url::parse("https://example.com").unwrap();
        assert!(!is_allowed_for_opener("https://evil.example", &file_target));
        assert!(!is_allowed_for_opener(
            "http://localhost:5173",
            &file_target
        ));
        assert!(is_allowed_for_opener("file:///tmp/a.html", &file_target));
        assert!(is_allowed_for_opener("about:blank", &file_target));
        assert!(is_allowed_for_opener("https://evil.example", &web_target));
    }

    #[test]
    fn telemetry_tracks_counts_incrementally_and_sanitizes_console_entries() {
        let mut t = ViewTelemetry::default();
        let now = Instant::now();
        let oversized = "x".repeat(MAX_CONSOLE_TEXT_CHARS + 50);
        let entry = sanitize_console_entry("ERROR".into(), oversized);
        assert_eq!(entry.level, "error");
        assert_eq!(entry.text.chars().count(), MAX_CONSOLE_TEXT_CHARS + 1);
        assert!(t.try_push_console(entry, now));
        assert_eq!(t.counts(), (1, 0));

        let unknown = sanitize_console_entry("custom".into(), "hi".into());
        assert_eq!(unknown.level, "log");
        assert!(t.try_push_console(unknown, now));
        assert_eq!(t.counts(), (1, 0));

        t.push_network(BrowserNetworkEntry {
            method: "GET".into(),
            url: "http://localhost/404".into(),
            status: Some(404),
            failure: None,
        });
        assert_eq!(t.counts(), (1, 1));
        t.clear();
        assert_eq!(t.counts(), (0, 0));
    }

    #[test]
    fn parse_hex_color_parses_valid_rrggbb() {
        assert_eq!(parse_hex_color("#131313"), Some(Color(19, 19, 19, 255)));
        assert_eq!(parse_hex_color("#ffb59f"), Some(Color(255, 181, 159, 255)));
        assert_eq!(parse_hex_color("invalid"), None);
    }
}
