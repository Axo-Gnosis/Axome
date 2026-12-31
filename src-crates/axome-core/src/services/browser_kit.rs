//! Host-side live theme store for `axome-browser` local HTML injection.
//!
//! Delegates CSS kit and script generation to `axome_protocol::browser_kit` so `axome-core`
//! (agent Playwright screenshots) and `src-tauri` (native WebKitGTK panes) share one source of
//! truth.

use std::sync::Arc;

use axome_protocol::browser::{BrowserColorScheme, BrowserThemeSync};
use axome_protocol::browser_kit;
use parking_lot::RwLock;

pub(crate) struct BrowserThemeStore {
    state: RwLock<BrowserThemeSync>,
}

impl Default for BrowserThemeStore {
    fn default() -> Self {
        Self::new()
    }
}

impl BrowserThemeStore {
    pub(crate) fn new() -> Self {
        Self {
            state: RwLock::new(browser_kit::default_theme_sync()),
        }
    }

    pub(crate) fn update(&self, sync: BrowserThemeSync) {
        *self.state.write() = sync;
    }

    pub(crate) fn build_init_script(&self) -> Arc<str> {
        let guard = self.state.read();
        Arc::from(browser_kit::build_init_script(&guard))
    }

    pub(crate) fn build_apply_script(&self, scheme: BrowserColorScheme) -> String {
        let guard = self.state.read();
        browser_kit::build_apply_script(&guard, scheme)
    }
}
