//! Host-side live theme store for `axome-browser` local HTML injection.
//!
//! Delegates CSS kit and script generation to `axome_protocol::browser_kit` so `axome-core`
//! (agent Playwright screenshots) and `src-tauri` (native WebKitGTK panes) share one source of
//! truth.

use std::sync::Arc;

use axome_protocol::browser::{BrowserColorScheme, BrowserThemeSlot, BrowserThemeSync};
use axome_protocol::browser_kit::{self, KIT_CSS, KIT_RUNTIME_JS};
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

    pub(crate) fn current(&self) -> BrowserThemeSync {
        self.state.read().clone()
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

fn has_meta_name(lower: &str, name: &str) -> bool {
    let double = format!("name=\"{name}\"");
    let single = format!("name='{name}'");
    let mut from = 0;
    while let Some(rel) = lower[from..].find("<meta") {
        let start = from + rel;
        let after_tag = lower[start + 5..].as_bytes().first().copied();
        if !matches!(after_tag, Some(b' ' | b'\t' | b'\r' | b'\n' | b'/')) {
            from = start + 5;
            continue;
        }
        let end = match lower[start..].find('>') {
            Some(off) => start + off,
            None => return false,
        };
        let tag = &lower[start..end];
        if tag.contains(&double) || tag.contains(&single) {
            return true;
        }
        from = end + 1;
    }
    false
}

fn find_meta_charset_end(lower: &str) -> Option<usize> {
    let head_close = lower.find("</head>");
    let mut from = 0;
    while let Some(rel) = lower[from..].find("<meta") {
        let start = from + rel;
        if head_close.is_some_and(|close| start >= close) {
            break;
        }
        let after_tag = lower[start + 5..].as_bytes().first().copied();
        if !matches!(after_tag, Some(b' ' | b'\t' | b'\r' | b'\n' | b'/')) {
            from = start + 5;
            continue;
        }
        let end = lower[start..].find('>')? + start;
        if lower[start..end].contains("charset") {
            return Some(end + 1);
        }
        from = end + 1;
    }
    None
}

fn find_head_insert_pos(lower: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(rel) = lower[from..].find("<head") {
        let start = from + rel;
        let next = lower[start + 5..].as_bytes().first().copied();
        if matches!(next, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n' | b'/')) {
            let head_end = lower[start..].find('>').map(|off| start + off + 1)?;
            return Some(
                find_meta_charset_end(lower)
                    .filter(|&charset_end| charset_end >= head_end)
                    .unwrap_or(head_end),
            );
        }
        from = start + 5;
    }
    None
}

fn find_baked_kit_ranges(lower: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut from = 0;
    while from < lower.len() {
        let next_style = lower[from..]
            .find("<style")
            .map(|off| (from + off, "style"));
        let next_script = lower[from..]
            .find("<script")
            .map(|off| (from + off, "script"));
        let Some((start, tag)) = (match (next_style, next_script) {
            (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }) else {
            break;
        };

        let after_name = start + 1 + tag.len();
        let next_byte = lower.as_bytes().get(after_name).copied();
        if !matches!(next_byte, Some(b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/')) {
            from = after_name;
            continue;
        }

        let Some(open_end_rel) = lower[after_name..].find('>') else {
            break;
        };
        let open_end = after_name + open_end_rel;
        let attrs = &lower[after_name..open_end];
        let is_tagged_kit = attrs.contains("data-axome-kit");

        let close_needle = if tag == "style" {
            "</style>"
        } else {
            "</script>"
        };
        let Some(close_rel) = lower[open_end + 1..].find(close_needle) else {
            break;
        };
        let block_end = open_end + 1 + close_rel + close_needle.len();

        if is_tagged_kit {
            ranges.push((start, block_end));
        }
        from = block_end;
    }
    ranges
}

fn remove_ranges(input: &str, ranges: &[(usize, usize)]) -> String {
    let removed: usize = ranges.iter().map(|(s, e)| e - s).sum();
    let mut out = String::with_capacity(input.len() - removed);
    let mut cursor = 0;
    for &(start, end) in ranges {
        out.push_str(&input[cursor..start]);
        cursor = end;
    }
    out.push_str(&input[cursor..]);
    out
}

fn format_css_vars(slot: &BrowserThemeSlot) -> String {
    let mut out = String::new();
    for (k, v) in &slot.css_vars {
        if k.starts_with("--color-") || k.starts_with("--shadow-") {
            out.push_str(k);
            out.push(':');
            out.push_str(v);
            out.push(';');
        }
    }
    out
}

fn escape_script_json(json: &str) -> String {
    json.replace("</", "<\\/")
}

/// Bakes `KIT_CSS`, theme CSS variables, `KIT_RUNTIME_JS`, and (for `axome-kit`) a
/// bottom-right dark/light toggle directly into standalone HTML so published artifacts
/// render identically outside Axome's desktop webview without any `file://` guard.
///
/// HTML that does not declare `<meta name="axome-kit">` or `<meta name="axome-theme">`
/// (case-insensitive) is returned untouched.
pub fn bake_html(html: &str, sync: &BrowserThemeSync) -> String {
    let lower = html.to_ascii_lowercase();
    let has_kit = has_meta_name(&lower, "axome-kit");
    let has_theme = has_kit || has_meta_name(&lower, "axome-theme");
    if !has_theme {
        return html.to_owned();
    }

    let ranges = find_baked_kit_ranges(&lower);
    let cleaned_html;
    let cleaned_lower;
    let (target_html, target_lower): (&str, &str) = if ranges.is_empty() {
        (html, &lower)
    } else {
        cleaned_html = remove_ranges(html, &ranges);
        cleaned_lower = remove_ranges(&lower, &ranges);
        (&cleaned_html, &cleaned_lower)
    };

    let initial_polarity = if sync.active_polarity == "light" {
        "light"
    } else {
        "dark"
    };
    let initial_slot = if initial_polarity == "light" {
        &sync.light
    } else {
        &sync.dark
    };

    let mut css = String::new();
    if has_kit {
        css.push_str(KIT_CSS);
        css.push('\n');
    }
    css.push_str(":root{color-scheme:");
    css.push_str(initial_polarity);
    css.push(';');
    css.push_str(&format_css_vars(initial_slot));
    css.push_str("}\nhtml[data-theme=\"dark\"]{color-scheme:dark;");
    css.push_str(&format_css_vars(&sync.dark));
    css.push_str("}\nhtml[data-theme=\"light\"]{color-scheme:light;");
    css.push_str(&format_css_vars(&sync.light));
    css.push_str("}\n");
    if has_kit {
        css.push_str("[data-axome-baked-toggle]{position:fixed;right:14px;bottom:14px;z-index:2147483647;padding:5px 10px;border-radius:999px;border:1px solid var(--color-edge-strong,var(--color-edge));background:var(--color-raised,var(--color-surface));color:var(--color-fg);font:500 11px/1 system-ui,-apple-system,sans-serif;cursor:pointer;opacity:0.82;box-shadow:var(--shadow-popover,none);}\n[data-axome-baked-toggle]:hover,[data-axome-baked-toggle]:focus-visible{opacity:1;outline:none;box-shadow:var(--shadow-focus-ring,var(--shadow-popover,none));}\n");
    }

    let dark_json =
        escape_script_json(&serde_json::to_string(&sync.dark).unwrap_or_else(|_| "{}".into()));
    let light_json =
        escape_script_json(&serde_json::to_string(&sync.light).unwrap_or_else(|_| "{}".into()));

    let toggle_js = if has_kit {
        r#"function mountToggle(){
  if(document.querySelector('[data-axome-baked-toggle]')||!document.body)return;
  var b=document.createElement('button');
  b.type='button';
  b.setAttribute('data-axome-baked-toggle','');
  function syncLabel(){b.textContent=current==='light'?'Dark':'Light';b.setAttribute('aria-label','Switch to '+(current==='light'?'dark':'light')+' theme');}
  syncLabel();
  b.addEventListener('click',function(){current=current==='light'?'dark':'light';axomeApplySlot(slots[current]);syncLabel();});
  document.body.appendChild(b);
}
if(document.readyState==='loading'){document.addEventListener('DOMContentLoaded',mountToggle,{once:true});}else{mountToggle();}"#
    } else {
        ""
    };

    let mut injected = String::new();
    if find_meta_charset_end(target_lower).is_none() {
        injected.push_str("<meta charset=\"utf-8\">");
    }
    injected.push_str("<style data-axome-kit>");
    injected.push_str(&css);
    injected.push_str("</style><script data-axome-kit>(() => {\nvar slots = { dark: ");
    injected.push_str(&dark_json);
    injected.push_str(", light: ");
    injected.push_str(&light_json);
    injected.push_str(" };\nvar current = ");
    injected.push_str(&serde_json::to_string(initial_polarity).unwrap());
    injected.push_str(";\n");
    injected.push_str(KIT_RUNTIME_JS);
    injected.push_str("\naxomeApplySlot(slots[current]);\naxomeWireTabs();\n");
    injected.push_str(toggle_js);
    injected.push_str("\n})();</script>");

    if let Some(pos) = find_head_insert_pos(target_lower) {
        let mut out = String::with_capacity(target_html.len() + injected.len());
        out.push_str(&target_html[..pos]);
        out.push_str(&injected);
        out.push_str(&target_html[pos..]);
        out
    } else {
        format!("<!doctype html><head>{injected}</head>{target_html}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axome_protocol::browser_kit::default_theme_sync;

    #[test]
    fn bake_html_leaves_plain_html_untouched() {
        let sync = default_theme_sync();
        let plain = "<!doctype html><html><head><title>Plain</title></head><body>Hi</body></html>";
        assert_eq!(bake_html(plain, &sync), plain);
    }

    #[test]
    fn bake_html_inlines_kit_theme_and_toggle_for_axome_kit() {
        let mut sync = default_theme_sync();
        sync.active_polarity = "light".into();
        let input = "<!doctype html><html><HEAD><META NAME=\"axome-kit\" content=\"1\"></HEAD><body><div data-tabs></div></body></html>";
        let out = bake_html(input, &sync);
        assert!(out.contains("<meta charset=\"utf-8\">"));
        assert!(out.contains("<style data-axome-kit>"));
        assert!(out.contains(KIT_CSS));
        assert!(out.contains("html[data-theme=\"dark\"]{color-scheme:dark;"));
        assert!(out.contains("html[data-theme=\"light\"]{color-scheme:light;"));
        assert!(out.contains(":root{color-scheme:light;"));
        assert!(out.contains("axomeApplySlot(slots[current]);"));
        assert!(out.contains("axomeWireTabs();"));
        assert!(out.contains("data-axome-baked-toggle"));
        assert!(!out.contains("location.protocol !== 'file:'"));
        assert!(out.contains("var current = \"light\";"));
    }

    #[test]
    fn bake_html_skips_kit_css_and_toggle_for_theme_only_and_wraps_fragments() {
        let sync = default_theme_sync();
        let fragment = "<meta name='axome-theme'><h1>Hello</h1>";
        let out = bake_html(fragment, &sync);
        assert!(out.starts_with("<!doctype html><head><meta charset=\"utf-8\">"));
        assert!(out.contains("<style data-axome-kit>"));
        assert!(!out.contains(".grid-3 {"));
        assert!(!out.contains("data-axome-baked-toggle"));
        assert!(out.contains("axomeApplySlot(slots[current]);"));
        assert!(out.ends_with(fragment));
    }

    #[test]
    fn bake_html_preserves_existing_charset() {
        let sync = default_theme_sync();
        let input = "<html><head><meta charset=\"utf-8\"><meta name=\"axome-theme\"></head><body></body></html>";
        let out = bake_html(input, &sync);
        assert_eq!(out.matches("charset").count(), 1);
    }

    #[test]
    fn bake_html_is_idempotent_and_replaces_existing_kit_blocks() {
        let mut dark = default_theme_sync();
        dark.active_polarity = "dark".into();
        let mut light = default_theme_sync();
        light.active_polarity = "light".into();

        let input = "<!doctype html><html><head><meta name=\"axome-kit\"><style>.user{color:red}</style><script>window.user=1;</script></head><body>Hi</body></html>";
        let baked_dark = bake_html(input, &dark);
        let baked_light = bake_html(&baked_dark, &light);

        assert_eq!(baked_light.matches("<style data-axome-kit>").count(), 1);
        assert_eq!(baked_light.matches("<script data-axome-kit>").count(), 1);
        assert_eq!(baked_light.matches("function mountToggle()").count(), 1);
        assert!(baked_light.contains(":root{color-scheme:light;"));
        assert!(baked_light.contains("var current = \"light\";"));
        assert!(baked_light.contains("<style>.user{color:red}</style>"));
        assert!(baked_light.contains("<script>window.user=1;</script>"));
        assert_eq!(baked_light, bake_html(input, &light));
        assert_eq!(bake_html(&baked_light, &light), baked_light);
    }
}
