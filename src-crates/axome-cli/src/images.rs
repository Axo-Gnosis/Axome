//! Inline terminal image rendering via the Kitty Graphics Protocol with
//! Unicode placeholders (`U=1`, `U+10EEEE`).
//!
//! Because virtual placements render as ordinary terminal character cells
//! styled with 24-bit foreground RGB, images scroll smoothly inside Ratatui's
//! fullscreen viewport, clip cleanly at viewport boundaries, stay underneath
//! popups/drawers without bleed-through, and compose side-by-side inside
//! composer thumbnail cards.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use image::imageops::FilterType;
use image::{ImageFormat, ImageReader};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use crate::theme::ColorDepth;

const KITTY_PLACEHOLDER: char = '\u{10EEEE}';
const KITTY_CHUNK_SIZE: usize = 4096;
const KITTY_ID_BASE: u32 = 0x01_0000;
const KITTY_ID_RANGE: u32 = 0x00FE_FFFF;
const DEFAULT_CELL: (u16, u16) = (9, 18);
const DEFAULT_IMAGE_BUDGET: usize = 12;
const MAX_DISPLAY_EDGE_PX: u32 = 1600;
const MAX_DIRECT_PNG_BYTES: usize = 2 * 1024 * 1024;
const MAX_SOURCE_BYTES: usize = 20 * 1024 * 1024;

/// Maximum inline transcript image width in terminal columns (matches `omp`).
pub const INLINE_MAX_COLS: u16 = 100;
/// Maximum inline transcript image height in terminal rows (further clamped to
/// 60% of viewport height when rendered).
pub const INLINE_MAX_ROWS: u16 = 20;

/// Official Kitty Graphics Protocol Unicode placeholder row/column diacritics.
const PLACEHOLDER_DIACRITICS: &[u32] = &[
    0x0305, 0x030D, 0x030E, 0x0310, 0x0312, 0x033D, 0x033E, 0x033F, 0x0346, 0x034A, 0x034B, 0x034C,
    0x0350, 0x0351, 0x0352, 0x0357, 0x035B, 0x0363, 0x0364, 0x0365, 0x0366, 0x0367, 0x0368, 0x0369,
    0x036A, 0x036B, 0x036C, 0x036D, 0x036E, 0x036F, 0x0483, 0x0484, 0x0485, 0x0486, 0x0487, 0x0592,
    0x0593, 0x0594, 0x0595, 0x0597, 0x0598, 0x0599, 0x059C, 0x059D, 0x059E, 0x059F, 0x05A0, 0x05A1,
    0x05A8, 0x05A9, 0x05AB, 0x05AC, 0x05AF, 0x05C4, 0x0610, 0x0611, 0x0612, 0x0613, 0x0614, 0x0615,
    0x0616, 0x0617, 0x0657, 0x0658, 0x0659, 0x065A, 0x065B, 0x065D, 0x065E, 0x06D6, 0x06D7, 0x06D8,
    0x06D9, 0x06DA, 0x06DB, 0x06DC, 0x06DF, 0x06E0, 0x06E1, 0x06E2, 0x06E4, 0x06E7, 0x06E8, 0x06EB,
    0x06EC, 0x0730, 0x0732, 0x0733, 0x0735, 0x0736, 0x073A, 0x073D, 0x073F, 0x0740, 0x0741, 0x0743,
    0x0745, 0x0747, 0x0749, 0x074A, 0x07EB, 0x07EC, 0x07ED, 0x07EE, 0x07EF, 0x07F0, 0x07F1, 0x07F3,
    0x0816, 0x0817, 0x0818, 0x0819, 0x081B, 0x081C, 0x081D, 0x081E, 0x081F, 0x0820, 0x0821, 0x0822,
    0x0823, 0x0825, 0x0826, 0x0827, 0x0829, 0x082A, 0x082B, 0x082C, 0x082D, 0x0951, 0x0953, 0x0954,
    0x0F82, 0x0F83, 0x0F86, 0x0F87, 0x135D, 0x135E, 0x135F, 0x17DD, 0x193A, 0x1A17, 0x1A75, 0x1A76,
    0x1A77, 0x1A78, 0x1A79, 0x1A7A, 0x1A7B, 0x1A7C, 0x1B6B, 0x1B6D, 0x1B6E, 0x1B6F, 0x1B70, 0x1B71,
    0x1B72, 0x1B73, 0x1CD0, 0x1CD1, 0x1CD2, 0x1CDA, 0x1CDB, 0x1CE0, 0x1DC0, 0x1DC1, 0x1DC3, 0x1DC4,
    0x1DC5, 0x1DC6, 0x1DC7, 0x1DC8, 0x1DC9, 0x1DCB, 0x1DCC, 0x1DD1, 0x1DD2, 0x1DD3, 0x1DD4, 0x1DD5,
    0x1DD6, 0x1DD7, 0x1DD8, 0x1DD9, 0x1DDA, 0x1DDB, 0x1DDC, 0x1DDD, 0x1DDE, 0x1DDF, 0x1DE0, 0x1DE1,
    0x1DE2, 0x1DE3, 0x1DE4, 0x1DE5, 0x1DE6, 0x1DFE, 0x20D0, 0x20D1, 0x20D4, 0x20D5, 0x20D6, 0x20D7,
    0x20DB, 0x20DC, 0x20E1, 0x20E7, 0x20E9, 0x20F0, 0x2CEF, 0x2CF0, 0x2CF1, 0x2DE0, 0x2DE1, 0x2DE2,
    0x2DE3, 0x2DE4, 0x2DE5, 0x2DE6, 0x2DE7, 0x2DE8, 0x2DE9, 0x2DEA, 0x2DEB, 0x2DEC, 0x2DED, 0x2DEE,
    0x2DEF, 0x2DF0, 0x2DF1, 0x2DF2, 0x2DF3, 0x2DF4, 0x2DF5, 0x2DF6, 0x2DF7, 0x2DF8, 0x2DF9, 0x2DFA,
    0x2DFB, 0x2DFC, 0x2DFD, 0x2DFE, 0x2DFF, 0xA66F, 0xA67C, 0xA67D, 0xA6F0, 0xA6F1, 0xA8E0, 0xA8E1,
    0xA8E2, 0xA8E3, 0xA8E4, 0xA8E5, 0xA8E6, 0xA8E7, 0xA8E8, 0xA8E9, 0xA8EA, 0xA8EB, 0xA8EC, 0xA8ED,
    0xA8EE, 0xA8EF, 0xA8F0, 0xA8F1, 0xAAB0, 0xAAB2, 0xAAB3, 0xAAB7, 0xAAB8, 0xAABE, 0xAABF, 0xAAC1,
    0xFE20, 0xFE21, 0xFE22, 0xFE23, 0xFE24, 0xFE25, 0xFE26, 0x10A0F, 0x10A38, 0x1D185, 0x1D186,
    0x1D187, 0x1D188, 0x1D189, 0x1D1AA, 0x1D1AB, 0x1D1AC, 0x1D1AD, 0x1D242, 0x1D243, 0x1D244,
];

/// An image source requested by either the composer or the transcript.
#[derive(Debug, PartialEq, Eq)]
pub enum ImageSource<'a> {
    /// Base64-encoded image bytes already in memory, borrowed while painting
    /// and owned only once queued for a background load.
    Base64 {
        key: Cow<'a, str>,
        data: Cow<'a, str>,
    },
    /// Local image file on disk (`@path` mentions or dropped files).
    LocalPath { key: String, path: PathBuf },
    /// Session-scoped `local://...` attachment resolved by the service (`chat_resolve_link`).
    SavedUrl {
        key: String,
        session_id: String,
        url: String,
    },
}

impl ImageSource<'_> {
    pub fn key(&self) -> &str {
        match self {
            Self::Base64 { key, .. } => key,
            Self::LocalPath { key, .. } | Self::SavedUrl { key, .. } => key,
        }
    }

    /// Owned copy handed to a background load; the only payload copy.
    fn to_load(&self) -> ImageSource<'static> {
        match self {
            Self::Base64 { key, data } => ImageSource::Base64 {
                key: Cow::Owned(key.as_ref().to_owned()),
                data: Cow::Owned(data.as_ref().to_owned()),
            },
            Self::LocalPath { key, path } => ImageSource::LocalPath {
                key: key.clone(),
                path: path.clone(),
            },
            Self::SavedUrl {
                key,
                session_id,
                url,
            } => ImageSource::SavedUrl {
                key: key.clone(),
                session_id: session_id.clone(),
                url: url.clone(),
            },
        }
    }
}

/// Decoded/normalized PNG image ready for Kitty transmission.
#[derive(Debug, Clone)]
pub struct PreparedImage {
    pub png_b64: String,
    pub width_px: u32,
    pub height_px: u32,
}

/// Rendered Kitty placeholder lines plus display metadata.
#[derive(Debug, Clone)]
pub struct RenderedImage {
    pub lines: Vec<Line<'static>>,
    pub cols: u16,
    pub width_px: u32,
    pub height_px: u32,
}

/// Result of attempting to render an image for the current frame.
#[derive(Debug, Clone)]
pub enum ImageRender {
    Ready(RenderedImage),
    Pending,
    Unavailable,
}

#[derive(Debug, Clone)]
enum CachedImage {
    Ready(PreparedImage),
    Failed,
}

#[derive(Debug, Clone)]
struct ResidentPlacement {
    kitty_id: u32,
    transmitted: bool,
    last_frame: u64,
}

/// Manages decoded image cache, Kitty resident IDs, LRU eviction, and pending
/// async image preparation jobs.
pub struct ImageStore {
    supported: bool,
    enabled: bool,
    in_tmux: bool,
    cell: (u16, u16),
    budget: usize,
    frame_seq: u64,
    next_id_offset: u32,
    prepared: HashMap<String, CachedImage>,
    placements: HashMap<(String, u16, u16), ResidentPlacement>,
    in_flight: HashSet<String>,
    pending_loads: Vec<ImageSource<'static>>,
    pending_escape: String,
}

impl ImageStore {
    pub fn new(color_depth: ColorDepth, enabled: bool) -> Self {
        Self {
            supported: detect_kitty_placeholders(color_depth),
            enabled,
            in_tmux: std::env::var_os("TMUX").is_some(),
            cell: query_cell_size(),
            budget: DEFAULT_IMAGE_BUDGET,
            frame_seq: 0,
            next_id_offset: 0,
            prepared: HashMap::new(),
            placements: HashMap::new(),
            in_flight: HashSet::new(),
            pending_loads: Vec::new(),
            pending_escape: String::new(),
        }
    }

    #[cfg(test)]
    pub fn for_tests(supported: bool, enabled: bool) -> Self {
        Self {
            supported,
            enabled,
            in_tmux: false,
            cell: DEFAULT_CELL,
            budget: DEFAULT_IMAGE_BUDGET,
            frame_seq: 0,
            next_id_offset: 0,
            prepared: HashMap::new(),
            placements: HashMap::new(),
            in_flight: HashSet::new(),
            pending_loads: Vec::new(),
            pending_escape: String::new(),
        }
    }

    pub fn supported(&self) -> bool {
        self.supported
    }

    pub fn active(&self) -> bool {
        self.supported && self.enabled
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        if !enabled {
            self.clear_resident();
        }
    }

    pub fn refresh_cell_size(&mut self) {
        let next = query_cell_size();
        if next != self.cell {
            self.cell = next;
        }
    }

    pub fn begin_frame(&mut self) {
        self.frame_seq = self.frame_seq.wrapping_add(1);
    }

    /// Commits placements used on the current frame (emitting Kitty transmit +
    /// virtual placement escapes once per newly visible placement) and evicts
    /// offscreen placements beyond the LRU budget.
    pub fn finish_frame(&mut self) {
        if !self.active() {
            return;
        }
        // Transmit & virtually place any resident placement used on this frame
        // that has not yet been uploaded to the terminal.
        let to_upload: Vec<(String, u16, u16, u32)> = self
            .placements
            .iter_mut()
            .filter(|(_, p)| p.last_frame == self.frame_seq && !p.transmitted)
            .map(|((key, cols, rows), p)| {
                p.transmitted = true;
                (key.clone(), *cols, *rows, p.kitty_id)
            })
            .collect();
        for (key, cols, rows, kitty_id) in to_upload {
            if let Some(CachedImage::Ready(img)) = self.prepared.get(&key) {
                self.pending_escape
                    .push_str(&kitty_transmit(&img.png_b64, kitty_id, self.in_tmux));
                self.pending_escape.push_str(&kitty_virtual_place(
                    kitty_id,
                    cols,
                    rows,
                    self.in_tmux,
                ));
            }
        }

        // Drop any untransmitted speculative placements (e.g. from a throwaway
        // layout pass before scrollbar width adjustment).
        self.placements
            .retain(|_, p| p.transmitted || p.last_frame == self.frame_seq);

        if self.placements.len() <= self.budget {
            return;
        }
        let mut stale: Vec<((String, u16, u16), u64)> = self
            .placements
            .iter()
            .filter(|(_, p)| p.last_frame != self.frame_seq)
            .map(|(k, p)| (k.clone(), p.last_frame))
            .collect();
        stale.sort_by_key(|(_, frame)| *frame);

        let excess = self.placements.len().saturating_sub(self.budget);
        for (key, _) in stale.into_iter().take(excess) {
            if let Some(removed) = self.placements.remove(&key) {
                if removed.transmitted {
                    self.pending_escape
                        .push_str(&kitty_delete_image(removed.kitty_id, self.in_tmux));
                }
            }
        }
    }

    /// Deletes all resident Kitty graphics from the terminal and forgets
    /// placement state so subsequent frames re-transmit cleanly.
    pub fn clear_resident(&mut self) {
        if self.supported && !self.placements.is_empty() {
            self.pending_escape
                .push_str(&kitty_delete_all(self.in_tmux));
        }
        self.placements.clear();
    }

    /// Drops resident placement records without emitting delete escapes (e.g.
    /// after leaving and re-entering alternate screen around `$EDITOR`).
    pub fn forget_resident(&mut self) {
        self.placements.clear();
    }

    /// Returns and clears queued Kitty transmit/virtual-place/delete escapes
    /// to write to stdout right before Ratatui paints the frame.
    pub fn take_sequences(&mut self) -> String {
        std::mem::take(&mut self.pending_escape)
    }

    /// Returns and clears newly discovered images that need background decode /
    /// file resolution.
    pub fn take_pending_loads(&mut self) -> Vec<ImageSource<'static>> {
        std::mem::take(&mut self.pending_loads)
    }

    /// Installs the result of a background image preparation task.
    pub fn install_prepared(&mut self, key: String, prepared: Option<PreparedImage>) {
        self.in_flight.remove(&key);
        let entry = match prepared {
            Some(img) => CachedImage::Ready(img),
            None => CachedImage::Failed,
        };
        self.prepared.insert(key, entry);
    }

    /// Returns cached pixel dimensions if already prepared.
    pub fn dimensions(&self, key: &str) -> Option<(u32, u32)> {
        match self.prepared.get(key) {
            Some(CachedImage::Ready(img)) => Some((img.width_px, img.height_px)),
            _ => None,
        }
    }

    /// Requests Kitty placeholder lines for `source` fitted inside
    /// `max_cols x max_rows`. Queues async loading if not yet prepared.
    pub fn render(
        &mut self,
        source: &ImageSource<'_>,
        max_cols: u16,
        max_rows: u16,
    ) -> ImageRender {
        if !self.active() || max_cols == 0 || max_rows == 0 {
            return ImageRender::Unavailable;
        }
        let key = source.key();
        let (width_px, height_px) = match self.prepared.get(key) {
            Some(CachedImage::Ready(img)) => (img.width_px, img.height_px),
            Some(CachedImage::Failed) => return ImageRender::Unavailable,
            None => {
                if self.in_flight.insert(key.to_owned()) {
                    self.pending_loads.push(source.to_load());
                }
                return ImageRender::Pending;
            }
        };

        let (cols, rows) = fit_image(width_px, height_px, max_cols, max_rows, self.cell);
        let placement_key = (key.to_owned(), cols, rows);
        let kitty_id = if let Some(existing) = self.placements.get_mut(&placement_key) {
            existing.last_frame = self.frame_seq;
            existing.kitty_id
        } else {
            let id = self.allocate_id();
            self.placements.insert(
                placement_key,
                ResidentPlacement {
                    kitty_id: id,
                    transmitted: false,
                    last_frame: self.frame_seq,
                },
            );
            id
        };

        let lines = kitty_placeholder_lines(kitty_id, cols, rows);
        ImageRender::Ready(RenderedImage {
            lines,
            cols,
            width_px,
            height_px,
        })
    }

    fn allocate_id(&mut self) -> u32 {
        let used: HashSet<u32> = self.placements.values().map(|p| p.kitty_id).collect();
        loop {
            let id = KITTY_ID_BASE + (self.next_id_offset % KITTY_ID_RANGE);
            self.next_id_offset = self.next_id_offset.wrapping_add(1);
            if !used.contains(&id) {
                return id;
            }
        }
    }
}

/// Deterministic FNV-1a cache key for inline base64 payloads.
pub fn hash_key(prefix: &str, payload: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in payload.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{prefix}:{hash:016x}:{}", payload.len())
}

/// Returns true if `path` has a supported raster image file extension.
pub fn is_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "gif"
            )
        })
}

/// Computes the inline transcript max rows given viewport height (at most
/// `INLINE_MAX_ROWS`, clamped to 60% of viewport height).
pub fn inline_max_rows(viewport_height: usize) -> u16 {
    let viewport_cap = ((viewport_height * 60) / 100).max(4);
    (viewport_cap.min(usize::from(INLINE_MAX_ROWS))) as u16
}

/// Decodes raw image bytes (PNG, JPEG, WebP, GIF) into a Kitty-ready PNG.
pub fn prepare_image_bytes(raw: &[u8]) -> Option<PreparedImage> {
    if raw.is_empty() || raw.len() > MAX_SOURCE_BYTES {
        return None;
    }
    let reader = ImageReader::new(Cursor::new(raw))
        .with_guessed_format()
        .ok()?;
    let format = reader.format()?;
    let (orig_w, orig_h) = reader.into_dimensions().ok()?;
    if orig_w == 0 || orig_h == 0 {
        return None;
    }

    if format == ImageFormat::Png
        && raw.len() <= MAX_DIRECT_PNG_BYTES
        && orig_w <= MAX_DISPLAY_EDGE_PX
        && orig_h <= MAX_DISPLAY_EDGE_PX
    {
        return Some(PreparedImage {
            png_b64: base64::engine::general_purpose::STANDARD.encode(raw),
            width_px: orig_w,
            height_px: orig_h,
        });
    }

    let decoded = ImageReader::new(Cursor::new(raw))
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    let resized = if orig_w > MAX_DISPLAY_EDGE_PX || orig_h > MAX_DISPLAY_EDGE_PX {
        decoded.resize(
            MAX_DISPLAY_EDGE_PX,
            MAX_DISPLAY_EDGE_PX,
            FilterType::Triangle,
        )
    } else {
        decoded
    };
    let mut png_bytes = Vec::new();
    resized
        .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
        .ok()?;
    Some(PreparedImage {
        png_b64: base64::engine::general_purpose::STANDARD.encode(&png_bytes),
        width_px: orig_w,
        height_px: orig_h,
    })
}

/// Decodes base64 image bytes into a Kitty-ready PNG.
pub fn prepare_image_base64(data: &str) -> Option<PreparedImage> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(data.trim())
        .ok()?;
    prepare_image_bytes(&raw)
}

/// Reads and prepares a local image file from disk.
pub fn prepare_image_file(path: &Path) -> Option<PreparedImage> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() as usize > MAX_SOURCE_BYTES {
        return None;
    }
    let raw = std::fs::read(path).ok()?;
    prepare_image_bytes(&raw)
}

/// Detects whether the current terminal supports Kitty Graphics Protocol
/// Unicode placeholders (`U=1`).
pub fn detect_kitty_placeholders(color_depth: ColorDepth) -> bool {
    if color_depth != ColorDepth::TrueColor {
        return false;
    }
    if let Ok(raw) = std::env::var("AXOME_IMAGES") {
        match raw.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => return true,
            "0" | "false" | "no" | "off" => return false,
            _ => {}
        }
    }
    if std::env::var_os("KITTY_WINDOW_ID").is_some()
        || std::env::var_os("GHOSTTY_RESOURCES_DIR").is_some()
    {
        return true;
    }
    let term = std::env::var("TERM")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let term_program = std::env::var("TERM_PROGRAM")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let matches_known = |s: &str| {
        s.contains("ghostty") || s.contains("kitty") || s == "rio" || s == "tern" || s == "otty"
    };
    matches_known(&term) || matches_known(&term_program)
}

/// Queries terminal cell pixel dimensions via `TIOCGWINSZ`, falling back to
/// `9x18` when the TTY does not report pixel geometry.
pub fn query_cell_size() -> (u16, u16) {
    if let Ok(ws) = crossterm::terminal::window_size() {
        if ws.columns > 0 && ws.rows > 0 && ws.width > 0 && ws.height > 0 {
            let cw = (ws.width / ws.columns).max(4);
            let ch = (ws.height / ws.rows).max(8);
            return (cw, ch);
        }
    }
    DEFAULT_CELL
}

/// Fits an image of `width_px x height_px` into `max_cols x max_rows` cells
/// while preserving aspect ratio and never upscaling images that already fit.
pub fn fit_image(
    width_px: u32,
    height_px: u32,
    max_cols: u16,
    max_rows: u16,
    cell: (u16, u16),
) -> (u16, u16) {
    let max_diacritics = PLACEHOLDER_DIACRITICS.len() as u16;
    let max_cols = max_cols.clamp(1, max_diacritics);
    let max_rows = max_rows.clamp(1, max_diacritics);
    let cw = f64::from(cell.0.max(1));
    let ch = f64::from(cell.1.max(1));
    let w = f64::from(width_px.max(1));
    let h = f64::from(height_px.max(1));

    let natural_cols = (w / cw - 1e-9).ceil().max(1.0);
    let natural_rows = (h / ch - 1e-9).ceil().max(1.0);
    if natural_cols <= f64::from(max_cols) && natural_rows <= f64::from(max_rows) {
        return (natural_cols as u16, natural_rows as u16);
    }

    let scale = (f64::from(max_cols) * cw / w).min(f64::from(max_rows) * ch / h);
    let fitted_w = w * scale;
    let fitted_h = h * scale;

    let cols = ((fitted_w / cw + 1e-9).floor().max(1.0) as u16).min(max_cols);
    let shrink = (f64::from(cols) * cw / fitted_w).min(1.0);
    let scaled_h = fitted_h * shrink;
    let rows = ((scaled_h / ch - 1e-9).ceil().max(1.0) as u16).min(max_rows);
    (cols.max(1), rows.max(1))
}

fn wrap_passthrough(seq: &str, in_tmux: bool) -> String {
    if !in_tmux {
        return seq.to_owned();
    }
    let doubled = seq.replace('\x1b', "\x1b\x1b");
    format!("\x1bPtmux;{doubled}\x1b\\")
}

fn apc(control: &str, payload: Option<&str>, in_tmux: bool) -> String {
    let raw = match payload {
        Some(data) => format!("\x1b_G{control};{data}\x1b\\"),
        None => format!("\x1b_G{control}\x1b\\"),
    };
    wrap_passthrough(&raw, in_tmux)
}

/// Builds chunked Kitty graphics transmit escape sequences (`a=t,f=100,q=2`).
pub fn kitty_transmit(png_b64: &str, id: u32, in_tmux: bool) -> String {
    if png_b64.len() <= KITTY_CHUNK_SIZE {
        return apc(&format!("a=t,f=100,q=2,i={id}"), Some(png_b64), in_tmux);
    }
    let mut out = String::with_capacity(png_b64.len() + 256);
    let bytes = png_b64.as_bytes();
    let mut offset = 0usize;
    while offset < bytes.len() {
        let end = (offset + KITTY_CHUNK_SIZE).min(bytes.len());
        let more = usize::from(end < bytes.len());
        let chunk = &png_b64[offset..end];
        let control = if offset == 0 {
            format!("a=t,f=100,q=2,i={id},m={more}")
        } else {
            format!("q=2,m={more}")
        };
        out.push_str(&apc(&control, Some(chunk), in_tmux));
        offset = end;
    }
    out
}

/// Builds a Kitty virtual placement sequence (`a=p,U=1,q=2`).
pub fn kitty_virtual_place(id: u32, cols: u16, rows: u16, in_tmux: bool) -> String {
    apc(
        &format!("a=p,U=1,q=2,i={id},c={cols},r={rows}"),
        None,
        in_tmux,
    )
}

/// Builds a Kitty single-image deletion sequence (`a=d,d=I`).
pub fn kitty_delete_image(id: u32, in_tmux: bool) -> String {
    apc(&format!("a=d,d=I,i={id},q=2"), None, in_tmux)
}

/// Builds a Kitty delete-all-graphics sequence (`a=d,d=A`).
pub fn kitty_delete_all(in_tmux: bool) -> String {
    apc("a=d,d=A,q=2", None, in_tmux)
}

/// Builds Ratatui [`Line`] rows containing Kitty Unicode placeholder cells
/// (`U+10EEEE` + row diacritic + col diacritic) styled with the 24-bit image ID
/// in the foreground RGB channel.
pub fn kitty_placeholder_lines(id: u32, cols: u16, rows: u16) -> Vec<Line<'static>> {
    let fg = Color::Rgb(
        ((id >> 16) & 0xff) as u8,
        ((id >> 8) & 0xff) as u8,
        (id & 0xff) as u8,
    );
    let style = Style::default().fg(fg);
    let mut out = Vec::with_capacity(usize::from(rows));
    for &row_cp in PLACEHOLDER_DIACRITICS.iter().take(usize::from(rows)) {
        let row_mark = char::from_u32(row_cp).expect("valid diacritic");
        let mut text = String::with_capacity(usize::from(cols) * 8);
        for &col_cp in PLACEHOLDER_DIACRITICS.iter().take(usize::from(cols)) {
            let col_mark = char::from_u32(col_cp).expect("valid diacritic");
            text.push(KITTY_PLACEHOLDER);
            text.push(row_mark);
            text.push(col_mark);
        }
        out.push(Line::from(Span::styled(text, style)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_segmentation::UnicodeSegmentation;
    use unicode_width::UnicodeWidthStr;

    fn tiny_png_bytes(width: u32, height: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(width, height, image::Rgba([242, 108, 79, 255]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn placeholder_graphemes_measure_single_cell_width_for_all_diacritics() {
        for &cp in PLACEHOLDER_DIACRITICS {
            let mark = char::from_u32(cp).expect("valid unicode scalar");
            let cell = format!("{KITTY_PLACEHOLDER}{mark}{mark}");
            let graphemes: Vec<&str> = cell.graphemes(true).collect();
            assert_eq!(
                graphemes.len(),
                1,
                "diacritic U+{cp:04X} broke grapheme clustering"
            );
            assert_eq!(
                graphemes[0].width(),
                1,
                "diacritic U+{cp:04X} did not measure width 1"
            );
        }
    }

    #[test]
    fn fit_image_preserves_aspect_without_upscaling() {
        // 90x90 px with 9x18 cells fits natively in 10x5 without upscaling.
        assert_eq!(fit_image(90, 90, 100, 20, (9, 18)), (10, 5));
        // Wide 1600x800 px in 100x20 with 9x18 cells -> 1600/800 = 2:1 -> 80x20.
        assert_eq!(fit_image(1600, 800, 100, 20, (9, 18)), (80, 20));
        // Composer thumbnail cap 12x4 for 1600x1600 square -> 8x4.
        assert_eq!(fit_image(1600, 1600, 12, 4, (9, 18)), (8, 4));
    }

    #[test]
    fn prepare_and_render_emits_kitty_transmit_and_virtual_place_once() {
        let png = tiny_png_bytes(180, 90);
        let prepared = prepare_image_bytes(&png).expect("prepare png");
        assert_eq!((prepared.width_px, prepared.height_px), (180, 90));

        let mut store = ImageStore::for_tests(true, true);
        let source = ImageSource::Base64 {
            key: "k1".into(),
            data: prepared.png_b64.clone().into(),
        };

        store.begin_frame();
        assert!(matches!(
            store.render(&source, 40, 10),
            ImageRender::Pending
        ));
        assert_eq!(store.take_pending_loads().len(), 1);

        store.install_prepared("k1".into(), Some(prepared));
        store.begin_frame();
        let ImageRender::Ready(rendered) = store.render(&source, 40, 10) else {
            panic!("expected ready image");
        };
        assert_eq!((rendered.cols, rendered.lines.len()), (20, 5));
        assert_eq!(rendered.lines[0].width(), 20);

        store.finish_frame();
        let seq = store.take_sequences();
        assert!(seq.contains("a=t,f=100,q=2,i="));
        assert!(seq.contains("a=p,U=1,q=2,i="));
        assert!(seq.contains(",c=20,r=5"));

        // Second frame reuses resident placement without re-transmitting.
        store.begin_frame();
        assert!(matches!(
            store.render(&source, 40, 10),
            ImageRender::Ready(_)
        ));
        store.finish_frame();
        assert!(store.take_sequences().is_empty());
    }

    #[test]
    fn lru_eviction_deletes_oldest_offscreen_placements() {
        let mut store = ImageStore::for_tests(true, true);
        store.budget = 2;
        let png = prepare_image_bytes(&tiny_png_bytes(36, 36)).unwrap();
        for i in 0..3 {
            let key = format!("img-{i}");
            store.install_prepared(key.clone(), Some(png.clone()));
            let src = ImageSource::Base64 {
                key: key.into(),
                data: "".into(),
            };
            store.begin_frame();
            assert!(matches!(store.render(&src, 10, 10), ImageRender::Ready(_)));
            store.finish_frame();
        }
        let seq = store.take_sequences();
        assert!(seq.contains("a=d,d=I,i="));
        assert_eq!(store.placements.len(), 2);
    }

    #[test]
    fn tmux_passthrough_wraps_kitty_apc() {
        let seq = kitty_virtual_place(42, 10, 4, true);
        assert!(seq.starts_with("\x1bPtmux;\x1b\x1b_G"));
        assert!(seq.ends_with("\x1b\x1b\\\x1b\\"));
    }
}
