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
const MAX_TELEMETRY_TEXT_CHARS: usize = 2000;
const MAX_TITLE_CHARS: usize = 512;
const MAX_URL_CHARS: usize = 4096;
/// Raw byte ceiling for a single `axomeConsole` JSON batch payload before `serde_json` parsing.
const MAX_CONSOLE_PAYLOAD_BYTES: usize = 64 * 1024;
/// JS-side capture caps normal logging at 50/sec; Rust keeps a 2x backstop for clock-boundary jitter.
const MAX_CONSOLE_PER_SEC: usize = 100;
/// Cap on individual `axomeConsole` IPC deliveries/sec before dropping without touching JSC.
const MAX_CONSOLE_IPC_PER_SEC: usize = 100;
/// Raw `axomeConsole` IPC above this ceiling can only come from bypassing `CONSOLE_CAPTURE_SCRIPT`
/// (e.g. direct `window.webkit.messageHandlers.axomeConsole.postMessage` flooding).
const MAX_RAW_CONSOLE_IPC_PER_SEC: usize = 500;
/// Cooldown before a page-initiated `LoadEvent::Started` (e.g. `location.reload()` loop) can
/// re-enable suspended console IPC; explicit Axome nav/reload resumes immediately.
const CONSOLE_SUSPEND_COOLDOWN: Duration = Duration::from_secs(5);
/// Allows heavy dev-server startups (e.g. 200+ Vite ES modules) while bounding runaway fetch loops
/// before attaching per-resource GObject signal closures.
const MAX_RESOURCE_HOOKS_PER_SEC: usize = 400;
const EVENT_COALESCE_INTERVAL: Duration = Duration::from_millis(50);
const NEW_TAB_COOLDOWN: Duration = Duration::from_millis(250);
const MAX_VIEWS_PER_WINDOW: usize = 24;

/// Injected at DocumentStart into the top frame of every browser child webview on Linux to forward
/// `console.log`/`info`/`warn`/`error`/`assert`, `window.onerror`, and `unhandledrejection` to
/// Rust via WebKit's `UserContentManager`.
///
/// Uses a monotonic clock, depth/char-budgeted object formatting (never unbounded `JSON.stringify`
/// on arbitrary page objects), per-second rate limiting BEFORE formatting, and 60 ms JS-side
/// batching so a noisy page cannot starve the host GTK main loop or bloat `WebKitWebProcess`.
#[cfg(target_os = "linux")]
const CONSOLE_CAPTURE_SCRIPT: &str = r#"(function () {
  if (window.__axomeConsoleHooked) return;
  window.__axomeConsoleHooked = true;
  var MAX_PER_SEC = 50;
  var MAX_CHARS = 2000;
  var MAX_DEPTH = 4;
  var MAX_BATCH_ENTRIES = 50;
  var MAX_BATCH_BYTES = 48000;
  var FLUSH_MS = 60;
  var perf = window.performance;
  var nowMs = perf && typeof perf.now === 'function' ? function () { return perf.now(); } : Date.now;
  var stringify = JSON.stringify;
  var scheduleTimer = window.setTimeout ? window.setTimeout.bind(window) : null;
  var cancelTimer = window.clearTimeout ? window.clearTimeout.bind(window) : null;
  var winStart = -1000;
  var winCount = 0;
  var dropped = 0;
  var dropTimer = 0;
  var queue = [];
  var queueBytes = 2;
  var flushTimer = 0;
  var inHook = false;
  function flushQueue() {
    if (flushTimer && cancelTimer) {
      cancelTimer(flushTimer);
      flushTimer = 0;
    }
    if (queue.length === 0) return;
    var batch = queue;
    queue = [];
    queueBytes = 2;
    var h = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.axomeConsole;
    if (!h) return;
    h.postMessage(stringify(batch));
  }
  function scheduleFlush() {
    if (flushTimer || queue.length === 0) return;
    if (!scheduleTimer) {
      flushQueue();
      return;
    }
    flushTimer = scheduleTimer(function () {
      flushTimer = 0;
      if (queue.length === 0) return;
      if (inHook) {
        scheduleFlush();
        return;
      }
      inHook = true;
      try {
        flushQueue();
      } catch (_) {
      } finally {
        inHook = false;
      }
    }, FLUSH_MS);
  }
  function enqueue(level, text) {
    var s = String(text == null ? '' : text);
    if (s.length > MAX_CHARS) s = s.slice(0, MAX_CHARS) + '…';
    var item = { level: level, text: s };
    // Upper bound on UTF-8 bytes after JSON escaping (<= 3 UTF-8 bytes per UTF-16 code unit).
    var est = stringify(item).length * 3 + 1;
    if (queue.length > 0 && (queue.length >= MAX_BATCH_ENTRIES || queueBytes + est > MAX_BATCH_BYTES)) {
      flushQueue();
    }
    queue.push(item);
    queueBytes += est;
    if (queue.length >= MAX_BATCH_ENTRIES || queueBytes >= MAX_BATCH_BYTES) {
      flushQueue();
    } else {
      scheduleFlush();
    }
  }
  function flushDropped(now) {
    if (dropTimer && cancelTimer) {
      cancelTimer(dropTimer);
      dropTimer = 0;
    }
    if (dropped <= 0) return;
    var n = dropped;
    dropped = 0;
    winStart = now;
    winCount = 1;
    enqueue('warn', 'Suppressed ' + n + ' console message' + (n === 1 ? '' : 's') + ' (rate limit)');
  }
  function scheduleDropTimer(delay) {
    if (dropTimer || !scheduleTimer) return;
    dropTimer = scheduleTimer(function () {
      dropTimer = 0;
      if (dropped <= 0) return;
      var t = nowMs();
      var rem = 1000 - (t - winStart);
      if (rem > 0) {
        scheduleDropTimer(rem);
        return;
      }
      if (inHook) {
        scheduleDropTimer(20);
        return;
      }
      inHook = true;
      try {
        flushDropped(t);
      } catch (_) {
      } finally {
        inHook = false;
      }
    }, delay < 10 ? 10 : delay);
  }
  function allowSlot() {
    var now = nowMs();
    if (now - winStart >= 1000) {
      winStart = now;
      winCount = 0;
      flushDropped(now);
    }
    if (winCount >= MAX_PER_SEC) {
      dropped++;
      scheduleDropTimer(1000 - (now - winStart));
      return false;
    }
    winCount++;
    return true;
  }
  function take(str, budget) {
    if (budget.rem <= 0) {
      if (str.length > 0) budget.truncated = true;
      return '';
    }
    if (str.length <= budget.rem) {
      budget.rem -= str.length;
      return str;
    }
    var part = str.slice(0, budget.rem);
    budget.rem = 0;
    budget.truncated = true;
    return part;
  }
  function fmt(val, budget, depth) {
    if (budget.rem <= 0) {
      budget.truncated = true;
      return '';
    }
    if (val === null) return take('null', budget);
    var t = typeof val;
    if (t === 'string') return take(val, budget);
    if (t === 'undefined') return take('undefined', budget);
    if (t === 'number' || t === 'boolean' || t === 'bigint' || t === 'symbol') return take(String(val), budget);
    if (t === 'function') return take('[Function' + (val.name ? ': ' + val.name : '') + ']', budget);
    if (val instanceof Error) return take(val.stack || val.message || String(val), budget);
    if (depth >= MAX_DEPTH) return take(Array.isArray(val) ? '[Array]' : '[Object]', budget);
    if (budget.seen.indexOf(val) !== -1) return take('[Circular]', budget);
    budget.seen.push(val);
    try {
      if (Array.isArray(val)) {
        var out = take('[', budget);
        for (var i = 0; i < val.length && budget.rem > 0; i++) {
          if (i > 0) out += take(', ', budget);
          out += fmt(val[i], budget, depth + 1);
        }
        if (i < val.length) budget.truncated = true;
        return out + take(']', budget);
      }
      if (typeof ArrayBuffer === 'function' && ArrayBuffer.isView(val)) {
        var viewName = (val.constructor && val.constructor.name) || 'ArrayBufferView';
        return take(viewName + '(' + val.byteLength + ' bytes)', budget);
      }
      var keys;
      try { keys = Object.keys(val); } catch (_) { return take(String(val), budget); }
      if (keys.length === 0) {
        var tag = '';
        try { tag = Object.prototype.toString.call(val); } catch (_) {}
        if (tag && tag !== '[object Object]') return take(tag, budget);
        return take('{}', budget);
      }
      var out2 = take('{', budget);
      for (var k = 0; k < keys.length && budget.rem > 0; k++) {
        if (k > 0) out2 += take(', ', budget);
        var key = keys[k];
        out2 += take(key + ': ', budget);
        var prop;
        try { prop = val[key]; } catch (_) { prop = '[Unreadable]'; }
        out2 += fmt(prop, budget, depth + 1);
      }
      if (k < keys.length) budget.truncated = true;
      return out2 + take('}', budget);
    } finally {
      budget.seen.pop();
    }
  }
  function formatArgs(args, startIdx, prefix) {
    var budget = { rem: MAX_CHARS, truncated: false, seen: [] };
    var out = prefix ? take(prefix, budget) : '';
    for (var j = startIdx; j < args.length && budget.rem > 0; j++) {
      if (out) out += take(' ', budget);
      out += fmt(args[j], budget, 0);
    }
    if (j < args.length) budget.truncated = true;
    return budget.truncated ? (out + '…') : out;
  }
  function capture(level, makeText) {
    if (inHook) return;
    inHook = true;
    try {
      if (!allowSlot()) return;
      enqueue(level, makeText());
    } catch (_) {
    } finally {
      inHook = false;
    }
  }
  var levels = ['log', 'info', 'warn', 'error'];
  for (var i = 0; i < levels.length; i++) {
    (function (lvl) {
      var orig = console[lvl];
      if (typeof orig !== 'function') return;
      console[lvl] = function () {
        var args = arguments;
        capture(lvl, function () { return formatArgs(args, 0, ''); });
        return orig.apply(console, arguments);
      };
    })(levels[i]);
  }
  var origAssert = console.assert;
  if (typeof origAssert === 'function') {
    console.assert = function (cond) {
      if (!cond) {
        var args = arguments;
        capture('error', function () { return formatArgs(args, 1, 'Assertion failed:'); });
      }
      return origAssert.apply(console, arguments);
    };
  }
  window.addEventListener('error', function (e) {
    capture('error', function () {
      var msg = (e && e.error && (e.error.stack || e.error.message)) || (e && e.message) || 'Uncaught error';
      return formatArgs([msg], 0, '');
    });
  });
  window.addEventListener('unhandledrejection', function (e) {
    capture('error', function () {
      var r = e && e.reason;
      return formatArgs([r], 0, 'Unhandled promise rejection:');
    });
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
    pub seq: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub console_entries: Vec<BrowserConsoleEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub network_entries: Vec<BrowserNetworkEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleared_seq: Option<u64>,
    pub console_errors: usize,
    pub failed_requests: usize,
}

fn is_console_error(entry: &BrowserConsoleEntry) -> bool {
    entry.level.eq_ignore_ascii_case("error")
}

fn is_network_failure(entry: &BrowserNetworkEntry) -> bool {
    entry.failure.is_some() || entry.status.is_some_and(|s| s >= 400)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.len() <= max_chars {
        return text.to_owned();
    }
    match text.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => {
            let mut out = String::with_capacity(byte_idx + '…'.len_utf8());
            out.push_str(&text[..byte_idx]);
            out.push('…');
            out
        }
        None => text.to_owned(),
    }
}

fn sanitize_console_entry(level: &str, text: &str) -> BrowserConsoleEntry {
    let clean_level = match level.to_ascii_lowercase().as_str() {
        "log" => "log",
        "info" => "info",
        "warn" => "warn",
        "error" => "error",
        "assert" => "error",
        _ => "log",
    }
    .to_owned();
    BrowserConsoleEntry {
        seq: 0,
        level: clean_level,
        text: truncate_chars(text, MAX_TELEMETRY_TEXT_CHARS),
    }
}

#[derive(Debug, Default)]
struct RateWindow {
    start: Option<Instant>,
    count: usize,
}

impl RateWindow {
    fn bump(&mut self, now: Instant) -> usize {
        match self.start {
            Some(start) if now.saturating_duration_since(start) < Duration::from_secs(1) => {
                self.count = self.count.saturating_add(1);
            }
            _ => {
                self.start = Some(now);
                self.count = 1;
            }
        }
        self.count
    }

    fn reset(&mut self) {
        self.start = None;
        self.count = 0;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConsoleRateDecision {
    Allow,
    Drop,
    SuspendIpc,
}

/// Unified telemetry ring buffer, rate-limiting state, and outbound coalesced emit buffers.
///
/// Keeping telemetry storage and pending outbound batches under a single mutex makes push, clear,
/// snapshot, and flush atomic so the drawer and badge counts can never diverge or duplicate rows.
#[derive(Debug, Default)]
struct TelemetryState {
    seq: u64,
    console: VecDeque<BrowserConsoleEntry>,
    network: VecDeque<BrowserNetworkEntry>,
    console_errors: usize,
    failed_requests: usize,
    console_ipc_window: RateWindow,
    console_entry_window: RateWindow,
    resource_window: RateWindow,
    suspended_at: Option<Instant>,
    allow_immediate_resume: bool,
    // Pending outbound Tauri event coalescing state.
    state_dirty: bool,
    telemetry_dirty: bool,
    pending_cleared_seq: Option<u64>,
    pending_console: VecDeque<BrowserConsoleEntry>,
    pending_network: VecDeque<BrowserNetworkEntry>,
    last_state_emit: Option<Instant>,
    flush_scheduled: bool,
}

impl TelemetryState {
    fn next_seq(&mut self) -> u64 {
        self.seq = self.seq.saturating_add(1);
        self.seq
    }

    /// Checks raw console IPC budget BEFORE touching JSC values or parsing JSON on GTK main thread.
    fn check_console_ipc_rate(&mut self, now: Instant) -> ConsoleRateDecision {
        let count = self.console_ipc_window.bump(now);
        if count > MAX_RAW_CONSOLE_IPC_PER_SEC {
            ConsoleRateDecision::SuspendIpc
        } else if count > MAX_CONSOLE_IPC_PER_SEC {
            ConsoleRateDecision::Drop
        } else {
            ConsoleRateDecision::Allow
        }
    }

    fn allow_console_entry(&mut self, now: Instant) -> bool {
        self.console_entry_window.bump(now) <= MAX_CONSOLE_PER_SEC
    }

    fn allow_resource_hook(&mut self, now: Instant) -> bool {
        self.resource_window.bump(now) <= MAX_RESOURCE_HOOKS_PER_SEC
    }

    fn push_console(&mut self, mut entry: BrowserConsoleEntry) -> bool {
        entry.seq = self.next_seq();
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
        self.console.push_back(entry.clone());
        if self.pending_console.len() >= MAX_TELEMETRY_ENTRIES {
            self.pending_console.pop_front();
        }
        self.pending_console.push_back(entry);
        self.telemetry_dirty = true;
        let spawn = !self.flush_scheduled;
        self.flush_scheduled = true;
        spawn
    }

    fn push_network(&mut self, mut entry: BrowserNetworkEntry) -> bool {
        entry.seq = self.next_seq();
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
        self.network.push_back(entry.clone());
        if self.pending_network.len() >= MAX_TELEMETRY_ENTRIES {
            self.pending_network.pop_front();
        }
        self.pending_network.push_back(entry);
        self.telemetry_dirty = true;
        let spawn = !self.flush_scheduled;
        self.flush_scheduled = true;
        spawn
    }

    fn counts(&self) -> (usize, usize) {
        (self.console_errors, self.failed_requests)
    }

    fn snapshot(&self) -> BrowserTelemetry {
        BrowserTelemetry {
            seq: self.seq,
            console: self.console.iter().cloned().collect(),
            network: self.network.iter().cloned().collect(),
        }
    }

    /// Clears stored telemetry AND pending outbound entries atomically, returning the post-clear
    /// empty snapshot (with the new `seq`) and whether a coalesced flush task should be spawned.
    fn clear(&mut self) -> (BrowserTelemetry, bool) {
        let cleared_seq = self.next_seq();
        self.console.clear();
        self.network.clear();
        self.console_errors = 0;
        self.failed_requests = 0;
        self.pending_console.clear();
        self.pending_network.clear();
        self.pending_cleared_seq = Some(cleared_seq);
        self.telemetry_dirty = true;
        let spawn = !self.flush_scheduled;
        self.flush_scheduled = true;
        (
            BrowserTelemetry {
                seq: cleared_seq,
                console: Vec::new(),
                network: Vec::new(),
            },
            spawn,
        )
    }

    fn clear_pending(&mut self) {
        self.state_dirty = false;
        self.telemetry_dirty = false;
        self.pending_cleared_seq = None;
        self.pending_console.clear();
        self.pending_network.clear();
    }

    fn reset_rate_windows(&mut self) {
        self.console_ipc_window.reset();
        self.console_entry_window.reset();
        self.resource_window.reset();
    }

    fn mark_suspended(&mut self, now: Instant) {
        self.suspended_at = Some(now);
        self.allow_immediate_resume = false;
    }

    fn allow_explicit_resume(&mut self) {
        self.allow_immediate_resume = true;
    }

    fn can_resume_console_ipc(&mut self, now: Instant) -> bool {
        if self.allow_immediate_resume {
            self.allow_immediate_resume = false;
            self.suspended_at = None;
            return true;
        }
        match self.suspended_at {
            Some(at) if now.saturating_duration_since(at) < CONSOLE_SUSPEND_COOLDOWN => false,
            _ => {
                self.suspended_at = None;
                true
            }
        }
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
    telemetry: Mutex<TelemetryState>,
    closed: AtomicBool,
    #[cfg(target_os = "linux")]
    console_ipc_suspended: AtomicBool,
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

    fn mark_closed(&self) {
        self.closed.store(true, Ordering::Release);
        self.telemetry.lock().clear_pending();
    }

    fn emit_state_now(&self, app: &AppHandle) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        let _ = app.emit_to(
            self.window_label.as_str(),
            "browser-view-state",
            self.state(),
        );
    }

    fn spawn_flush(self: &Arc<Self>, app: &AppHandle) {
        let rec = Arc::clone(self);
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(EVENT_COALESCE_INTERVAL).await;
            rec.flush_pending(&app);
        });
    }

    fn flush_pending(&self, app: &AppHandle) {
        let (emit_state, telemetry_event) = {
            let mut state = self.telemetry.lock();
            state.flush_scheduled = false;
            if self.closed.load(Ordering::Acquire) {
                state.clear_pending();
                return;
            }
            let emit_state = std::mem::take(&mut state.state_dirty);
            if emit_state {
                state.last_state_emit = Some(Instant::now());
            }
            let telemetry_event = if std::mem::take(&mut state.telemetry_dirty) {
                let cleared_seq = state.pending_cleared_seq.take();
                let console_entries: Vec<_> = state.pending_console.drain(..).collect();
                let network_entries: Vec<_> = state.pending_network.drain(..).collect();
                let (console_errors, failed_requests) = state.counts();
                Some(BrowserViewTelemetryEvent {
                    id: self.tab_id.clone(),
                    seq: state.seq,
                    console_entries,
                    network_entries,
                    cleared_seq,
                    console_errors,
                    failed_requests,
                })
            } else {
                None
            };
            (emit_state, telemetry_event)
        };

        if emit_state {
            self.emit_state_now(app);
        }
        if let Some(event) = telemetry_event {
            if self.closed.load(Ordering::Acquire) {
                return;
            }
            let _ = app.emit_to(self.window_label.as_str(), "browser-view-telemetry", event);
        }
    }

    /// Leading-edge immediate emit when idle, coalesced at `EVENT_COALESCE_INTERVAL` during bursts
    /// (e.g. rapid `document.title` or `history.replaceState` loops).
    fn schedule_state_emit(self: &Arc<Self>, app: &AppHandle) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        let now = Instant::now();
        let (emit_now, should_spawn) = {
            let mut state = self.telemetry.lock();
            let can_emit_now = !state.flush_scheduled
                && state.last_state_emit.is_none_or(|prev| {
                    now.saturating_duration_since(prev) >= EVENT_COALESCE_INTERVAL
                });
            if can_emit_now {
                state.state_dirty = false;
                state.last_state_emit = Some(now);
                (true, false)
            } else {
                state.state_dirty = true;
                let spawn = !state.flush_scheduled;
                state.flush_scheduled = true;
                (false, spawn)
            }
        };
        if emit_now {
            self.emit_state_now(app);
        } else if should_spawn {
            self.spawn_flush(app);
        }
    }

    fn record_network(self: &Arc<Self>, app: &AppHandle, entry: BrowserNetworkEntry) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        let should_spawn = self.telemetry.lock().push_network(entry);
        if should_spawn {
            self.spawn_flush(app);
        }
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
            record.mark_closed();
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
            telemetry: Mutex::new(TelemetryState::default()),
            closed: AtomicBool::new(false),
            #[cfg(target_os = "linux")]
            console_ipc_suspended: AtomicBool::new(false),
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
            meta.url = truncate_chars(parsed.as_str(), MAX_URL_CHARS);
        }
        record.telemetry.lock().allow_explicit_resume();
        record.schedule_state_emit(window.app_handle());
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
        record.telemetry.lock().allow_explicit_resume();
        record.schedule_state_emit(window.app_handle());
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
        record.schedule_state_emit(window.app_handle());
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
        record.schedule_state_emit(window.app_handle());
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
        let (snapshot, should_spawn) = {
            let mut state = record.telemetry.lock();
            if clear {
                state.clear()
            } else {
                (state.snapshot(), false)
            }
        };
        if should_spawn {
            record.spawn_flush(window.app_handle());
        }
        if clear {
            record.schedule_state_emit(window.app_handle());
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
            record.mark_closed();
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

/// Disconnects `wry`'s wildcard `script-message-received` signal handler (detail `0`) and
/// unregisters its `"ipc"` script message handler on a child browser `UserContentManager`.
///
/// `wry` connects `connect_script_message_received(None, ...)` on every webview it creates. In
/// GLib, detail `0` is a wildcard that fires for *every* `script-message-received::*` emission,
/// including our `::axomeConsole` — causing `wry` -> Tauri's IPC parser to fail (`missing field
/// 'cmd'`) and `webview.eval("console.error(...)")`, which `CONSOLE_CAPTURE_SCRIPT` immediately
/// re-captures into an infinite async ping-pong storm. Severing both closes that loop and removes
/// the unthrottled `"ipc"` message handler from untrusted child pages.
#[cfg(target_os = "linux")]
fn sever_wry_ipc(ucm: &webkit2gtk::UserContentManager) -> u32 {
    use webkit2gtk::glib::gobject_ffi;
    use webkit2gtk::glib::object::ObjectType;
    use webkit2gtk::glib::translate::IntoGlib;
    use webkit2gtk::glib::types::StaticType;
    use webkit2gtk::UserContentManagerExt;

    ucm.unregister_script_message_handler("ipc");
    unsafe {
        let signal_id = gobject_ffi::g_signal_lookup(
            c"script-message-received".as_ptr(),
            webkit2gtk::UserContentManager::static_type().into_glib(),
        );
        if signal_id == 0 {
            return 0;
        }
        gobject_ffi::g_signal_handlers_disconnect_matched(
            ucm.as_ptr() as *mut gobject_ffi::GObject,
            gobject_ffi::G_SIGNAL_MATCH_ID | gobject_ffi::G_SIGNAL_MATCH_DETAIL,
            signal_id,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    }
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
    use webkit2gtk::glib::object::ObjectExt;
    use webkit2gtk::{
        LoadEvent, NetworkError, PolicyError, SettingsExt, URIRequestExt, URIResponseExt,
        UserContentManagerExt, WebProcessTerminationReason, WebResourceExt, WebViewExt,
    };

    let _ = webview.with_webview(move |platform_wv| {
        let inner = platform_wv.inner();

        if let Some(settings) = inner.settings() {
            settings.set_enable_developer_extras(true);
        }

        if let Some(ucm) = inner.user_content_manager() {
            sever_wry_ipc(&ucm);
            ucm.register_script_message_handler("axomeConsole");
            let rec = Arc::clone(&record);
            let app_c = app.clone();
            ucm.connect_script_message_received(Some("axomeConsole"), move |ucm, js_result| {
                if rec.closed.load(Ordering::Acquire)
                    || rec.console_ipc_suspended.load(Ordering::Acquire)
                {
                    return;
                }
                let now = Instant::now();
                let decision = rec.telemetry.lock().check_console_ipc_rate(now);
                match decision {
                    ConsoleRateDecision::Drop => return,
                    ConsoleRateDecision::SuspendIpc => {
                        if rec.console_ipc_suspended.swap(true, Ordering::AcqRel) {
                            return;
                        }
                        let notice = BrowserConsoleEntry {
                            seq: 0,
                            level: "warn".to_owned(),
                            text: "Console capture paused due to excessive IPC traffic; reload or navigate to resume.".to_owned(),
                        };
                        let should_spawn = {
                            let mut state = rec.telemetry.lock();
                            state.mark_suspended(now);
                            state.push_console(notice)
                        };
                        if should_spawn {
                            rec.spawn_flush(&app_c);
                        }
                        let rec_unreg = Arc::clone(&rec);
                        let ucm_weak = ucm.downgrade();
                        webkit2gtk::glib::idle_add_local_once(move || {
                            if !rec_unreg.console_ipc_suspended.load(Ordering::Acquire) {
                                return;
                            }
                            if let Some(ucm) = ucm_weak.upgrade() {
                                ucm.unregister_script_message_handler("axomeConsole");
                            }
                        });
                        return;
                    }
                    ConsoleRateDecision::Allow => {}
                }
                let Some(val) = js_result.js_value() else {
                    return;
                };
                let raw = val.to_str();
                if raw.len() > MAX_CONSOLE_PAYLOAD_BYTES {
                    return;
                }
                #[derive(Deserialize)]
                struct ConsoleMsg {
                    level: String,
                    text: String,
                }
                let Ok(batch) = serde_json::from_str::<Vec<ConsoleMsg>>(raw.as_str()) else {
                    return;
                };
                if batch.is_empty() {
                    return;
                }
                let mut should_spawn = false;
                {
                    let mut state = rec.telemetry.lock();
                    for msg in batch {
                        if !state.allow_console_entry(now) {
                            break;
                        }
                        let entry = sanitize_console_entry(&msg.level, &msg.text);
                        if state.push_console(entry) {
                            should_spawn = true;
                        }
                    }
                }
                if should_spawn {
                    rec.spawn_flush(&app_c);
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
                if rec.closed.load(Ordering::Acquire) {
                    return;
                }
                let Some(uri) = request.uri() else {
                    return;
                };
                let raw_url = uri.as_str();
                if raw_url.is_empty()
                    || raw_url.starts_with("data:")
                    || raw_url.starts_with("blob:")
                {
                    return;
                }
                if !rec.telemetry.lock().allow_resource_hook(Instant::now()) {
                    return;
                }
                let url = truncate_chars(raw_url, MAX_TELEMETRY_TEXT_CHARS);
                let method = request
                    .http_method()
                    .map(|m| truncate_chars(m.as_str(), 32))
                    .unwrap_or_else(|| "GET".to_owned());

                let failed_flag = Arc::new(AtomicBool::new(false));
                {
                    let rec_f = Arc::clone(&rec);
                    let app_f = app_n.clone();
                    let url_f = url.clone();
                    let method_f = method.clone();
                    let flag_f = Arc::clone(&failed_flag);
                    resource.connect_failed(move |_res, err| {
                        if rec_f.closed.load(Ordering::Acquire)
                            || err.matches(NetworkError::Cancelled)
                        {
                            return;
                        }
                        flag_f.store(true, Ordering::Release);
                        let entry = BrowserNetworkEntry {
                            seq: 0,
                            method: method_f.clone(),
                            url: url_f.clone(),
                            status: None,
                            failure: Some(truncate_chars(
                                err.message(),
                                MAX_TELEMETRY_TEXT_CHARS,
                            )),
                        };
                        rec_f.record_network(&app_f, entry);
                    });
                }
                {
                    let rec_ok = Arc::clone(&rec);
                    let app_ok = app_n.clone();
                    let url_ok = url;
                    let method_ok = method;
                    let flag_ok = failed_flag;
                    resource.connect_finished(move |res| {
                        if rec_ok.closed.load(Ordering::Acquire)
                            || flag_ok.load(Ordering::Acquire)
                        {
                            return;
                        }
                        let raw_status = res.response().map(|r| r.status_code()).unwrap_or(0);
                        let status = (raw_status > 0 && raw_status <= u32::from(u16::MAX))
                            .then_some(raw_status as u16);
                        if status.is_none() && url_ok.starts_with("file://") {
                            return;
                        }
                        let entry = BrowserNetworkEntry {
                            seq: 0,
                            method: method_ok.clone(),
                            url: url_ok.clone(),
                            status,
                            failure: None,
                        };
                        rec_ok.record_network(&app_ok, entry);
                    });
                }
            });
        }

        {
            let rec = Arc::clone(&record);
            let app_l = app.clone();
            let theme_l = Arc::clone(&theme);
            inner.connect_load_changed(move |wv, event| {
                if rec.closed.load(Ordering::Acquire) {
                    return;
                }
                if matches!(event, LoadEvent::Started) {
                    let now = Instant::now();
                    let can_resume = {
                        let mut state = rec.telemetry.lock();
                        state.reset_rate_windows();
                        rec.console_ipc_suspended.load(Ordering::Acquire)
                            && state.can_resume_console_ipc(now)
                    };
                    if can_resume && rec.console_ipc_suspended.swap(false, Ordering::AcqRel) {
                        if let Some(ucm) = wv.user_content_manager() {
                            ucm.register_script_message_handler("axomeConsole");
                        }
                    }
                }
                let uri = wv.uri().map(|u| truncate_chars(u.as_str(), MAX_URL_CHARS));
                let title = wv
                    .title()
                    .map(|t| truncate_chars(t.as_str(), MAX_TITLE_CHARS));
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
                rec.schedule_state_emit(&app_l);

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
                if rec.closed.load(Ordering::Acquire) {
                    return;
                }
                let Some(raw_uri) = wv.uri() else {
                    return;
                };
                if raw_uri.is_empty() {
                    return;
                }
                let u = truncate_chars(raw_uri.as_str(), MAX_URL_CHARS);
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
                    rec.schedule_state_emit(&app_u);
                }
            });
        }

        {
            let rec = Arc::clone(&record);
            let app_t = app.clone();
            inner.connect_title_notify(move |wv| {
                if rec.closed.load(Ordering::Acquire) {
                    return;
                }
                let title = wv
                    .title()
                    .map(|t| truncate_chars(t.as_str(), MAX_TITLE_CHARS))
                    .unwrap_or_default();
                let changed = {
                    let mut meta = rec.meta.lock();
                    let c = meta.title != title;
                    meta.title = title;
                    c
                };
                if changed {
                    rec.schedule_state_emit(&app_t);
                }
            });
        }

        {
            let rec = Arc::clone(&record);
            let app_e = app.clone();
            inner.connect_load_failed(move |_wv, _event, failed_uri, err| {
                if rec.closed.load(Ordering::Acquire) {
                    return false;
                }
                if err.matches(NetworkError::Cancelled)
                    || err.matches(PolicyError::FrameLoadInterruptedByPolicyChange)
                {
                    return false;
                }
                {
                    let mut meta = rec.meta.lock();
                    if !failed_uri.is_empty() {
                        meta.url = truncate_chars(failed_uri, MAX_URL_CHARS);
                    }
                    meta.loading = false;
                    meta.error = Some(truncate_chars(err.message(), MAX_TELEMETRY_TEXT_CHARS));
                }
                rec.schedule_state_emit(&app_e);
                // Return true so WebKit suppresses its built-in error page (which would emit
                // LoadEvent::Committed and immediately clear `meta.error`).
                true
            });
        }

        {
            let rec = Arc::clone(&record);
            let app_p = app.clone();
            inner.connect_web_process_terminated(move |_wv, reason| {
                if rec.closed.load(Ordering::Acquire) {
                    return;
                }
                let message = match reason {
                    WebProcessTerminationReason::ExceededMemoryLimit => {
                        "Browser tab ran out of memory and was terminated."
                    }
                    WebProcessTerminationReason::Crashed => {
                        "Browser tab process crashed unexpectedly."
                    }
                    WebProcessTerminationReason::TerminatedByApi => {
                        "Browser tab process was terminated."
                    }
                    _ => "Browser tab process stopped unexpectedly.",
                };
                {
                    let mut meta = rec.meta.lock();
                    meta.loading = false;
                    meta.error = Some(message.to_owned());
                }
                rec.schedule_state_emit(&app_p);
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
    fn telemetry_tracks_counts_sequences_and_clears_atomically() {
        let mut t = TelemetryState::default();
        let oversized = "x".repeat(MAX_TELEMETRY_TEXT_CHARS + 50);
        let entry = sanitize_console_entry("ERROR", &oversized);
        assert_eq!(entry.level, "error");
        assert_eq!(entry.text.chars().count(), MAX_TELEMETRY_TEXT_CHARS + 1);
        assert!(t.push_console(entry));
        assert_eq!(t.counts(), (1, 0));

        let unknown = sanitize_console_entry("custom", "hi");
        assert_eq!(unknown.level, "log");
        assert!(!t.push_console(unknown));
        assert_eq!(t.counts(), (1, 0));

        t.push_network(BrowserNetworkEntry {
            seq: 0,
            method: "GET".into(),
            url: "http://localhost/404".into(),
            status: Some(404),
            failure: None,
        });
        assert_eq!(t.counts(), (1, 1));
        let snap = t.snapshot();
        assert_eq!(snap.seq, 3);
        assert_eq!(
            snap.console.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(
            snap.network.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![3]
        );

        let (cleared_snap, _) = t.clear();
        assert_eq!(cleared_snap.seq, 4);
        assert!(cleared_snap.console.is_empty());
        assert!(cleared_snap.network.is_empty());
        assert_eq!(t.counts(), (0, 0));
        assert!(t.pending_console.is_empty());
        assert!(t.pending_network.is_empty());
        assert_eq!(t.pending_cleared_seq, Some(4));
    }

    #[test]
    fn telemetry_rate_limits_console_ipc_entries_resume_and_resource_hooks() {
        let mut t = TelemetryState::default();
        let start = Instant::now();

        for _ in 0..MAX_CONSOLE_IPC_PER_SEC {
            assert_eq!(t.check_console_ipc_rate(start), ConsoleRateDecision::Allow);
        }
        for _ in MAX_CONSOLE_IPC_PER_SEC..MAX_RAW_CONSOLE_IPC_PER_SEC {
            assert_eq!(t.check_console_ipc_rate(start), ConsoleRateDecision::Drop);
        }
        assert_eq!(
            t.check_console_ipc_rate(start),
            ConsoleRateDecision::SuspendIpc
        );

        // Cooldown prevents page-initiated reload loops from immediately re-arming console IPC,
        // while explicit user navigation/reload resumes immediately.
        t.mark_suspended(start);
        assert!(!t.can_resume_console_ipc(start + Duration::from_secs(1)));
        assert!(t.can_resume_console_ipc(start + CONSOLE_SUSPEND_COOLDOWN));

        t.mark_suspended(start);
        t.allow_explicit_resume();
        assert!(t.can_resume_console_ipc(start));

        // Entry cap and next 1-second window reset.
        for _ in 0..MAX_CONSOLE_PER_SEC {
            assert!(t.allow_console_entry(start));
        }
        assert!(!t.allow_console_entry(start));

        let next_window = start + Duration::from_secs(1);
        assert_eq!(
            t.check_console_ipc_rate(next_window),
            ConsoleRateDecision::Allow
        );
        assert!(t.allow_console_entry(next_window));

        for _ in 0..MAX_RESOURCE_HOOKS_PER_SEC {
            assert!(t.allow_resource_hook(start));
        }
        assert!(!t.allow_resource_hook(start));
        assert!(t.allow_resource_hook(next_window));
    }

    #[test]
    fn truncate_chars_preserves_utf8_boundaries() {
        assert_eq!(truncate_chars("abc", 3), "abc");
        assert_eq!(truncate_chars("abcd", 3), "abc…");
        assert_eq!(truncate_chars("🌿🔥✨🎉", 2), "🌿🔥…");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sever_wry_ipc_disconnects_wildcard_handler_only() {
        use webkit2gtk::glib::translate::from_glib_full;
        use webkit2gtk::UserContentManagerExt;

        // Construct via FFI directly so the test runs headlessly without requiring a display.
        let ucm: webkit2gtk::UserContentManager =
            unsafe { from_glib_full(webkit2gtk::ffi::webkit_user_content_manager_new()) };
        ucm.connect_script_message_received(None, |_, _| {});
        ucm.register_script_message_handler("ipc");
        ucm.connect_script_message_received(Some("axomeConsole"), |_, _| {});
        ucm.register_script_message_handler("axomeConsole");

        // Disconnects ONLY the detail-less wildcard handler, leaving detailed handlers intact.
        assert_eq!(sever_wry_ipc(&ucm), 1);
        // Calling again finds zero remaining wildcard handlers.
        assert_eq!(sever_wry_ipc(&ucm), 0);
        // Re-registering "ipc" succeeds because `sever_wry_ipc` unregistered it.
        assert!(ucm.register_script_message_handler("ipc"));
        // "axomeConsole" is still registered (re-register returns false).
        assert!(!ucm.register_script_message_handler("axomeConsole"));
    }

    #[test]
    fn parse_hex_color_parses_valid_rrggbb() {
        assert_eq!(parse_hex_color("#131313"), Some(Color(19, 19, 19, 255)));
        assert_eq!(parse_hex_color("#ffb59f"), Some(Color(255, 181, 159, 255)));
        assert_eq!(parse_hex_color("invalid"), None);
    }
}
