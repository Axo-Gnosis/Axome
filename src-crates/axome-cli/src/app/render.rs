//! Fullscreen Ratatui viewport compositor: top header, transcript + drawer
//! split, pinned status banners, composer, bottom status bar, and overlay sheet.

use std::path::Path;

use axome_protocol::chat::{ChatServiceTier, ChatThinking};
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::text::{Line, Span};
use ratatui::Frame;

use crate::overlays::render_overlay;
use crate::panels::render_drawer;
use crate::state::{thinking_label, tier_label, Focus, HeaderAction};
use crate::theme::{join_spans, pad_line, scrollbar_thumb};
use crate::transcript::{format_tokens, render_transcript};

use super::App;

fn draw_lines(frame: &mut Frame<'_>, area: Rect, lines: &[Line<'static>]) {
    let buf = frame.buffer_mut();
    for (i, line) in lines.iter().take(usize::from(area.height)).enumerate() {
        buf.set_line(area.x, area.y + i as u16, line, area.width);
    }
}

impl App<'_> {
    /// Composes the full fixed-size viewport and differential-paints via Ratatui.
    pub(super) fn paint(&mut self) {
        let (width, height) = self.term.size();
        let w = usize::from(width.max(30));
        let h = usize::from(height.max(10));

        // 1. Sleek top status bar with clickable pill hitboxes.
        let header = self.render_header(w);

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
                    "  Queued ({}) · Ctrl+Enter send now · Alt+E edit · Alt+X cancel",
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
            &self.palette,
        );

        let status = self.render_status(w);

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
                &self.rich,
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
        if tx_w > 0 {
            let mut content_w = tx_w.max(16);
            let mut rendered =
                render_transcript(&self.state, &self.palette, &self.rich, content_w as u16);
            if rendered.lines.len() > middle_height && tx_w > 16 {
                content_w = tx_w.saturating_sub(1);
                rendered =
                    render_transcript(&self.state, &self.palette, &self.rich, content_w as u16);
            }
            tx_content_w = content_w;
            self.state.turn_anchors = rendered.turn_anchors;
            self.state.click_targets = rendered.click_targets;
            self.state
                .scroll
                .sync_bounds(rendered.lines.len(), middle_height);

            tx_scrollbar = scrollbar_thumb(
                self.state.scroll.offset,
                rendered.lines.len(),
                middle_height,
            );
            for row_i in 0..middle_height {
                let line = rendered
                    .lines
                    .get(self.state.scroll.offset + row_i)
                    .cloned()
                    .unwrap_or_default();
                tx_visible_lines.push(pad_line(line, content_w));
            }
        }

        self.composer_start_row = 1 + middle_height + bottom_banners.len() + popup_lines.len();
        self.composer_height = composer_lines.len();

        let cursor = if self.overlay.is_none() {
            composer_cursor.map(|(r, c)| (self.composer_start_row + r, c))
        } else {
            None
        };

        let overlay_ref = self.overlay.as_ref();
        let state_ref = &self.state;
        let palette = self.palette;

        self.term.draw(|frame| {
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

    fn render_header(&mut self, width: usize) -> Line<'static> {
        self.state.header_hitboxes.clear();

        let folder_name = Path::new(&self.state.folder)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&self.state.folder);
        let title = self
            .state
            .chat
            .as_ref()
            .and_then(|c| c.live.title.as_deref())
            .unwrap_or("New Chat");

        let left = Line::from(vec![
            Span::raw(" "),
            self.palette.accent("◆"),
            Span::raw(" "),
            self.palette.bright(folder_name),
            Span::raw(" "),
            self.palette.muted("·"),
            Span::raw(" "),
            self.palette.dim(title),
        ]);
        let left_w = left.width();
        self.state
            .header_hitboxes
            .push((0, left_w.min(width), HeaderAction::Sessions));

        // Top bar stays clean: only active non-default mode/persona + panel toggle.
        let mut right_pills: Vec<(Span<'static>, HeaderAction)> = Vec::new();
        if let Some(chat) = self.state.chat.as_ref() {
            let sel = &chat.live.selected;
            if let Some(mode) = sel.mode.as_deref() {
                right_pills.push((
                    self.palette.mode_badge(format!(" ◆ /{mode} ")),
                    HeaderAction::Models,
                ));
            }
            if let Some(agent) = sel.agent.as_deref() {
                right_pills.push((
                    self.palette.persona_badge(format!(" {agent} ")),
                    HeaderAction::Models,
                ));
            }
        }
        let panel_pill = if self.state.drawer.open {
            self.palette.user_badge(" ◧ ")
        } else {
            self.palette.muted(" ◧ ")
        };
        right_pills.push((panel_pill, HeaderAction::ToggleDrawer));

        let mut right_spans = join_spans(
            right_pills.iter().map(|(s, _)| s.clone()).collect(),
            Span::raw(" "),
        )
        .spans;
        right_spans.push(Span::raw(" "));
        let right = Line::from(right_spans);
        let right_w = right.width();
        let mut cursor_col = width.saturating_sub(right_w);
        for (pill, action) in &right_pills {
            let pw = pill.width();
            self.state
                .header_hitboxes
                .push((cursor_col, cursor_col + pw, *action));
            cursor_col += pw + 1;
        }

        self.palette.header_bar(left, right, width)
    }

    fn render_status(&mut self, width: usize) -> Line<'static> {
        self.state.footer_hitboxes.clear();

        if let Some(toast) = self.state.active_toast() {
            let msg = if toast.is_error {
                Line::from(self.palette.err(format!(" ! {}", toast.message)))
            } else {
                Line::from(self.palette.ok(format!(" • {}", toast.message)))
            };
            return self.palette.status_bar(msg, Line::from(" "), width);
        }

        // Quiet Pi-style footer: telemetry on left, active model/effort on right.
        let mut left_parts: Vec<Span<'static>> = Vec::new();
        if self.state.focus != Focus::Composer {
            let focus_name = match self.state.focus {
                Focus::Composer => "Composer",
                Focus::Transcript => "Transcript",
                Focus::Drawer => "Panel",
                Focus::AskCard => "Question",
                Focus::ReviewCard => "Review",
            };
            left_parts.push(self.palette.focus_pill(format!(" {focus_name} ")));
        }
        if let Some(chat) = self.state.chat.as_ref() {
            let stats = &chat.live.stats;
            if stats.context_window > 0 {
                let pct = (stats.context_tokens as f64 / stats.context_window as f64) * 100.0;
                left_parts.push(
                    self.palette
                        .dim(format!("{pct:.0}%/{}", format_tokens(stats.context_window))),
                );
            }
            if let Some(cost) = stats
                .tree
                .as_ref()
                .and_then(|t| t.cost)
                .or(stats.usage.cost)
            {
                if cost > 0.0 {
                    left_parts.push(self.palette.muted(format!("${cost:.3}")));
                }
            }
        }
        if let Some((label, pct)) = self.state.tightest_subscription_usage() {
            let s = format!("sub {label} {pct}%");
            left_parts.push(if pct >= 85 {
                self.palette.err(s)
            } else {
                self.palette.muted(s)
            });
        }
        if let Some(nix) = self.state.nix.as_ref().and_then(|n| n.selected.as_ref()) {
            left_parts.push(self.palette.muted(format!("nix:{}", nix.status.as_str())));
        }
        if !self.state.scroll.follow_bottom && self.state.scroll.max_offset() > 0 {
            let pct = (self.state.scroll.offset * 100) / self.state.scroll.max_offset();
            left_parts.push(self.palette.accent_soft(format!("↑{pct}%")));
        }

        let mut left_spans = vec![Span::raw(" ")];
        left_spans.extend(join_spans(left_parts, self.palette.muted(" · ")).spans);
        let left = Line::from(left_spans);

        let mut right_pills: Vec<(Span<'static>, HeaderAction)> = Vec::new();
        if let Some(chat) = self.state.chat.as_ref() {
            let sel = &chat.live.selected;
            let model_str = sel.model.as_deref().unwrap_or("select model");
            let mut label = model_str.to_owned();
            if sel.thinking != ChatThinking::Off {
                label.push_str(&format!(" · {}", thinking_label(sel.thinking)));
            }
            if sel.applied_service_tier != ChatServiceTier::Standard {
                label.push_str(&format!(" · {}", tier_label(sel.applied_service_tier)));
            }
            right_pills.push((self.palette.dim(label), HeaderAction::Models));
        }
        right_pills.push((self.palette.muted("Ctrl+P"), HeaderAction::Palette));

        let mut right_spans = join_spans(
            right_pills.iter().map(|(s, _)| s.clone()).collect(),
            self.palette.muted("  "),
        )
        .spans;
        right_spans.push(Span::raw(" "));
        let right = Line::from(right_spans);
        let right_w = right.width();
        let mut cursor_col = width.saturating_sub(right_w);
        for (pill, action) in &right_pills {
            let pw = pill.width();
            self.state
                .footer_hitboxes
                .push((cursor_col, cursor_col + pw, *action));
            cursor_col += pw + 2;
        }

        self.palette.status_bar(left, right, width)
    }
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
        let layout = render_drawer(state, &palette, &palette.markdown_renderer(), 34, height);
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
                    artifact: 0,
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
}
