//! Dual theme system (`Axome` warm design tokens + `Terminal` ANSI-16 palette)
//! built natively on Ratatui [`Style`], [`Span`], and [`Line`].
//!
//! Header, composer, and user messages use solid surfaces; the transcript body,
//! status bar, drawer, overlays, and code blocks stay transparent so the
//! terminal controls the canvas background.

use std::path::{Path, PathBuf};

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::markdown::MarkdownRenderer;

/// Active CLI color theme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    /// Authentic desktop Axome warm design tokens (`src/app.css`), transparent background.
    #[default]
    Axome,
    /// Standard 16-color ANSI codes (`30-37`, `90-97`) following the user's terminal theme.
    Terminal,
}

impl ThemeMode {
    pub fn toggle(self) -> Self {
        match self {
            Self::Axome => Self::Terminal,
            Self::Terminal => Self::Axome,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Axome => "Axome",
            Self::Terminal => "Terminal",
        }
    }

    pub fn parse_name(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "axome" | "og" | "default" => Some(Self::Axome),
            "terminal" | "ansi" | "system" => Some(Self::Terminal),
            _ => None,
        }
    }
}

/// Terminal color capability level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorDepth {
    None,
    Ansi16,
    TrueColor,
}

/// Detected terminal display capabilities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalCaps {
    pub plain: bool,
    pub unicode: bool,
    pub color_depth: ColorDepth,
}

impl TerminalCaps {
    pub fn detect() -> Self {
        let no_color = std::env::var_os("NO_COLOR").is_some();
        let term = std::env::var("TERM").unwrap_or_default();
        let plain = no_color || term.eq_ignore_ascii_case("dumb");

        let color_depth = if plain {
            ColorDepth::None
        } else {
            let colorterm = std::env::var("COLORTERM")
                .unwrap_or_default()
                .to_ascii_lowercase();
            if colorterm.contains("truecolor")
                || colorterm.contains("24bit")
                || term.contains("direct")
                || term.contains("kitty")
                || term.contains("ghostty")
                || term.contains("wezterm")
            {
                ColorDepth::TrueColor
            } else {
                ColorDepth::Ansi16
            }
        };

        let locale = std::env::var("LC_ALL")
            .or_else(|_| std::env::var("LC_CTYPE"))
            .or_else(|_| std::env::var("LANG"))
            .unwrap_or_default()
            .to_ascii_lowercase();
        let unicode = !term.eq_ignore_ascii_case("dumb")
            && (locale.is_empty() || locale.contains("utf-8") || locale.contains("utf8"));

        Self {
            plain,
            unicode,
            color_depth,
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct CliPrefs {
    #[serde(default)]
    pub theme: ThemeMode,
    #[serde(default = "default_true")]
    pub show_images: bool,
    #[serde(default = "default_true")]
    pub project_colors: bool,
}

impl Default for CliPrefs {
    fn default() -> Self {
        Self {
            theme: ThemeMode::default(),
            show_images: true,
            project_colors: true,
        }
    }
}

fn cli_prefs_path(config_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = config_dir {
        return Some(dir.join("cli.json"));
    }
    let home = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(home.join("axome").join("cli.json"))
}

pub fn load_cli_prefs(config_dir: Option<&Path>) -> CliPrefs {
    let Some(path) = cli_prefs_path(config_dir) else {
        return CliPrefs::default();
    };
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<CliPrefs>(&raw).ok())
        .unwrap_or_default()
}

pub fn save_cli_prefs(config_dir: Option<&Path>, prefs: CliPrefs) {
    let Some(path) = cli_prefs_path(config_dir) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(&prefs) {
        let _ = std::fs::write(path, json);
    }
}

/// Logical layout region used by [`Palette::surface_line`].
/// `Header`, `Composer`, and `ComposerIdle` use solid fills; the remaining
/// regions stay transparent so the terminal controls the canvas background.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Header,
    Status,
    Composer,
    ComposerIdle,
    Drawer,
    Modal,
    Popup,
}

// Desktop Axome design tokens from `src/app.css`.
pub(crate) const AX_GROUND: Color = Color::Rgb(19, 19, 19); // --color-ground #131313
pub(crate) const AX_SURFACE: Color = Color::Rgb(32, 28, 26); // --color-surface #201c1a
pub(crate) const AX_RAISED: Color = Color::Rgb(47, 41, 38); // --color-raised #2f2926
pub(crate) const AX_BRIGHT: Color = Color::Rgb(255, 243, 239); // --color-bright #fff3ef
pub(crate) const AX_MUTED: Color = Color::Rgb(165, 156, 153); // --color-muted #a59c99
pub(crate) const AX_SUBTLE: Color = Color::Rgb(110, 104, 100); // --color-subtle #6e6864
pub(crate) const AX_EDGE: Color = Color::Rgb(74, 64, 58); // --color-edge-strong #4a403a
pub(crate) const AX_ACCENT: Color = Color::Rgb(255, 181, 159); // --color-accent #ffb59f
pub(crate) const AX_ACCENT_DIM: Color = Color::Rgb(242, 157, 132); // --color-accent-dim #f29d84
pub(crate) const AX_TEAL: Color = Color::Rgb(127, 219, 202); // --color-teal #7fdbca
pub(crate) const AX_PURPLE: Color = Color::Rgb(196, 167, 255); // --color-purple #c4a7ff
pub(crate) const AX_INFO: Color = Color::Rgb(143, 180, 255); // --color-info #8fb4ff
pub(crate) const AX_SUCCESS: Color = Color::Rgb(152, 255, 127); // --color-success #98ff7f
pub(crate) const AX_WARNING: Color = Color::Rgb(255, 229, 114); // --color-warning #ffe572
pub(crate) const AX_DANGER: Color = Color::Rgb(255, 118, 114); // --color-danger #ff7672
pub(crate) const AX_SELECTION: Color = Color::Rgb(124, 45, 21); // --color-selection #7c2d15
pub(crate) const AX_WARM: Color = Color::Rgb(118, 55, 36); // --color-warm #763724
pub(crate) const AX_STRIPE: Color = Color::Rgb(255, 150, 117); // beetle center stripe #ff9675

/// Balanced per-project color ramp derived from desktop Axome's deterministic
/// OKLCH `getPathColor(folder)` (`src/lib/utils/pathColor.ts`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProjectTone {
    /// Exact desktop `getPathColor(folder)` sRGB color.
    pub accent: Color,
    /// Secondary accent & shaded shell tone along the same OKLCH hue.
    pub accent_dim: Color,
    /// Slightly richer stripe tone for the new-session beetle emblem.
    pub stripe: Color,
    /// Deep moody base for the tidal stipple (same luminance role as `--color-warm`).
    pub warm: Color,
    /// Whisper-tinted dark header/idle-composer fill (~6% project hue over charcoal).
    pub surface: Color,
    /// Whisper-tinted focused composer fill (~6% project hue over raised charcoal).
    pub raised: Color,
}

fn fmix32(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2_ae35);
    h ^= h >> 16;
    h
}

fn hash_path(s: &str) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for unit in s.encode_utf16() {
        hash ^= u32::from(unit);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    fmix32(hash)
}

fn normalize_path_for_color(path: &str) -> String {
    let raw = if path.is_empty() { "/" } else { path };
    let slashed = raw.replace('\\', "/");
    let local = if let Some(rest) = slashed.strip_prefix("axome://") {
        rest.find('/').map(|idx| &rest[idx..]).unwrap_or(&slashed)
    } else {
        &slashed
    };
    let mut collapsed = String::with_capacity(local.len());
    let mut prev_slash = false;
    for ch in local.chars() {
        if ch == '/' {
            if !prev_slash {
                collapsed.push('/');
            }
            prev_slash = true;
        } else {
            collapsed.push(ch);
            prev_slash = false;
        }
    }
    if collapsed.len() > 1 && collapsed.ends_with('/') {
        collapsed.pop();
    }
    collapsed
}

/// Computes desktop Axome's exact `oklch(L C H)` tuple for `path`.
pub(crate) fn path_oklch(path: &str) -> (f64, f64, f64) {
    let normalized = normalize_path_for_color(path);
    let hash = hash_path(&normalized);
    let max_u32 = f64::from(u32::MAX);
    let hue = (f64::from(hash) / max_u32) * 360.0;
    let lightness = 0.65 + (f64::from(fmix32(hash ^ 0x9e37_79b9)) / max_u32) * 0.15;
    let chroma = 0.10 + (f64::from(fmix32(hash ^ 0x243f_6a88)) / max_u32) * 0.08;
    (lightness, chroma, hue)
}

fn oklch_to_linear_srgb(l: f64, c: f64, h_rad: f64) -> (f64, f64, f64) {
    let a = c * h_rad.cos();
    let b = c * h_rad.sin();
    let l_ = l + 0.396_337_777_4 * a + 0.215_803_757_3 * b;
    let m_ = l - 0.105_561_345_8 * a - 0.063_854_172_8 * b;
    let s_ = l - 0.089_484_177_5 * a - 1.291_485_548_0 * b;
    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;
    (
        4.076_741_662_1 * l3 - 3.307_711_591_3 * m3 + 0.230_969_929_2 * s3,
        -1.268_438_004_6 * l3 + 2.609_757_401_1 * m3 - 0.341_319_396_5 * s3,
        -0.004_196_086_3 * l3 - 0.703_418_614_7 * m3 + 1.707_614_701_0 * s3,
    )
}

fn linear_to_srgb_u8(x: f64) -> u8 {
    let c = x.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn oklch_to_rgb(l: f64, c: f64, h_deg: f64) -> Color {
    let h_rad = h_deg.to_radians();
    let in_gamut = |(r, g, b): (f64, f64, f64)| {
        (0.0..=1.0).contains(&r) && (0.0..=1.0).contains(&g) && (0.0..=1.0).contains(&b)
    };
    let mut rgb = oklch_to_linear_srgb(l, c, h_rad);
    if !in_gamut(rgb) {
        let mut lo = 0.0;
        let mut hi = c;
        for _ in 0..10 {
            let mid = (lo + hi) * 0.5;
            if in_gamut(oklch_to_linear_srgb(l, mid, h_rad)) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        rgb = oklch_to_linear_srgb(l, lo, h_rad);
    }
    Color::Rgb(
        linear_to_srgb_u8(rgb.0),
        linear_to_srgb_u8(rgb.1),
        linear_to_srgb_u8(rgb.2),
    )
}

fn tint_dark_surface(base: (u8, u8, u8), accent: Color, weight: f32) -> Color {
    let Color::Rgb(ar, ag, ab) = accent else {
        return Color::Rgb(base.0, base.1, base.2);
    };
    let mix = |b: u8, a: u8| -> u8 {
        (f32::from(b) * (1.0 - weight) + f32::from(a) * weight)
            .clamp(0.0, 255.0)
            .round() as u8
    };
    Color::Rgb(mix(base.0, ar), mix(base.1, ag), mix(base.2, ab))
}

impl ProjectTone {
    pub fn for_path(path: &str) -> Self {
        let (l, c, h) = path_oklch(path);
        let accent = oklch_to_rgb(l, c, h);
        let accent_dim = oklch_to_rgb((l - 0.10).clamp(0.50, 0.72), (c * 0.90).max(0.08), h);
        let stripe = oklch_to_rgb((l - 0.06).clamp(0.54, 0.75), (c * 1.15).min(0.22), h);
        let warm = oklch_to_rgb(0.41, (c * 0.70).clamp(0.06, 0.11), h);
        // Mix into neutral dark charcoal so cool project hues get clean slate-tinted
        // surfaces rather than muddying against warm brown.
        let surface = tint_dark_surface((26, 25, 25), accent, 0.06);
        let raised = tint_dark_surface((40, 38, 38), accent, 0.07);
        Self {
            accent,
            accent_dim,
            stripe,
            warm,
            surface,
            raised,
        }
    }
}

/// Styling helper supporting both `ThemeMode::Axome` (warm Axome truecolor
/// tokens on transparent background, optionally tinted to the active project)
/// and `ThemeMode::Terminal` (ANSI-16).
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub caps: TerminalCaps,
    pub mode: ThemeMode,
    pub project: Option<ProjectTone>,
}

impl Palette {
    pub fn with_mode(mode: ThemeMode) -> Self {
        Self {
            caps: TerminalCaps::detect(),
            mode,
            project: None,
        }
    }

    pub fn set_mode(&mut self, mode: ThemeMode) {
        self.mode = mode;
    }

    pub fn set_project(&mut self, folder: Option<&str>) {
        self.project = folder.map(ProjectTone::for_path);
    }

    pub(crate) fn accent_rgb(&self) -> Color {
        self.project.map_or(AX_ACCENT, |p| p.accent)
    }

    pub(crate) fn accent_dim_rgb(&self) -> Color {
        self.project.map_or(AX_ACCENT_DIM, |p| p.accent_dim)
    }

    pub(crate) fn accent_stripe_rgb(&self) -> Color {
        self.project.map_or(AX_STRIPE, |p| p.stripe)
    }

    pub(crate) fn warm_rgb(&self) -> Color {
        self.project.map_or(AX_WARM, |p| p.warm)
    }

    pub(crate) fn surface_rgb(&self) -> Color {
        self.project.map_or(AX_SURFACE, |p| p.surface)
    }

    pub(crate) fn raised_rgb(&self) -> Color {
        self.project.map_or(AX_RAISED, |p| p.raised)
    }

    pub fn markdown_renderer(&self) -> MarkdownRenderer {
        MarkdownRenderer::new(*self)
    }

    pub fn plain(&self) -> bool {
        self.caps.plain || self.caps.color_depth == ColorDepth::None
    }

    pub(crate) fn use_axome_rgb(&self) -> bool {
        !self.plain()
            && self.mode == ThemeMode::Axome
            && self.caps.color_depth == ColorDepth::TrueColor
    }

    fn fg_style(&self, rgb: Color, ansi: Style) -> Style {
        if self.plain() {
            Style::default()
        } else if self.use_axome_rgb() {
            Style::default().fg(rgb)
        } else {
            ansi
        }
    }

    fn bold_fg_style(&self, rgb: Color, ansi: Style) -> Style {
        if self.plain() {
            Style::default()
        } else if self.use_axome_rgb() {
            Style::default().fg(rgb).add_modifier(Modifier::BOLD)
        } else {
            ansi
        }
    }

    fn pill_style(&self, rgb: Color, ansi_fg: Color) -> Style {
        if self.plain() {
            Style::default()
        } else if self.use_axome_rgb() {
            Style::default()
                .fg(rgb)
                .add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            Style::default()
                .fg(ansi_fg)
                .add_modifier(Modifier::BOLD | Modifier::REVERSED)
        }
    }

    pub fn surface_style(&self, surface: Surface) -> Option<Style> {
        if self.plain() {
            return None;
        }
        match surface {
            Surface::Header => Some(Style::default().bg(if self.use_axome_rgb() {
                self.surface_rgb()
            } else {
                Color::Black
            })),
            Surface::Composer => Some(Style::default().bg(if self.use_axome_rgb() {
                self.raised_rgb()
            } else {
                Color::Black
            })),
            Surface::ComposerIdle => Some(Style::default().bg(if self.use_axome_rgb() {
                self.surface_rgb()
            } else {
                Color::Black
            })),
            Surface::Status | Surface::Drawer | Surface::Modal | Surface::Popup => None,
        }
    }

    /// Fits a line onto a layout region. Header and composer receive a solid
    /// surface fill; all other regions stay transparent (terminal default bg).
    pub fn surface_line(
        &self,
        line: Line<'static>,
        surface: Surface,
        width: usize,
    ) -> Line<'static> {
        let fitted = pad_line(line, width);
        let Some(bg_style) = self.surface_style(surface) else {
            return fitted;
        };
        apply_line_bg(fitted, bg_style)
    }

    /// Thin solid top edge for the composer (`▄` lower half-block in the
    /// composer surface color over transparent default background).
    pub fn composer_cap_top(&self, focused: bool, width: usize) -> Line<'static> {
        let c = if focused {
            self.raised_rgb()
        } else {
            self.surface_rgb()
        };
        self.half_block_cap(c, Color::Black, width, "▄")
    }

    /// Thin solid bottom edge for the composer (`▀` upper half-block in the
    /// composer surface color over transparent default background).
    pub fn composer_cap_bottom(&self, focused: bool, width: usize) -> Line<'static> {
        let c = if focused {
            self.raised_rgb()
        } else {
            self.surface_rgb()
        };
        self.half_block_cap(c, Color::Black, width, "▀")
    }

    /// Thin solid top edge for a user message (`▄` in the user fill color).
    pub fn user_cap_top(&self, width: usize) -> Line<'static> {
        self.half_block_cap(AX_TEAL, Color::Cyan, width, "▄")
    }

    /// Thin solid bottom edge for a user message (`▀` in the user fill color).
    pub fn user_cap_bottom(&self, width: usize) -> Line<'static> {
        self.half_block_cap(AX_TEAL, Color::Cyan, width, "▀")
    }

    fn half_block_cap(
        &self,
        rgb: Color,
        ansi_fg: Color,
        width: usize,
        glyph: &str,
    ) -> Line<'static> {
        if !self.caps.unicode || self.plain() {
            return self.divider(width);
        }
        let style = self.fg_style(rgb, Style::default().fg(ansi_fg));
        Line::from(Span::styled(glyph.repeat(width), style))
    }

    pub fn style_bright(&self) -> Style {
        self.bold_fg_style(AX_BRIGHT, Style::default().add_modifier(Modifier::BOLD))
    }

    pub fn style_dim(&self) -> Style {
        self.fg_style(AX_MUTED, Style::default().add_modifier(Modifier::DIM))
    }

    pub fn style_muted(&self) -> Style {
        self.fg_style(AX_SUBTLE, Style::default().fg(Color::DarkGray))
    }

    pub fn style_accent(&self) -> Style {
        self.bold_fg_style(
            self.accent_rgb(),
            Style::default()
                .fg(Color::Blue)
                .add_modifier(Modifier::BOLD),
        )
    }

    pub fn style_accent_soft(&self) -> Style {
        self.fg_style(self.accent_dim_rgb(), Style::default().fg(Color::Cyan))
    }

    pub fn style_violet(&self) -> Style {
        self.fg_style(AX_PURPLE, Style::default().fg(Color::Magenta))
    }

    pub fn style_ok(&self) -> Style {
        self.fg_style(AX_SUCCESS, Style::default().fg(Color::Green))
    }

    pub fn style_warn(&self) -> Style {
        self.fg_style(AX_WARNING, Style::default().fg(Color::Yellow))
    }

    pub fn style_err(&self) -> Style {
        self.fg_style(AX_DANGER, Style::default().fg(Color::Red))
    }

    pub fn style_chip(&self) -> Style {
        self.fg_style(AX_INFO, Style::default().fg(Color::Cyan))
    }

    pub fn style_keyword_chip(&self) -> Style {
        self.bold_fg_style(
            AX_WARNING,
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )
    }

    pub fn style_ghost(&self) -> Style {
        if self.plain() {
            Style::default()
        } else if self.use_axome_rgb() {
            Style::default()
                .fg(AX_SUBTLE)
                .add_modifier(Modifier::ITALIC)
        } else {
            Style::default()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::ITALIC)
        }
    }

    pub fn style_border(&self) -> Style {
        self.fg_style(AX_EDGE, Style::default().fg(Color::DarkGray))
    }

    pub fn style_border_focus(&self) -> Style {
        self.fg_style(self.accent_rgb(), Style::default().fg(Color::Blue))
    }

    pub fn bright(&self, text: impl Into<String>) -> Span<'static> {
        Span::styled(text.into(), self.style_bright())
    }

    pub fn dim(&self, text: impl Into<String>) -> Span<'static> {
        Span::styled(text.into(), self.style_dim())
    }

    pub fn muted(&self, text: impl Into<String>) -> Span<'static> {
        Span::styled(text.into(), self.style_muted())
    }

    pub fn accent(&self, text: impl Into<String>) -> Span<'static> {
        Span::styled(text.into(), self.style_accent())
    }

    pub fn accent_soft(&self, text: impl Into<String>) -> Span<'static> {
        Span::styled(text.into(), self.style_accent_soft())
    }

    pub fn violet(&self, text: impl Into<String>) -> Span<'static> {
        Span::styled(text.into(), self.style_violet())
    }

    pub fn ok(&self, text: impl Into<String>) -> Span<'static> {
        Span::styled(text.into(), self.style_ok())
    }

    pub fn warn(&self, text: impl Into<String>) -> Span<'static> {
        Span::styled(text.into(), self.style_warn())
    }

    pub fn err(&self, text: impl Into<String>) -> Span<'static> {
        Span::styled(text.into(), self.style_err())
    }

    pub fn chip(&self, text: impl Into<String>) -> Span<'static> {
        Span::styled(text.into(), self.style_chip())
    }

    pub fn keyword_chip(&self, text: impl Into<String>) -> Span<'static> {
        Span::styled(text.into(), self.style_keyword_chip())
    }

    pub fn ghost(&self, text: impl Into<String>) -> Span<'static> {
        if self.plain() {
            Span::raw(String::new())
        } else {
            Span::styled(text.into(), self.style_ghost())
        }
    }

    pub fn border(&self, text: impl Into<String>) -> Span<'static> {
        Span::styled(text.into(), self.style_border())
    }

    pub fn border_focus(&self, text: impl Into<String>) -> Span<'static> {
        Span::styled(text.into(), self.style_border_focus())
    }

    pub fn user_badge(&self, text: impl Into<String>) -> Span<'static> {
        Span::styled(text.into(), self.pill_style(AX_TEAL, Color::Cyan))
    }

    pub fn mode_badge(&self, text: impl Into<String>) -> Span<'static> {
        Span::styled(text.into(), self.pill_style(AX_WARNING, Color::Yellow))
    }

    pub fn persona_badge(&self, text: impl Into<String>) -> Span<'static> {
        Span::styled(text.into(), self.pill_style(AX_PURPLE, Color::Magenta))
    }

    pub fn skill_badge(&self, text: impl Into<String>) -> Span<'static> {
        Span::styled(text.into(), self.pill_style(AX_SUCCESS, Color::Green))
    }

    pub fn ext_badge(&self, text: impl Into<String>) -> Span<'static> {
        Span::styled(text.into(), self.pill_style(AX_PURPLE, Color::Magenta))
    }

    pub fn role_badge(&self, text: impl Into<String>) -> Span<'static> {
        Span::styled(text.into(), self.pill_style(AX_INFO, Color::Cyan))
    }

    pub fn focus_pill(&self, text: impl Into<String>) -> Span<'static> {
        Span::styled(text.into(), self.pill_style(self.accent_rgb(), Color::Blue))
    }

    /// Full-width solid user message row using the user tag's teal/cyan fill
    /// with crisp dark/inverted text for high readability.
    pub fn user_message_line(&self, line: Line<'static>, width: usize) -> Line<'static> {
        let fitted = pad_line(line, width);
        if self.plain() {
            return fitted;
        }
        let base = if self.use_axome_rgb() {
            Style::default().fg(AX_GROUND).bg(AX_TEAL)
        } else {
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::REVERSED)
        };
        apply_line_base(fitted, base)
    }

    pub fn selected_line(&self, line: Line<'static>, width: usize) -> Line<'static> {
        if self.plain() {
            let mut spans = vec![Span::raw("> ")];
            spans.extend(line.spans);
            return pad_line(Line::from(spans), width);
        }
        let fitted = pad_line(line, width);
        let base = if self.use_axome_rgb() {
            Style::default().fg(AX_BRIGHT).bg(AX_SELECTION)
        } else {
            Style::default().add_modifier(Modifier::REVERSED)
        };
        apply_line_base(fitted, base)
    }

    pub fn header_bar(
        &self,
        left: Line<'static>,
        right: Line<'static>,
        width: usize,
    ) -> Line<'static> {
        let joined = join_left_right(left, right, width);
        self.surface_line(joined, Surface::Header, width)
    }

    pub fn status_bar(
        &self,
        left: Line<'static>,
        right: Line<'static>,
        width: usize,
    ) -> Line<'static> {
        let joined = join_left_right(left, right, width);
        self.surface_line(joined, Surface::Status, width)
    }

    pub fn divider(&self, width: usize) -> Line<'static> {
        let ch = if self.caps.unicode { "─" } else { "-" };
        Line::from(Span::styled(ch.repeat(width), self.style_border()))
    }

    pub fn labeled_rule(&self, label: &str, width: usize) -> Line<'static> {
        let ch = if self.caps.unicode { "─" } else { "-" };
        let label_w = visible_width(label);
        if width <= label_w + 4 {
            return Line::from(self.dim(truncate_str(label, width, Some("…"))));
        }
        let side = (width - label_w - 2) / 2;
        let right = width - label_w - 2 - side;
        Line::from(vec![
            Span::styled(ch.repeat(side), self.style_border()),
            Span::raw(" "),
            self.dim(label.to_owned()),
            Span::raw(" "),
            Span::styled(ch.repeat(right), self.style_border()),
        ])
    }
}

/// Applies `bg_style`'s background to every span in `line` that does not
/// already specify its own background, leaving foregrounds & modifiers intact.
fn apply_line_bg(mut line: Line<'static>, bg_style: Style) -> Line<'static> {
    let Some(bg) = bg_style.bg else {
        return line;
    };
    for span in &mut line.spans {
        if span.style.bg.is_none() {
            span.style = span.style.bg(bg);
        }
    }
    line
}

/// Applies a base style (fg/bg/modifiers) underneath each span's own overrides.
fn apply_line_base(mut line: Line<'static>, base: Style) -> Line<'static> {
    for span in &mut line.spans {
        span.style = base.patch(span.style);
    }
    line
}

/// Display width in terminal cells of plain text (no ANSI escapes).
pub fn visible_width(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

/// Extracts concatenated plain text from a [`Line`].
#[cfg(test)]
pub fn line_plain_text(line: &Line<'_>) -> String {
    line.spans.iter().map(|s| s.content.as_ref()).collect()
}

/// Truncates a plain string to at most `width` terminal cells.
pub fn truncate_str(s: &str, width: usize, ellipsis: Option<&str>) -> String {
    if width == 0 {
        return String::new();
    }
    if visible_width(s) <= width {
        return s.to_owned();
    }
    let ell = ellipsis.unwrap_or("");
    let ell_w = visible_width(ell);
    if ell_w >= width {
        return take_prefix_cells(ell, width);
    }
    let budget = width - ell_w;
    let mut out = take_prefix_cells(s, budget);
    out.push_str(ell);
    out
}

fn take_prefix_cells(s: &str, max_cells: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for g in s.graphemes(true) {
        let gw = visible_width(g);
        if used + gw > max_cells {
            break;
        }
        out.push_str(g);
        used += gw;
    }
    out
}

/// Truncates a styled [`Line`] to at most `width` terminal cells.
pub fn truncate_line(line: Line<'static>, width: usize, ellipsis: Option<&str>) -> Line<'static> {
    if width == 0 {
        return Line::default();
    }
    if line.width() <= width {
        return line;
    }
    let ell = ellipsis.unwrap_or("");
    let ell_w = visible_width(ell);
    if ell_w >= width {
        return Line::from(Span::raw(take_prefix_cells(ell, width)));
    }
    let budget = width - ell_w;
    let mut spans = Vec::new();
    let mut used = 0usize;
    let mut last_style = Style::default();

    for span in line.spans {
        let sw = visible_width(&span.content);
        if used + sw <= budget {
            last_style = span.style;
            used += sw;
            spans.push(span);
        } else {
            let rem = budget.saturating_sub(used);
            if rem > 0 {
                let clipped = take_prefix_cells(&span.content, rem);
                if !clipped.is_empty() {
                    last_style = span.style;
                    spans.push(Span::styled(clipped, span.style));
                }
            }
            break;
        }
    }
    if !ell.is_empty() {
        spans.push(Span::styled(ell.to_owned(), last_style));
    }
    Line::from(spans)
}

/// Pads or truncates a [`Line`] to an exact visible cell `width`.
pub fn pad_line(line: Line<'static>, width: usize) -> Line<'static> {
    if width == 0 {
        return Line::default();
    }
    let mut fitted = if line.width() > width {
        truncate_line(line, width, Some("…"))
    } else {
        line
    };
    let w = fitted.width();
    if w < width {
        fitted.spans.push(Span::raw(" ".repeat(width - w)));
    }
    fitted
}

/// Joins left and right [`Line`] segments onto a single line of exact `width`.
pub fn join_left_right(left: Line<'static>, right: Line<'static>, width: usize) -> Line<'static> {
    if width == 0 {
        return Line::default();
    }
    let rw = right.width();
    if rw >= width {
        return pad_line(right, width);
    }
    let max_left = width.saturating_sub(rw + 1);
    let left_fit = if left.width() > max_left {
        truncate_line(left, max_left, Some("…"))
    } else {
        left
    };
    let lw = left_fit.width();
    let gap = width.saturating_sub(lw + rw);
    let mut spans = left_fit.spans;
    if gap > 0 {
        spans.push(Span::raw(" ".repeat(gap)));
    }
    spans.extend(right.spans);
    Line::from(spans)
}

/// Word-wraps a plain string into lines of at most `width` terminal cells.
pub fn wrap_text(s: &str, width: usize) -> Vec<String> {
    let w = width.max(1);
    let mut out = Vec::new();
    for raw_line in s.split('\n') {
        let raw_line = raw_line.trim_end_matches('\r');
        if raw_line.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut cur_w = 0usize;

        for token in split_wrap_tokens(raw_line) {
            let tw = visible_width(token);
            if cur_w > 0 && cur_w + tw > w {
                out.push(current.trim_end().to_owned());
                current.clear();
                cur_w = 0;
                if token.trim().is_empty() {
                    continue;
                }
            }
            if tw > w {
                for g in token.graphemes(true) {
                    let gw = visible_width(g);
                    if cur_w > 0 && cur_w + gw > w {
                        out.push(std::mem::take(&mut current));
                        cur_w = 0;
                    }
                    current.push_str(g);
                    cur_w += gw;
                }
            } else {
                current.push_str(token);
                cur_w += tw;
            }
        }
        out.push(current);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

/// Word-wraps a styled [`Line`] into styled lines of at most `width` cells.
pub fn wrap_line(line: Line<'static>, width: usize) -> Vec<Line<'static>> {
    let w = width.max(1);
    if line.spans.is_empty() {
        return vec![Line::default()];
    }
    if line.width() <= w && !line.spans.iter().any(|s| s.content.contains(['\r', '\n'])) {
        return vec![line];
    }

    let mut out: Vec<Line<'static>> = Vec::new();
    let mut cur_spans: Vec<Span<'static>> = Vec::new();
    let mut cur_w = 0usize;

    for span in line.spans {
        let style = span.style;
        let parts: Vec<&str> = span.content.split('\n').collect();
        for (part_idx, raw_part) in parts.iter().enumerate() {
            if part_idx > 0 {
                out.push(Line::from(std::mem::take(&mut cur_spans)));
                cur_w = 0;
            }
            let part = raw_part.trim_end_matches('\r');
            for token in split_wrap_tokens(part) {
                let tw = visible_width(token);
                if cur_w > 0 && cur_w + tw > w {
                    out.push(Line::from(std::mem::take(&mut cur_spans)));
                    cur_w = 0;
                    if token.trim().is_empty() {
                        continue;
                    }
                }
                if tw > w {
                    for g in token.graphemes(true) {
                        let gw = visible_width(g);
                        if cur_w > 0 && cur_w + gw > w {
                            out.push(Line::from(std::mem::take(&mut cur_spans)));
                            cur_w = 0;
                        }
                        push_styled_text(&mut cur_spans, g, style);
                        cur_w += gw;
                    }
                } else {
                    push_styled_text(&mut cur_spans, token, style);
                    cur_w += tw;
                }
            }
        }
    }

    if !cur_spans.is_empty() || out.is_empty() {
        out.push(Line::from(cur_spans));
    }
    out
}

fn push_styled_text(spans: &mut Vec<Span<'static>>, text: &str, style: Style) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = spans.last_mut() {
        if last.style == style {
            last.content.to_mut().push_str(text);
            return;
        }
    }
    spans.push(Span::styled(text.to_owned(), style));
}

fn split_wrap_tokens(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut in_ws = None;
    for (idx, ch) in s.char_indices() {
        let ws = ch.is_whitespace();
        match in_ws {
            None => in_ws = Some(ws),
            Some(prev) if prev != ws => {
                out.push(&s[start..idx]);
                start = idx;
                in_ws = Some(ws);
            }
            Some(_) => {}
        }
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// Joins a slice of [`Span`]s with a separator span into one [`Line`].
pub fn join_spans(items: Vec<Span<'static>>, sep: Span<'static>) -> Line<'static> {
    let mut out = Vec::with_capacity(items.len().saturating_mul(2));
    for (idx, item) in items.into_iter().enumerate() {
        if idx > 0 {
            out.push(sep.clone());
        }
        out.push(item);
    }
    Line::from(out)
}

/// Computes the inclusive-start, exclusive-end row range for a scrollbar thumb.
pub fn scrollbar_thumb(offset: usize, total: usize, viewport: usize) -> Option<(usize, usize)> {
    if total <= viewport || viewport == 0 {
        return None;
    }
    let thumb_len = ((viewport * viewport) / total).max(1).min(viewport);
    let max_offset = total - viewport;
    let track = viewport - thumb_len;
    let start = (offset.min(max_offset) * track)
        .checked_div(max_offset)
        .unwrap_or(0);
    Some((start, start + thumb_len))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_rgb(line: &Line<'_>) -> bool {
        line.spans.iter().any(|s| {
            matches!(s.style.fg, Some(Color::Rgb(_, _, _)))
                || matches!(s.style.bg, Some(Color::Rgb(_, _, _)))
        })
    }

    #[test]
    fn axome_theme_solid_header_composer_and_transparent_body() {
        let p = Palette {
            caps: TerminalCaps {
                plain: false,
                unicode: true,
                color_depth: ColorDepth::TrueColor,
            },
            mode: ThemeMode::Axome,
            project: None,
        };

        let hdr = p.header_bar(Line::from(" left "), Line::from(" right "), 40);
        let comp = p.surface_line(Line::from(" › hi"), Surface::Composer, 40);
        let user_row = p.user_message_line(Line::from("  hello"), 40);
        let user_top = p.user_cap_top(10);
        let user_bot = p.user_cap_bottom(10);
        let top = p.composer_cap_top(true, 10);
        let bot = p.composer_cap_bottom(true, 10);
        let st = p.status_bar(Line::from(" 3% "), Line::from(" Ctrl+P "), 40);

        assert!(hdr.spans.iter().all(|s| s.style.bg == Some(AX_SURFACE)));
        assert!(comp.spans.iter().all(|s| s.style.bg == Some(AX_RAISED)));
        assert!(user_row
            .spans
            .iter()
            .all(|s| s.style.bg == Some(AX_TEAL) && s.style.fg == Some(AX_GROUND)));
        assert_eq!(user_top.spans[0].style.fg, Some(AX_TEAL));
        assert_eq!(user_top.spans[0].style.bg, None);
        assert!(line_plain_text(&user_top).contains('▄'));
        assert!(line_plain_text(&user_bot).contains('▀'));
        assert_eq!(top.spans[0].style.fg, Some(AX_RAISED));
        assert_eq!(top.spans[0].style.bg, None);
        assert_eq!(bot.spans[0].style.fg, Some(AX_RAISED));
        assert_eq!(bot.spans[0].style.bg, None);
        assert!(st.spans.iter().all(|s| s.style.bg.is_none()));
        assert_eq!(p.accent("◆").style.fg, Some(AX_ACCENT));

        let md = p.markdown_renderer();
        let rendered = md.render("# Hi\n\n```rust\nlet x = 1;\n```", 40);
        assert!(
            rendered
                .iter()
                .all(|l| l.spans.iter().all(|s| s.style.bg.is_none())),
            "rich markdown must keep transparent bg"
        );
    }

    #[test]
    fn terminal_theme_emits_zero_rgb_colors() {
        let p = Palette {
            caps: TerminalCaps {
                plain: false,
                unicode: true,
                color_depth: ColorDepth::TrueColor,
            },
            mode: ThemeMode::Terminal,
            project: Some(ProjectTone::for_path("/repo/rust/Axome")),
        };

        let samples = [
            p.header_bar(Line::from(" left "), Line::from(" right "), 20),
            p.surface_line(Line::from(" › hi"), Surface::Composer, 20),
            p.composer_cap_top(true, 10),
            p.composer_cap_bottom(true, 10),
            Line::from(p.accent("◆")),
            Line::from(p.bright("hi")),
            Line::from(p.dim("dim")),
            Line::from(p.muted("muted")),
            p.user_message_line(Line::from("  hello"), 20),
            p.user_cap_top(10),
            p.user_cap_bottom(10),
            Line::from(p.user_badge(" You ")),
            p.selected_line(Line::from("item"), 20),
            p.divider(10),
            Line::from(p.border_focus("─")),
        ];
        for line in samples {
            assert!(
                !has_rgb(&line),
                "unexpected RGB in Terminal theme: {line:?}"
            );
        }

        let md = p.markdown_renderer();
        let rendered = md.render("# Hi\n\n```rust\nlet x = 1;\n```", 40);
        for line in rendered {
            assert!(
                !has_rgb(&line),
                "unexpected RGB in Terminal markdown: {line:?}"
            );
        }
    }

    #[test]
    fn project_color_matches_desktop_path_color_oklch_and_tints_balanced_axome_theme() {
        let (l, c, h) = path_oklch("/repo/rust/Axome");
        assert!((l - 0.6569).abs() < 0.0005, "l={l}");
        assert!((c - 0.1468).abs() < 0.0005, "c={c}");
        assert!((h - 240.89).abs() < 0.02, "h={h}");

        // Remote URI and trailing slashes normalize to the exact same color as desktop.
        assert_eq!(
            path_oklch("axome://nimbus/repo/rust/Axome"),
            path_oklch("/repo/rust/Axome")
        );
        assert_eq!(
            path_oklch("/repo/worktrees/cli-ergonomics/axome/"),
            path_oklch("/repo/worktrees/cli-ergonomics/axome")
        );
        assert_ne!(
            ProjectTone::for_path("/repo/rust/Axome").accent,
            ProjectTone::for_path("/repo/rust/axo").accent
        );

        let mut p = Palette {
            caps: TerminalCaps {
                plain: false,
                unicode: true,
                color_depth: ColorDepth::TrueColor,
            },
            mode: ThemeMode::Axome,
            project: None,
        };
        assert_eq!(p.accent_rgb(), AX_ACCENT);
        assert_eq!(p.surface_rgb(), AX_SURFACE);

        p.set_project(Some("/repo/rust/Axome"));
        let tone = p.project.unwrap();
        assert_eq!(p.accent("◆").style.fg, Some(tone.accent));
        assert_ne!(tone.accent, AX_ACCENT);
        assert_ne!(tone.surface, AX_SURFACE);
        assert_ne!(tone.warm, AX_WARM);
        // Semantic colors stay untouched.
        assert_eq!(
            p.user_message_line(Line::from("hi"), 10).spans[0].style.bg,
            Some(AX_TEAL)
        );
        assert_eq!(p.ok("ok").style.fg, Some(AX_SUCCESS));
    }
}
