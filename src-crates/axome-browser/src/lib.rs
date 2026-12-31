//! Host-agnostic browser-use engine backed by `playwright-rs`.
//!
//! Owns browser discovery, Playwright driver / Chromium lifecycle, scoped `BrowserContext`s,
//! named tabs, telemetry deltas, generic host presentation events/hooks, and the deferred
//! `browser` `axo_agent::Tool`.

pub mod discovery;
mod output;
pub mod policy;
pub mod service;
pub mod tab;
pub mod tool;
pub mod viewer;

pub use discovery::{discover_browsers, resolve_executable, DetectedBrowser};
pub use policy::resolve_navigation_url;
pub use service::{BrowserConfig, BrowserService};
pub use tab::{ConsoleEntry, DialogEntry, NetworkEntry};
pub use viewer::{
    wrap_local_init_script, BrowserColorScheme, BrowserEvent, BrowserHooks, BrowserTabSummary,
};
