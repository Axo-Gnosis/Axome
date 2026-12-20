//! Terminal port of desktop Axome's `TidalStipple` background effect
//! (`src/lib/components/ui/tidal-stipple/shader.ts`).
//!
//! Renders an animated blue-noise-ranked field of `+` crosses and emerging `·`
//! specks that swells up from the bottom of the new-session screen (directly
//! above the composer, below the welcome summary) while keeping the terminal
//! canvas background completely transparent.

use std::f32::consts::TAU;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use crate::theme::{Palette, AX_GROUND};

// Desktop defaults from `src/lib/components/ui/tidal-stipple/params.ts`,
// calibrated for monospace cell aspect ratio and thin glyph strokes.
const SEED: f32 = 7.0;
const TIDE_PERIOD: f32 = 7.25; // tidePeriod = 7250ms
const WAVE_MIX: f32 = 0.70; // waveMix = 70
const TIDE: f32 = 0.16; // tide = 16
const DENS_OFF: f32 = -0.025; // (density 45 - 50) / 200
const FLOOR: f32 = 0.025; // topDensity = 25 / 1000
const PEAK: f32 = 0.62; // breathable terminal stipple cap (no solid ++++ wall)
const CURVE_LO: f32 = 0.30; // curveStart = 30
const CURVE_HI: f32 = 0.95; // curveEnd = 95
const CURVE_EXP: f32 = 2.75; // curveExp = 275
const GROW: f32 = 0.29; // growWidth = 29
const SIZE_JIT: f32 = 0.10; // sizeJitter = 10
const COL_VAR: f32 = 0.08; // colorVar = 8
const SHIMMER_TOP: f32 = 0.08; // shimmerTop = 8
const SHIMMER_BOT: f32 = 0.04; // shimmerBottom = 4
const GLINT: f32 = 0.18; // glint = 18
const CREST: f32 = 0.30; // crest = 30

/// Frame interval when animating the new-session tidal stipple (~12.5 fps).
pub const STIPPLE_FRAME_MS: u64 = 80;

#[inline]
fn fract(x: f32) -> f32 {
    x - x.floor()
}

#[inline]
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let denom = (edge1 - edge0).max(1e-6);
    let t = ((x - edge0) / denom).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn h12(px: f32, py: f32) -> f32 {
    let mut x = fract(px * 0.1031);
    let mut y = fract(py * 0.1031);
    let mut z = fract(px * 0.1031);
    let d = x * (y + 33.33) + y * (z + 33.33) + z * (x + 33.33);
    x += d;
    y += d;
    z += d;
    fract((x + y) * z)
}

#[inline]
fn h42(px: f32, py: f32) -> [f32; 4] {
    let mut x = fract(px * 0.1031);
    let mut y = fract(py * 0.1030);
    let mut z = fract(px * 0.0973);
    let mut w = fract(py * 0.1099);
    let d = x * (w + 33.33) + y * (z + 33.33) + z * (x + 33.33) + w * (y + 33.33);
    x += d;
    y += d;
    z += d;
    w += d;
    [
        fract((x + y) * z),
        fract((x + z) * y),
        fract((y + z) * w),
        fract((z + w) * x),
    ]
}

/// Randomised 6-level Bayer rank (matching desktop `rankAt`): finest 2×2 digit
/// is most significant so sparse selections stay evenly spaced like blue noise.
fn rank_at(cx: i32, cy: i32) -> f32 {
    let icx = cx + 4096;
    let icy = cy + 4096;
    let mut r = 0.0_f32;
    let mut w = 0.25_f32;
    for k in 0..6 {
        let mut bx = (icx >> k) & 1;
        let mut by = (icy >> k) & 1;
        let blkx = (icx >> (k + 1)) as f32;
        let blky = (icy >> (k + 1)) as f32;
        let sym = (h12(blkx + (k as f32) * 17.31, blky + SEED * 3.7) * 8.0) as i32;
        if (sym & 1) == 1 {
            bx = 1 - bx;
        }
        if (sym & 2) == 2 {
            by = 1 - by;
        }
        if (sym & 4) == 4 {
            std::mem::swap(&mut bx, &mut by);
        }
        let idx = if bx == by {
            bx
        } else if bx == 1 {
            2
        } else {
            3
        };
        r += (idx as f32) * w;
        w *= 0.25;
    }
    r + h12((cx as f32) * 1.37 + SEED, (cy as f32) * 1.37 + SEED) * w * 4.0
}

#[inline]
fn density_at(y: f32) -> f32 {
    let t = smoothstep(CURVE_LO, CURVE_HI, y);
    FLOOR + (PEAK - FLOOR) * t.powf(CURVE_EXP)
}

#[inline]
fn rgb_f32(color: Color) -> [f32; 3] {
    match color {
        Color::Rgb(r, g, b) => [f32::from(r), f32::from(g), f32::from(b)],
        _ => [0.0, 0.0, 0.0],
    }
}

/// Renders `height` rows of the animated tidal stipple field at `width` columns.
///
/// Row 0 sits just below the welcome info (sparse specks) and row `height - 1`
/// sits immediately above the composer (warm dense tide). Every span preserves
/// `bg = None` so the terminal controls the canvas background.
pub fn render_stipple(
    width: usize,
    height: usize,
    time_secs: f32,
    palette: &Palette,
) -> Vec<Line<'static>> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    if palette.plain() {
        return (0..height)
            .map(|_| Line::from(Span::raw(" ".repeat(width))))
            .collect();
    }

    let t = time_secs.rem_euclid(3600.0);
    let phase = TAU * t / TIDE_PERIOD;
    let swell = phase.sin();
    // Terminal cells are ~2× taller than wide; match desktop's 1.5× height
    // horizontal wavelength in column units, clamped for compact viewports.
    let wave_len_cols = ((height as f32) * 3.0).max(48.0);
    let kx = TAU / wave_len_cols;

    // Precompute the horizontal wave term per column once per frame.
    let col_waves: Vec<f32> = (0..width)
        .map(|col| {
            let xw = (col as f32 + 0.5) * kx;
            let roll = 0.65 * (xw - phase).sin() + 0.35 * (xw * 1.73 + 2.0 * phase + 1.3).sin();
            mix(swell, roll, WAVE_MIX)
        })
        .collect();

    let use_rgb = palette.use_axome_rgb();
    let dot_glyph = if palette.caps.unicode { '·' } else { '.' };
    let bg = rgb_f32(AX_GROUND);
    let base = rgb_f32(palette.warm_rgb());
    let accent = rgb_f32(palette.accent_rgb());

    let mut lines = Vec::with_capacity(height);
    for row in 0..height {
        // Anchor vertical cell IDs from the bottom so banners/popups changing
        // `height` never reshuffle the stipple floor above the composer.
        let cy = (height - 1 - row) as i32;
        let y_t = 0.22 + 0.76 * ((row as f32 + 0.5) / (height as f32));
        let amp = mix(SHIMMER_TOP, SHIMMER_BOT, smoothstep(0.4, 0.9, y_t));
        let size_base = mix(0.18, 1.0, y_t);

        let mut spans: Vec<Span<'static>> = Vec::new();
        let mut blank_run = 0usize;

        for (col, &wave) in col_waves.iter().enumerate() {
            let d = density_at(y_t + DENS_OFF + TIDE * wave);
            let r = rank_at(col as i32, cy);
            let w = GROW * r + 0.004;
            let s = smoothstep(r - w, r + w, d);
            if s < 0.06 {
                blank_run += 1;
                continue;
            }

            let h2 = h42(col as f32 + SEED * 1.7, cy as f32 + SEED * 1.7);
            let size = size_base * (1.0 + SIZE_JIT * (h2[0] * 2.0 - 1.0)) * s;
            if size < 0.10 {
                blank_run += 1;
                continue;
            }

            if blank_run > 0 {
                spans.push(Span::raw(" ".repeat(blank_run)));
                blank_run = 0;
            }

            let glyph = if size < 0.42 { dot_glyph } else { '+' };

            let pick = (h2[1] * 3.0).floor();
            let sp = TIDE_PERIOD
                * if pick < 1.0 {
                    0.25
                } else if pick < 2.0 {
                    1.0 / 3.0
                } else {
                    0.5
                };
            let sv = (TAU * (t / sp.max(0.05) + h2[2])).sin();

            let d_norm = (d / PEAK).clamp(0.0, 1.2);
            let band = smoothstep(0.05, 0.40, d_norm) * (1.0 - smoothstep(0.65, 1.10, d_norm));
            let lit = CREST * smoothstep(0.30, 1.0, wave) * band;
            let glint_t = GLINT * sv.max(0.0).powi(6);

            let style = if use_rgb {
                let var = (1.0 + COL_VAR * (h2[3] * 2.0 - 1.0)) * (1.0 + amp * sv);
                let mut dc = [base[0] * var, base[1] * var, base[2] * var];
                for i in 0..3 {
                    dc[i] = mix(dc[i], accent[i], glint_t);
                    dc[i] = mix(dc[i], accent[i] * 1.3, lit) * (1.0 + 0.4 * lit);
                }
                let intensity = mix(0.24, 0.70, smoothstep(0.06, 0.85, s));
                let rgb = [
                    mix(bg[0], dc[0], intensity).clamp(0.0, 255.0).round() as u8,
                    mix(bg[1], dc[1], intensity).clamp(0.0, 255.0).round() as u8,
                    mix(bg[2], dc[2], intensity).clamp(0.0, 255.0).round() as u8,
                ];
                Style::default().fg(Color::Rgb(rgb[0], rgb[1], rgb[2]))
            } else if lit > 0.14 || (glint_t > 0.11 && s > 0.45) {
                Style::default().fg(Color::Cyan)
            } else if lit > 0.06 {
                Style::default().fg(Color::Cyan).add_modifier(Modifier::DIM)
            } else if size < 0.42 {
                Style::default()
                    .fg(Color::DarkGray)
                    .add_modifier(Modifier::DIM)
            } else {
                Style::default().fg(Color::DarkGray)
            };

            spans.push(Span::styled(glyph.to_string(), style));
        }

        if blank_run > 0 {
            spans.push(Span::raw(" ".repeat(blank_run)));
        }
        lines.push(Line::from(spans));
    }

    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{ColorDepth, TerminalCaps, ThemeMode};

    fn test_palette(mode: ThemeMode, depth: ColorDepth, plain: bool) -> Palette {
        Palette {
            caps: TerminalCaps {
                plain,
                unicode: true,
                color_depth: depth,
            },
            mode,
            folder_tone: None,
        }
    }

    fn count_glyphs(line: &Line<'_>) -> usize {
        line.spans
            .iter()
            .flat_map(|s| s.content.chars())
            .filter(|c| !c.is_whitespace())
            .count()
    }

    #[test]
    fn stipple_grows_denser_toward_bottom_and_preserves_transparent_bg() {
        let pal = test_palette(ThemeMode::Axome, ColorDepth::TrueColor, false);
        let lines = render_stipple(80, 20, 1.5, &pal);
        assert_eq!(lines.len(), 20);
        for line in &lines {
            assert_eq!(line.width(), 80);
            for span in &line.spans {
                assert_eq!(
                    span.style.bg, None,
                    "stipple must keep background transparent"
                );
            }
        }
        let top_glyphs: usize = lines[..4].iter().map(count_glyphs).sum();
        let bottom_glyphs: usize = lines[16..].iter().map(count_glyphs).sum();
        assert!(
            bottom_glyphs > top_glyphs * 3,
            "expected tide to swell toward bottom: top={top_glyphs}, bottom={bottom_glyphs}"
        );
        // Never a solid wall of crosses on the bottom row.
        assert!(count_glyphs(&lines[19]) < 65);
    }

    #[test]
    fn terminal_theme_emits_no_rgb_and_plain_mode_stays_blank() {
        let term_pal = test_palette(ThemeMode::Terminal, ColorDepth::TrueColor, false);
        let term_lines = render_stipple(60, 12, 2.0, &term_pal);
        assert!(term_lines.iter().map(count_glyphs).sum::<usize>() > 0);
        for line in &term_lines {
            for span in &line.spans {
                assert!(!matches!(span.style.fg, Some(Color::Rgb(_, _, _))));
                assert_eq!(span.style.bg, None);
            }
        }

        let plain_pal = test_palette(ThemeMode::Axome, ColorDepth::None, true);
        let plain_lines = render_stipple(40, 8, 2.0, &plain_pal);
        assert_eq!(plain_lines.len(), 8);
        assert_eq!(plain_lines.iter().map(count_glyphs).sum::<usize>(), 0);
    }

    #[test]
    fn animation_advances_over_time() {
        let pal = test_palette(ThemeMode::Axome, ColorDepth::TrueColor, false);
        let a = render_stipple(80, 16, 0.0, &pal);
        let b = render_stipple(80, 16, 3.6, &pal);
        assert_ne!(a, b);
    }
}
