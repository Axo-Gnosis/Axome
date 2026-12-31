//! Shared opt-in Axome theme & UI mockup kit script builders for local `file://` HTML pages.
//!
//! Used by both `axome-core` (for agent Playwright screenshots via `axome-browser`'s generic
//! `local_init_script` hook) and `src-tauri` (for native desktop WebKitGTK browser panes).
//! Non-`file://` pages return immediately; plain `file://` pages stay visually untouched while
//! `<head>` is checked for `<meta name="axome-theme">` or `<meta name="axome-kit">`.

use std::collections::BTreeMap;

use crate::browser::{BrowserColorScheme, BrowserThemeSlot, BrowserThemeSync};

/// Lean semantic CSS kit injected only when a local file declares `<meta name="axome-kit">`.
pub const KIT_CSS: &str = include_str!("../../../src/lib/assets/browser-kit/kit.css");

/// Canonical JS helpers (`axomeApplySlot`, `axomeActivateTabs`, `axomeInitTabs`, `axomeWireTabs`)
/// shared verbatim with `src/lib/features/workbench/surfaces/browser/webLocalPreview.ts`.
pub const KIT_RUNTIME_JS: &str = include_str!("../../../src/lib/assets/browser-kit/kit-runtime.js");

fn kv(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|&(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

fn kebab_to_camel(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut upper = false;
    for ch in s.chars() {
        if ch == '-' {
            upper = true;
        } else if upper {
            out.push(ch.to_ascii_uppercase());
            upper = false;
        } else {
            out.push(ch);
        }
    }
    out
}

fn slot_from_css_vars(polarity: &str, pairs: &[(&str, &str)]) -> BrowserThemeSlot {
    let css_vars = kv(pairs);
    let mut colors = BTreeMap::new();
    for &(key, value) in pairs {
        if let Some(name) = key.strip_prefix("--color-") {
            if matches!(name, "selection" | "scrim") {
                continue;
            }
            colors.insert(kebab_to_camel(name), value.to_owned());
        }
    }
    BrowserThemeSlot {
        polarity: polarity.into(),
        css_vars,
        colors,
    }
}

/// Default Dark & Light fallback slots matching `src/lib/features/theme/derive.ts` and `src/app.css`
/// so headless agent screenshots and newly created native webviews render cleanly before a frontend
/// client syncs custom palettes.
pub fn default_theme_sync() -> BrowserThemeSync {
    let dark = slot_from_css_vars(
        "dark",
        &[
            ("--color-ground", "#131313"),
            ("--color-surface", "#221d1b"),
            ("--color-raised", "#2f2725"),
            ("--color-edge", "#3a312e"),
            ("--color-edge-strong", "#4b403d"),
            ("--color-fg", "#e2e2e2"),
            ("--color-muted", "#a29f9e"),
            ("--color-subtle", "#747171"),
            ("--color-bright", "#fffcfb"),
            ("--color-accent", "#ffb59f"),
            ("--color-accent-dim", "#f09f87"),
            ("--color-accent-bright", "#ffc6b5"),
            ("--color-on-accent", "#000000"),
            ("--color-accent-bg", "rgba(255, 181, 159, 0.13)"),
            ("--color-selection", "rgba(255, 181, 159, 0.28)"),
            ("--color-scrim", "rgba(0, 0, 0, 0.62)"),
            ("--color-warm", "#6e3a2a"),
            ("--color-danger", "#ff7e77"),
            ("--color-danger-bright", "#ffaba3"),
            ("--color-danger-bg", "rgba(255, 126, 119, 0.13)"),
            ("--color-success", "#8bf980"),
            ("--color-success-bright", "#b3ffab"),
            ("--color-success-bg", "rgba(139, 249, 128, 0.09)"),
            ("--color-warning", "#ffe068"),
            ("--color-warning-bright", "#ffefb2"),
            ("--color-warning-bg", "rgba(255, 224, 104, 0.09)"),
            ("--color-info", "#84b6ff"),
            ("--color-info-bg", "rgba(132, 182, 255, 0.09)"),
            ("--color-teal", "#79e0cf"),
            ("--color-teal-bg", "rgba(121, 224, 207, 0.09)"),
            ("--color-purple", "#bda7ff"),
            ("--color-purple-bg", "rgba(189, 167, 255, 0.09)"),
            ("--color-pink", "#f9c0c3"),
            ("--shadow-popover", "0 16px 48px rgba(0, 0, 0, 0.5)"),
            ("--shadow-focus-ring", "0 0 0 2px rgba(255, 181, 159, 0.35)"),
            ("--shadow-kbd-inset", "inset 0 -1px 0 #3a312e"),
        ],
    );

    let light = slot_from_css_vars(
        "light",
        &[
            ("--color-ground", "#f4efeb"),
            ("--color-surface", "#faf7f5"),
            ("--color-raised", "#ffffff"),
            ("--color-edge", "#dfd6d0"),
            ("--color-edge-strong", "#cbc0b8"),
            ("--color-fg", "#1e1815"),
            ("--color-muted", "#685f5a"),
            ("--color-subtle", "#8f857f"),
            ("--color-bright", "#0f0b09"),
            ("--color-accent", "#a64b2a"),
            ("--color-accent-dim", "#8f3d20"),
            ("--color-accent-bright", "#bf5c38"),
            ("--color-on-accent", "#ffffff"),
            ("--color-accent-bg", "rgba(166, 75, 42, 0.11)"),
            ("--color-selection", "rgba(166, 75, 42, 0.22)"),
            ("--color-scrim", "rgba(15, 12, 10, 0.28)"),
            ("--color-warm", "#e8cfc3"),
            ("--color-danger", "#c43832"),
            ("--color-danger-bright", "#a12823"),
            ("--color-danger-bg", "rgba(196, 56, 50, 0.10)"),
            ("--color-success", "#227a34"),
            ("--color-success-bright", "#175e25"),
            ("--color-success-bg", "rgba(34, 122, 52, 0.10)"),
            ("--color-warning", "#9c6b00"),
            ("--color-warning-bright", "#7a5200"),
            ("--color-warning-bg", "rgba(156, 107, 0, 0.10)"),
            ("--color-info", "#1f5ec2"),
            ("--color-info-bg", "rgba(31, 94, 194, 0.10)"),
            ("--color-teal", "#13776c"),
            ("--color-teal-bg", "rgba(19, 119, 108, 0.10)"),
            ("--color-purple", "#6743c4"),
            ("--color-purple-bg", "rgba(103, 67, 196, 0.10)"),
            ("--color-pink", "#b33f5a"),
            (
                "--shadow-popover",
                "0 10px 30px rgba(0, 0, 0, 0.12), 0 2px 6px rgba(0, 0, 0, 0.06)",
            ),
            ("--shadow-focus-ring", "0 0 0 2px rgba(166, 75, 42, 0.4)"),
            ("--shadow-kbd-inset", "inset 0 -1px 0 #dfd6d0"),
        ],
    );

    BrowserThemeSync {
        active_polarity: "dark".into(),
        dark,
        light,
    }
}

pub fn slot_for(sync: &BrowserThemeSync, scheme: BrowserColorScheme) -> BrowserThemeSlot {
    match scheme {
        BrowserColorScheme::Dark => sync.dark.clone(),
        BrowserColorScheme::Light => sync.light.clone(),
        BrowserColorScheme::Auto => {
            if sync.active_polarity == "light" {
                sync.light.clone()
            } else {
                sync.dark.clone()
            }
        }
    }
}

/// Generates the self-guarded `file://` init script for `<meta name="axome-theme">` and
/// `<meta name="axome-kit">`. Non-`file://` pages return immediately; plain `file://` pages stay
/// visually untouched while `<head>` is checked for opt-in meta tags.
pub fn build_init_script(sync: &BrowserThemeSync) -> String {
    let initial = slot_for(sync, BrowserColorScheme::Auto);
    let initial_json = serde_json::to_string(&initial).unwrap_or_else(|_| "{}".into());
    let kit_css_json = serde_json::to_string(KIT_CSS).unwrap_or_else(|_| "\"\"".into());
    let runtime = KIT_RUNTIME_JS;
    format!(
        r#"(() => {{
if (location.protocol !== 'file:') return;
var initialSlot = {initial_json};
var kitCss = {kit_css_json};
var themeActive = false;
var kitActive = false;
var pendingSlot = initialSlot;
{runtime}
function applyIfActive(t) {{
  if (!t || typeof t !== 'object') return;
  pendingSlot = t;
  if (!themeActive) return;
  axomeApplySlot(t);
}}
function detect() {{
  var hasKit = !!document.querySelector('meta[name="axome-kit"]');
  var hasTheme = hasKit || !!document.querySelector('meta[name="axome-theme"]');
  if (hasTheme && !themeActive) {{
    themeActive = true;
    applyIfActive(pendingSlot);
  }}
  if (hasKit && !kitActive) {{
    kitActive = true;
    if (!document.querySelector('style[data-axome-kit]')) {{
      var style = document.createElement('style');
      style.setAttribute('data-axome-kit', '');
      style.textContent = kitCss;
      var host = document.head || document.documentElement;
      if (host) host.prepend(style);
    }}
    axomeWireTabs();
  }}
  return kitActive;
}}
window.__axomeApplyTheme = function(slot) {{
  detect();
  applyIfActive(slot);
}};
if (!detect()) {{
  var observer = null;
  var finish = function() {{
    detect();
    if (observer) {{
      observer.disconnect();
      observer = null;
    }}
  }};
  document.addEventListener('DOMContentLoaded', finish, {{ once: true }});
  var root = document.documentElement || document;
  if (root && typeof MutationObserver === 'function') {{
    observer = new MutationObserver(function() {{
      if (detect() || document.body) finish();
    }});
    observer.observe(root, {{ childList: true, subtree: true }});
  }}
}}
}})();"#
    )
}

pub fn build_apply_script(sync: &BrowserThemeSync, scheme: BrowserColorScheme) -> String {
    let slot = slot_for(sync, scheme);
    let json = serde_json::to_string(&slot).unwrap_or_else(|_| "{}".into());
    format!("window.__axomeApplyTheme?.({json});")
}

/// Applies an explicit `:root { color-scheme }` override on an `http(s)://` page without
/// serializing a theme slot. Pass `Auto` only when explicitly reverting a previous override.
pub fn build_web_color_scheme_script(scheme: BrowserColorScheme) -> &'static str {
    match scheme {
        BrowserColorScheme::Auto => {
            "(() => { if (document.documentElement) document.documentElement.style.colorScheme = ''; })();"
        }
        BrowserColorScheme::Dark => {
            "(() => { if (document.documentElement) document.documentElement.style.colorScheme = 'dark'; })();"
        }
        BrowserColorScheme::Light => {
            "(() => { if (document.documentElement) document.documentElement.style.colorScheme = 'light'; })();"
        }
    }
}

/// Applies `scheme` on either a local `file://` kit page (full palette swap) or an `http(s)://`
/// page (`:root { color-scheme }`).
pub fn build_color_scheme_script(sync: &BrowserThemeSync, scheme: BrowserColorScheme) -> String {
    let slot = slot_for(sync, scheme);
    let json = serde_json::to_string(&slot).unwrap_or_else(|_| "{}".into());
    let css_scheme = match scheme {
        BrowserColorScheme::Auto => "",
        BrowserColorScheme::Dark => "dark",
        BrowserColorScheme::Light => "light",
    };
    format!(
        "(() => {{ if (location.protocol === 'file:') {{ window.__axomeApplyTheme?.({json}); }} else if (document.documentElement) {{ document.documentElement.style.colorScheme = '{css_scheme}'; }} }})();"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_script_checks_opt_in_meta_tags_and_exposes_apply_hook() {
        let sync = default_theme_sync();
        assert_eq!(
            sync.dark.colors.get("edgeStrong").map(String::as_str),
            Some("#4b403d")
        );
        assert!(!sync.dark.colors.contains_key("selection"));
        assert!(!sync.dark.colors.contains_key("scrim"));
        assert_eq!(
            sync.dark
                .css_vars
                .get("--shadow-popover")
                .map(String::as_str),
            Some("0 16px 48px rgba(0, 0, 0, 0.5)")
        );
        assert_eq!(
            sync.light.css_vars.get("--color-scrim").map(String::as_str),
            Some("rgba(15, 12, 10, 0.28)")
        );

        let script = build_init_script(&sync);
        assert!(script.contains("location.protocol !== 'file:'"));
        assert!(script.contains("meta[name=\"axome-kit\"]"));
        assert!(script.contains("meta[name=\"axome-theme\"]"));
        assert!(script.contains("window.__axomeApplyTheme"));
        assert!(script.contains("document.documentElement || document"));
        assert!(script.contains("if (detect() || document.body) finish();"));
        assert!(script.contains("data-axome-kit"));
        assert!(script.contains("data-tabs"));
        assert!(script.contains("--color-ground"));

        let light_apply = build_apply_script(&sync, BrowserColorScheme::Light);
        assert!(light_apply.starts_with("window.__axomeApplyTheme?.("));
        assert!(light_apply.contains("\"polarity\":\"light\""));

        let web_dark = build_web_color_scheme_script(BrowserColorScheme::Dark);
        assert!(web_dark.contains("colorScheme = 'dark'"));
    }
}
