use axome_protocol::browser::{BrowserColorScheme, BrowserPresentedEvent, BrowserThemeSync};

use crate::errors::ApiError;
use crate::Host;

pub(crate) fn to_protocol_color_scheme(
    scheme: axome_browser::BrowserColorScheme,
) -> BrowserColorScheme {
    match scheme {
        axome_browser::BrowserColorScheme::Auto => BrowserColorScheme::Auto,
        axome_browser::BrowserColorScheme::Dark => BrowserColorScheme::Dark,
        axome_browser::BrowserColorScheme::Light => BrowserColorScheme::Light,
    }
}

pub(crate) fn to_presented_event(
    tab: axome_browser::BrowserTabSummary,
    session_id: Option<String>,
) -> BrowserPresentedEvent {
    BrowserPresentedEvent {
        folder_path: tab.workspace_dir.unwrap_or(tab.scope_key),
        url: tab.url,
        title: tab.title,
        display_url: tab.display_url,
        session_id,
    }
}

impl Host {
    pub fn browser_sync_theme(&self, theme: BrowserThemeSync) -> Result<(), ApiError> {
        self.browser_kit.update(theme);
        self.browser
            .set_local_init_script(Some(self.browser_kit.build_init_script()));
        self.browser
            .set_local_apply_script(Some(std::sync::Arc::from(
                self.browser_kit
                    .build_apply_script(BrowserColorScheme::Auto),
            )));
        let kit = std::sync::Arc::clone(&self.browser_kit);
        let browser = std::sync::Arc::clone(&self.browser);
        self.axo.spawn_background(async move {
            browser
                .run_local_script_all(|scheme| {
                    kit.build_apply_script(to_protocol_color_scheme(scheme))
                })
                .await;
        });
        Ok(())
    }
}
