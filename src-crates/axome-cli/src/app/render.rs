//! Fullscreen Ratatui viewport compositor: top header, transcript + drawer
//! split, pinned status banners, composer, bottom status bar, and overlay sheet.

use std::path::Path;

use axome_protocol::chat::{ChatServiceTier, ChatThinking};
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::text::{Line, Span};
use ratatui::Frame;

use crate::markdown::MarkdownRenderer;
use crate::overlays::render_overlay;
use crate::panels::render_drawer;
use crate::state::{thinking_label, tier_label, Focus, HeaderAction};
use crate::stipple::render_stipple;
use crate::theme::{pad_line, scrollbar_thumb, BarFit};
use crate::transcript::{format_tokens, render_transcript};

use super::App;

fn draw_lines(frame: &mut Frame<'_>, area: Rect, lines: &[Line<'static>]) {
    let buf = frame.buffer_mut();
    for (i, line) in lines.iter().take(usize::from(area.height)).enumerate() {
        buf.set_line(area.x, area.y + i as u16, line, area.width);
    }
}

impl App<'_> {
    pub(super) fn stipple_animating(&self) -> bool {
        self.stipple_rows > 0
            && self.overlay.is_none()
            && !self.palette.plain()
            && self.state.is_new_session()
    }

    /// Composes the full fixed-size viewport and differential-paints via Ratatui.
    pub(super) fn paint(&mut self) {
        let (width, height) = self.term.size();
        let w = usize::from(width.max(30));
        let h = usize::from(height.max(10));
        self.images.begin_frame();
        // Derived from the current palette for the drawer and both transcript passes.
        let rich = MarkdownRenderer::new(self.palette);

        // 1. Sleek top status bar with clickable pill hitboxes.
        let (header, header_hits) = build_header_bar(&self.state, &self.palette, w);
        self.state.header_hitboxes = header_hits;

        // 2. Bottom pinned banners + borderless composer + status bar.
        let mut bottom_banners: Vec<Line<'static>> = Vec::new();
        if let Some(chat) = self.state.chat.as_ref() {
            if let Some(retry) = chat.live.retry.as_ref() {
                let secs = retry.delay_ms.div_ceil(1000);
                let err = retry.error.as_deref().unwrap_or("transient error");
                bottom_banners.push(Line::from(self.palette.warn(format!(
                    "  Retrying {}/{} · in {secs}s · {err}",
                    retry.attempt, retry.max_retries
                ))));
            }
            if chat.live.running {
                let dots = match self.state.tick % 4 {
                    0 => "● ○ ○",
                    1 => "○ ● ○",
                    2 => "○ ○ ●",
                    _ => "○ ● ○",
                };
                let elapsed = self
                    .state
                    .run_started_at
                    .map(|t| t.elapsed().as_secs())
                    .unwrap_or(0);
                let active_tools = chat.live.tools.len();
                let suffix = if active_tools > 0 {
                    format!(" · {active_tools} running tool(s)")
                } else {
                    String::new()
                };
                bottom_banners.push(Line::from(vec![
                    Span::raw("  "),
                    self.palette.accent(dots),
                    Span::raw(" "),
                    self.palette
                        .accent_soft(format!("Working for {elapsed}s{suffix}")),
                    Span::raw("  "),
                    self.palette.muted("[Esc to stop]"),
                ]));
            }
            if !chat.live.queue.is_empty() {
                bottom_banners.push(Line::from(self.palette.warn(format!(
                    "  Queued ({}) · Alt+Enter send now · Alt+E edit · Alt+X cancel",
                    chat.live.queue.len()
                ))));
            }
            let pending_wakes =
                !chat.live.running && chat.live.jobs.iter().any(|j| j.pending_results > 0);
            if pending_wakes {
                bottom_banners
                    .push(Line::from(self.palette.accent_soft(
                        "  Background job results waiting · press Alt+W to resume",
                    )));
            }
        }
        let pending_setup = self.state.pending_setup_changes();
        if !pending_setup.is_empty() {
            bottom_banners.push(Line::from(
                self.palette
                    .dim(format!("  Next request: {}", pending_setup.join(" · "))),
            ));
        }

        let active_mode = self
            .state
            .chat
            .as_ref()
            .and_then(|c| c.live.selected.mode.as_deref());
        let (mut popup_lines, composer_lines, composer_cursor) = self.composer.render(
            width,
            self.overlay.is_none() && self.state.focus == Focus::Composer,
            self.state.is_running(),
            active_mode,
            "Message Axo…  (/ commands, @ files, Esc Esc tree)",
            Path::new(&self.state.folder),
            &self.palette,
            &mut self.images,
        );

        let (status, status_hits) = build_status_bar(&self.state, &self.palette, w);
        self.state.footer_hitboxes = status_hits;

        // Keep header on row 0 and status pinned on the very last row (`h - 1`),
        // trimming popup height first on very small viewports so nothing ever
        // overflows or leaves a trailing blank row below the status bar.
        let fixed_chrome = 1 + bottom_banners.len() + composer_lines.len() + 1;
        let max_popup = h.saturating_sub(fixed_chrome + 1);
        if popup_lines.len() > max_popup {
            popup_lines.truncate(max_popup);
        }
        let max_banners = h.saturating_sub(1 + popup_lines.len() + composer_lines.len() + 1);
        if bottom_banners.len() > max_banners {
            bottom_banners.truncate(max_banners);
        }
        let bottom_height = bottom_banners.len() + popup_lines.len() + composer_lines.len() + 1;
        let middle_height = h.saturating_sub(1 + bottom_height);

        // 3. Resizable split geometry: transcript on left, inspector drawer on right.
        let (tx_w, drawer_w) = if self.state.drawer.open {
            if self.state.drawer.maximized || w < 88 {
                (0, w)
            } else {
                let dw = ((w * usize::from(self.state.drawer.width_pct)) / 100)
                    .clamp(30, w.saturating_sub(32));
                (w.saturating_sub(dw), dw)
            }
        } else {
            (w, 0)
        };

        self.transcript_top_row = 1;
        self.transcript_height = middle_height;
        self.transcript_width = tx_w;
        self.state.drawer.tab_hitboxes.clear();

        let drawer_rows = if drawer_w > 0 {
            let layout = render_drawer(
                &self.state,
                &self.palette,
                &rich,
                drawer_w as u16,
                middle_height,
            );
            self.state.drawer.install_layout(layout, tx_w)
        } else {
            Vec::new()
        };

        let mut tx_visible_lines: Vec<Line<'static>> = Vec::with_capacity(middle_height);
        let mut tx_scrollbar: Option<(usize, usize)> = None;
        let mut tx_content_w = tx_w;
        self.stipple_rows = 0;
        if tx_w > 0 {
            let mut content_w = tx_w.max(16);
            let mut rendered = render_transcript(
                &self.state,
                &self.palette,
                &rich,
                content_w as u16,
                middle_height,
                &mut self.images,
            );
            if rendered.lines.len() > middle_height && tx_w > 16 {
                content_w = tx_w.saturating_sub(1);
                rendered = render_transcript(
                    &self.state,
                    &self.palette,
                    &rich,
                    content_w as u16,
                    middle_height,
                    &mut self.images,
                );
            }
            tx_content_w = content_w;
            self.state.turn_anchors = rendered.turn_anchors;
            self.state.click_targets = rendered.click_targets;
            self.state
                .scroll
                .sync_bounds(rendered.lines.len(), middle_height);
            if self.state.pending_scroll_to_selected {
                self.state.pending_scroll_to_selected = false;
                if let Some(sel_id) = self.state.selected_turn.as_deref() {
                    if let Some(anchor) = self
                        .state
                        .turn_anchors
                        .iter()
                        .find(|a| a.user_entry_id == sel_id)
                    {
                        self.state
                            .scroll
                            .scroll_to_turn(anchor.line_start, anchor.line_end);
                    }
                }
            }

            tx_scrollbar = scrollbar_thumb(
                self.state.scroll.offset,
                rendered.lines.len(),
                middle_height,
            );
            let show_stipple = self.state.is_new_session()
                && self.state.scroll.offset == 0
                && rendered.lines.len() < middle_height;
            let content_rows = if show_stipple {
                rendered.lines.len()
            } else {
                middle_height
            };
            for row_i in 0..content_rows {
                let line = rendered
                    .lines
                    .get(self.state.scroll.offset + row_i)
                    .cloned()
                    .unwrap_or_default();
                tx_visible_lines.push(pad_line(line, content_w));
            }
            if show_stipple {
                let stipple_h = middle_height - content_rows;
                self.stipple_rows = stipple_h;
                let elapsed = self.stipple_epoch.elapsed().as_secs_f32();
                tx_visible_lines.extend(render_stipple(
                    content_w,
                    stipple_h,
                    elapsed,
                    &self.palette,
                ));
            }
        }

        self.composer_start_row = 1 + middle_height + bottom_banners.len() + popup_lines.len();
        self.composer_height = composer_lines.len();

        let cursor = if self.overlay.is_none() {
            composer_cursor.map(|(r, c)| (self.composer_start_row + r, c))
        } else {
            None
        };

        self.images.finish_frame();
        self.spawn_pending_image_loads();
        let pre_draw = self.images.take_sequences();

        let overlay_ref = self.overlay.as_ref();
        let state_ref = &self.state;
        let palette = self.palette;

        self.term.draw(&pre_draw, |frame| {
            let area = frame.area();
            let [header_area, middle_area, banners_area, popup_area, composer_area, status_area] =
                Layout::vertical([
                    Constraint::Length(1),
                    Constraint::Min(0),
                    Constraint::Length(bottom_banners.len() as u16),
                    Constraint::Length(popup_lines.len() as u16),
                    Constraint::Length(composer_lines.len() as u16),
                    Constraint::Length(1),
                ])
                .areas(area);

            draw_lines(frame, header_area, &[header]);

            if middle_area.height > 0 {
                if tx_w > 0 && drawer_w > 0 {
                    let [tx_area, drawer_area] =
                        Layout::horizontal([Constraint::Length(tx_w as u16), Constraint::Min(0)])
                            .areas(middle_area);
                    paint_transcript_pane(
                        frame,
                        tx_area,
                        &tx_visible_lines,
                        tx_content_w,
                        tx_scrollbar,
                        &palette,
                    );
                    draw_lines(frame, drawer_area, &drawer_rows);
                } else if tx_w > 0 {
                    paint_transcript_pane(
                        frame,
                        middle_area,
                        &tx_visible_lines,
                        tx_content_w,
                        tx_scrollbar,
                        &palette,
                    );
                } else {
                    draw_lines(frame, middle_area, &drawer_rows);
                }
            }

            draw_lines(frame, banners_area, &bottom_banners);
            draw_lines(frame, popup_area, &popup_lines);
            draw_lines(frame, composer_area, &composer_lines);
            draw_lines(frame, status_area, &[status]);

            if let Some(overlay) = overlay_ref {
                render_overlay(frame, overlay, state_ref, &palette);
            }

            if let Some((row, col)) = cursor {
                let x = (col as u16).min(area.width.saturating_sub(1));
                let y = (row as u16).min(area.height.saturating_sub(1));
                frame.set_cursor_position(Position::new(x, y));
            }
        });
    }
}

/// Header or status bar click ranges, in terminal columns.
type BarHits = Vec<(usize, usize, HeaderAction)>;

/// One side of a bar: its spans and each clickable item's cell range, built
/// together so ranges always match the cells they label.
#[derive(Default)]
struct BarSide {
    spans: Vec<Span<'static>>,
    hits: BarHits,
    width: usize,
}

impl BarSide {
    /// Appends one item (one or more spans), clickable when `action` is set.
    fn push(
        &mut self,
        spans: impl IntoIterator<Item = Span<'static>>,
        action: Option<HeaderAction>,
    ) {
        let start = self.width;
        for span in spans {
            self.width += span.width();
            self.spans.push(span);
        }
        if let Some(action) = action {
            self.hits.push((start, self.width, action));
        }
    }
}

/// Places both sides' hit ranges onto the fitted bar, keeping only cells that
/// were actually retained (never under an ellipsis, gap or the other side).
fn place_hits(left: BarHits, right: BarHits, fit: BarFit) -> BarHits {
    let clip = |hits: BarHits, kept: usize, origin: usize| {
        hits.into_iter()
            .filter(move |(s, _, _)| *s < kept)
            .map(move |(s, e, action)| (origin + s, origin + e.min(kept), action))
    };
    clip(left, fit.left_cells, 0)
        .chain(clip(right, fit.right_cells, fit.right_start))
        .collect()
}

fn build_header_bar(
    state: &crate::state::AppState,
    palette: &crate::theme::Palette,
    width: usize,
) -> (Line<'static>, BarHits) {
    let folder_name = Path::new(&state.folder)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&state.folder);
    let title = state
        .chat
        .as_ref()
        .and_then(|c| c.live.title.as_deref())
        .unwrap_or("New Chat");

    let mut left = BarSide::default();
    left.push(
        [
            Span::raw(" "),
            palette.accent("◆"),
            Span::raw(" "),
            palette.bright(folder_name),
            Span::raw(" "),
            palette.muted("·"),
            Span::raw(" "),
            palette.dim(title),
        ],
        Some(HeaderAction::Sessions),
    );

    // Top bar stays clean: only active non-default mode/persona + panel toggle.
    let mut right_pills: Vec<(Span<'static>, HeaderAction)> = Vec::new();
    if let Some(chat) = state.chat.as_ref() {
        let sel = &chat.live.selected;
        if let Some(mode) = sel.mode.as_deref() {
            right_pills.push((
                palette.mode_badge(format!(" ◆ /{mode} ")),
                HeaderAction::ActiveMode,
            ));
        }
        if let Some(agent) = sel.agent.as_deref() {
            right_pills.push((
                palette.persona_badge(format!(" {agent} ")),
                HeaderAction::Personas,
            ));
        }
    }
    let panel_pill = if state.drawer.open {
        palette.user_badge(" ◧ ")
    } else {
        palette.muted(" ◧ ")
    };
    right_pills.push((panel_pill, HeaderAction::ToggleDrawer));

    let mut right = BarSide::default();
    for (i, (pill, action)) in right_pills.into_iter().enumerate() {
        if i > 0 {
            right.push([Span::raw(" ")], None);
        }
        right.push([pill], Some(action));
    }
    right.push([Span::raw(" ")], None);

    let (line, fit) = palette.header_bar(Line::from(left.spans), Line::from(right.spans), width);
    (line, place_hits(left.hits, right.hits, fit))
}

fn build_status_bar(
    state: &crate::state::AppState,
    palette: &crate::theme::Palette,
    width: usize,
) -> (Line<'static>, BarHits) {
    if let Some(toast) = state.active_toast() {
        let msg = if toast.is_error {
            Line::from(palette.err(format!(" ! {}", toast.message)))
        } else {
            Line::from(palette.ok(format!(" • {}", toast.message)))
        };
        return (
            palette.status_bar(msg, Line::from(" "), width).0,
            Vec::new(),
        );
    }

    // Quiet Pi-style footer: telemetry on left, active model/effort/tier on right.
    let mut left_items: Vec<(Span<'static>, HeaderAction)> = Vec::new();
    if state.focus != Focus::Composer {
        let focus_name = match state.focus {
            Focus::Composer => "Composer",
            Focus::Transcript => "Transcript",
            Focus::Drawer => "Panel",
            Focus::AskCard => "Question",
            Focus::ReviewCard => "Review",
            Focus::ArtifactCard => "Publish",
        };
        left_items.push((
            palette.focus_pill(format!(" {focus_name} ")),
            HeaderAction::FocusComposer,
        ));
    }
    if let Some(chat) = state.chat.as_ref() {
        let stats = &chat.live.stats;
        if stats.context_window > 0 {
            let pct = (stats.context_tokens as f64 / stats.context_window as f64) * 100.0;
            left_items.push((
                palette.dim(format!("{pct:.0}%/{}", format_tokens(stats.context_window))),
                HeaderAction::SessionDrawer,
            ));
        }
        if let Some(cost) = stats
            .tree
            .as_ref()
            .and_then(|t| t.cost)
            .or(stats.usage.cost)
        {
            if cost > 0.0 {
                left_items.push((
                    palette.muted(format!("${cost:.3}")),
                    HeaderAction::SessionDrawer,
                ));
            }
        }
    }
    if let Some((label, pct)) = state.tightest_subscription_usage() {
        let s = format!("sub {label} {pct}%");
        let span = if pct >= 85 {
            palette.err(s)
        } else {
            palette.muted(s)
        };
        left_items.push((span, HeaderAction::Providers));
    }
    if let Some(nix) = state.nix.as_ref().and_then(|n| n.selected.as_ref()) {
        left_items.push((
            palette.muted(format!("nix:{}", nix.status.as_str())),
            HeaderAction::Nix,
        ));
    }
    if !state.scroll.follow_bottom && state.scroll.max_offset() > 0 {
        let pct = (state.scroll.offset * 100) / state.scroll.max_offset();
        left_items.push((
            palette.accent_soft(format!("↑{pct}%")),
            HeaderAction::ScrollBottom,
        ));
    }

    let sep = palette.muted(" · ");
    let mut left = BarSide::default();
    left.push([Span::raw(" ")], None);
    for (i, (span, action)) in left_items.into_iter().enumerate() {
        if i > 0 {
            left.push([sep.clone()], None);
        }
        left.push([span], Some(action));
    }

    // Right side: model, thinking, tier and Ctrl+P, each with its own hit range.
    let mut right = BarSide::default();
    if let Some(chat) = state.chat.as_ref() {
        let sel = &chat.live.selected;
        right.push(
            [palette.dim(sel.model.as_deref().unwrap_or("select model").to_owned())],
            Some(HeaderAction::Models),
        );
        if let Some(thinking) = sel.thinking.filter(|t| *t != ChatThinking::Off) {
            right.push([sep.clone()], None);
            right.push(
                [palette.dim(thinking_label(thinking))],
                Some(HeaderAction::CycleEffort),
            );
        }
        if let Some(tier) = sel
            .applied_service_tier
            .filter(|t| *t != ChatServiceTier::Standard && chat.capabilities.can_switch_tier)
        {
            right.push([sep.clone()], None);
            right.push([palette.dim(tier_label(tier))], Some(HeaderAction::Tiers));
        }
        right.push([palette.muted("  ")], None);
    }
    right.push([palette.muted("Ctrl+P")], Some(HeaderAction::Palette));
    right.push([Span::raw(" ")], None);

    let (line, fit) = palette.status_bar(Line::from(left.spans), Line::from(right.spans), width);
    (line, place_hits(left.hits, right.hits, fit))
}

fn paint_transcript_pane(
    frame: &mut Frame<'_>,
    area: Rect,
    lines: &[Line<'static>],
    content_w: usize,
    thumb: Option<(usize, usize)>,
    palette: &crate::theme::Palette,
) {
    let buf = frame.buffer_mut();
    let max_rows = usize::from(area.height);
    let draw_w = (content_w as u16).min(area.width);
    for (row_i, line) in lines.iter().take(max_rows).enumerate() {
        buf.set_line(area.x, area.y + row_i as u16, line, draw_w);
        if let Some((ts, te)) = thumb {
            if area.width > draw_w {
                let bar = if row_i >= ts && row_i < te {
                    palette.accent_soft("┃")
                } else {
                    palette.muted("│")
                };
                buf.set_span(area.x + draw_w, area.y + row_i as u16, &bar, 1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::render_drawer;
    use crate::state::{test_chat, AppState, DrawerKind, DrawerTarget};
    use crate::theme::{line_plain_text, Palette};
    use axome_protocol::{axo::*, chat::*, git::DiffFileContent};
    use ratatui::text::Line;

    fn frame(state: &mut AppState, left: usize, height: usize) -> Vec<Line<'static>> {
        let palette = Palette::with_mode(Default::default());
        let layout = render_drawer(
            state,
            &palette,
            &crate::markdown::MarkdownRenderer::new(palette),
            34,
            height,
        );
        state.drawer.install_layout(layout, left)
    }

    #[test]
    fn file_hits_follow_identity_across_removal_and_scroll() {
        let mut state = AppState::new(String::new());
        state.drawer.active = DrawerKind::Changes;
        state.drawer.files_tab = 1;
        state.local_files = Some(ChatLocalFiles {
            root: String::new(),
            files: ["a", "b", "c", "d"]
                .map(|path| ChatLocalFile {
                    path: path.into(),
                    size: 10,
                })
                .into(),
        });
        let rows = frame(&mut state, 60, 7);
        assert!(line_plain_text(&rows[4]).contains("a  (10 B)"));
        assert_eq!(state.drawer.tab_hitboxes[0].0, 62);
        assert!(!state.drawer.select_body_row(0));
        assert!(!state.drawer.select_body_row(1));
        assert!(state.drawer.select_body_row(2));
        assert_eq!(
            state.drawer.selected(),
            Some(&DrawerTarget::Local("a".into()))
        );
        assert!(!state.drawer.select_body_row(4)); // footer even with another item below
        state.drawer.move_selection(20);
        frame(&mut state, 0, 7);
        assert_eq!(state.drawer.tab_hitboxes[0].0, 2);
        assert_eq!(state.drawer.current_scroll(), 2);
        state.drawer.scroll_by(-10);
        state.local_files.as_mut().unwrap().files.remove(0);
        frame(&mut state, 0, 7);
        assert_eq!(state.drawer.current_scroll(), 0);
        assert_eq!(
            state.drawer.selected(),
            Some(&DrawerTarget::Local("d".into()))
        );
        state.local_files.as_mut().unwrap().files.pop();
        frame(&mut state, 0, 7);
        assert_eq!(
            state.drawer.selected(),
            Some(&DrawerTarget::Local("c".into()))
        );
        state.local_files.as_mut().unwrap().files.clear();
        frame(&mut state, 0, 7);
        assert_eq!(state.drawer.selected(), None);
    }

    #[test]
    fn hidden_details_do_not_consume_job_navigation() {
        let mut state = AppState::new(String::new());
        let mut chat = test_chat();
        chat.live.jobs = ["one", "two"]
            .map(|id| ChatJob {
                id: id.into(),
                status: ChatJobStatus::Running,
                call_id: None,
                started_at: 0,
                pending_results: 0,
                kind: ChatJobKind::Command {
                    command: id.into(),
                    output: 0,
                    promotion: None,
                    ended_at: None,
                    exit: None,
                },
            })
            .into();
        state.install_chat(Box::new(chat));
        state.drawer.inspected_child_state = Some(test_chat());
        state.drawer.child_scroll = 7;
        state.drawer.active_diff = Some(crate::panels::snapshot_diff(
            "file".into(),
            &DiffFileContent {
                old_content: None,
                new_content: None,
                binary: false,
            },
        ));
        state.drawer.diff_scroll = 3;
        state.drawer.active = DrawerKind::Jobs;
        frame(&mut state, 0, 10);
        assert!(!state.drawer.in_detail());
        assert!(state.drawer.select_body_row(2));
        assert_eq!(
            state.drawer.selected(),
            Some(&DrawerTarget::Job("one".into()))
        );
        state.drawer.move_selection(1);
        assert_eq!(
            state.drawer.selected(),
            Some(&DrawerTarget::Job("two".into()))
        );
        assert_eq!(
            (state.drawer.child_scroll, state.drawer.diff_scroll),
            (7, 3)
        );
    }

    #[test]
    fn wrapped_extension_problem_is_not_a_target() {
        let mut state = AppState::new(String::new());
        state.drawer.active = DrawerKind::Extensions;
        let ext = |id: &str| AxoExtension {
            id: id.into(),
            origin: AxoExtensionOrigin::Installed,
            enabled: true,
            position: None,
            group: None,
            phase: None,
            problem: None,
            adds: Default::default(),
            install: None,
            data_dir: String::new(),
            failure: None,
        };
        let mut first = ext("first");
        first.problem = Some(AxoExtensionProblem {
            kind: AxoExtensionProblemKind::Crash,
            message: "wrap this problem ".repeat(10),
        });
        state.extensions = Some(AxoExtensions {
            bun: AxoBun {
                path: None,
                searched: vec![],
            },
            host: vec![first, ext("second")],
            project: None,
            collisions: vec![],
            diagnostics: vec![],
        });
        frame(&mut state, 0, 8);
        state.drawer.scroll_by(100);
        let rows = frame(&mut state, 0, 8);
        let row = rows
            .iter()
            .position(|r| line_plain_text(r).contains("second"))
            .unwrap()
            - 2;
        assert!(!state.drawer.select_body_row(row - 1));
        assert!(state.drawer.select_body_row(row));
        assert_eq!(
            state.drawer.selected(),
            Some(&DrawerTarget::Extension {
                folder: None,
                id: "second".into()
            })
        );
    }

    #[test]
    fn header_and_footer_hitboxes_route_each_pill_to_its_own_action() {
        use super::{build_header_bar, build_status_bar};
        use crate::state::{Focus, HeaderAction};
        use crate::theme::ThemeMode;
        use axome_protocol::chat::{ChatServiceTier, ChatThinking};
        use axome_protocol::nix_env::{NixDetection, NixEnvRecord, NixEnvStatus};
        let palette = Palette::with_mode(ThemeMode::Axome);
        let mut state = AppState::new("/repo/rust/Axome".into());
        let mut chat = crate::state::test_chat();
        chat.live.selected.mode = Some("research".into());
        chat.live.selected.agent = Some("axophyte".into());
        chat.live.selected.model = Some("zebes/qwen4-35b".into());
        chat.live.selected.thinking = Some(ChatThinking::Xhigh);
        chat.live.selected.applied_service_tier = Some(ChatServiceTier::Fast);
        chat.live.stats.context_window = 200_000;
        chat.live.stats.context_tokens = 24_000;
        state.chat = Some(chat);
        state.focus = Focus::Transcript;
        state.scroll.sync_bounds(100, 20);
        state.scroll.scroll_by(-40);
        state.nix = Some(NixDetection {
            folder_path: "/repo/rust/Axome".into(),
            detected_files: vec!["flake.nix".into()],
            selected: Some(NixEnvRecord {
                folder_path: "/repo/rust/Axome".into(),
                nix_file: "flake.nix".into(),
                status: NixEnvStatus::Ready,
                env_json: None,
                error_message: None,
                evaluated_at: None,
                created_at: String::new(),
                updated_at: String::new(),
            }),
        });

        let (header, header_hits) = build_header_bar(&state, &palette, 120);
        state.header_hitboxes = header_hits;
        let header_text = line_plain_text(&header);
        let hit = |boxes: &[(usize, usize, HeaderAction)], needle: &str, text: &str| {
            let byte_idx = text.find(needle).expect(needle);
            let col = unicode_width::UnicodeWidthStr::width(&text[..byte_idx]);
            boxes
                .iter()
                .find(|(s, e, _)| col >= *s && col < *e)
                .map(|(_, _, a)| *a)
        };
        assert_eq!(
            hit(&state.header_hitboxes, "◆ /research", &header_text),
            Some(HeaderAction::ActiveMode)
        );
        assert_eq!(
            hit(&state.header_hitboxes, "axophyte", &header_text),
            Some(HeaderAction::Personas)
        );
        assert_eq!(
            hit(&state.header_hitboxes, "◧", &header_text),
            Some(HeaderAction::ToggleDrawer)
        );

        let (footer, footer_hits) = build_status_bar(&state, &palette, 120);
        state.footer_hitboxes = footer_hits;
        let footer_text = line_plain_text(&footer);
        assert_eq!(
            hit(&state.footer_hitboxes, "Transcript", &footer_text),
            Some(HeaderAction::FocusComposer)
        );
        assert_eq!(
            hit(&state.footer_hitboxes, "12%/200.0k", &footer_text),
            Some(HeaderAction::SessionDrawer)
        );
        assert_eq!(
            hit(&state.footer_hitboxes, "nix:ready", &footer_text),
            Some(HeaderAction::Nix)
        );
        assert_eq!(
            hit(&state.footer_hitboxes, "↑50%", &footer_text),
            Some(HeaderAction::ScrollBottom)
        );
        assert_eq!(
            hit(&state.footer_hitboxes, "zebes/qwen4-35b", &footer_text),
            Some(HeaderAction::Models)
        );
        assert_eq!(
            hit(&state.footer_hitboxes, "xhigh", &footer_text),
            Some(HeaderAction::CycleEffort)
        );
        assert_eq!(
            hit(&state.footer_hitboxes, "fast", &footer_text),
            Some(HeaderAction::Tiers)
        );
        assert_eq!(
            hit(&state.footer_hitboxes, "Ctrl+P", &footer_text),
            Some(HeaderAction::Palette)
        );

        // Narrow bar + wide-glyph folder/title truncates the left side; the
        // Sessions hitbox must shrink with it, never swallowing right pills.
        state.folder = "/repo/世界世界世界世界-project".into();
        state.chat.as_mut().unwrap().live.title = Some("界界界界 wide title".into());
        let (header, header_hits) = build_header_bar(&state, &palette, 48);
        let header_text = line_plain_text(&header);
        for (pill, action) in [
            ("◆ /research", HeaderAction::ActiveMode),
            ("axophyte", HeaderAction::Personas),
            ("◧", HeaderAction::ToggleDrawer),
        ] {
            assert_eq!(hit(&header_hits, pill, &header_text), Some(action));
        }
    }
}
