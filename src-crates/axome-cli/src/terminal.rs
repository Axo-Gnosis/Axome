//! Fullscreen alternate-screen terminal lifecycle built on `ratatui` + `crossterm`.
//!
//! Owns raw mode, alternate screen, mouse capture, bracketed paste, Kitty
//! keyboard enhancement, synchronized differential painting, panic/Drop
//! restoration, and clean suspend/resume around `$EDITOR` handoffs.

use std::io::{self, Write};
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result};
use base64::Engine as _;
use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{
    self as ct, BeginSynchronizedUpdate, EndSynchronizedUpdate, EnterAlternateScreen,
    LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::{Frame, Terminal};

/// Active fullscreen alternate-screen Ratatui terminal session.
pub struct FullscreenTerminal {
    terminal: Terminal<CrosstermBackend<io::Stdout>>,
    active: bool,
    kitty_pushed: bool,
}

impl FullscreenTerminal {
    pub fn enter() -> Result<Self> {
        install_panic_restore();
        let backend = CrosstermBackend::new(io::stdout());
        let terminal = Terminal::new(backend).context("initialize ratatui terminal")?;
        let mut term = Self {
            terminal,
            active: false,
            kitty_pushed: false,
        };
        term.activate()?;
        Ok(term)
    }

    pub fn size(&self) -> (u16, u16) {
        ct::size()
            .map(|(c, r)| (c.max(1), r.max(1)))
            .unwrap_or((80, 24))
    }

    pub fn set_title(&mut self, title: &str) {
        let clean: String = title
            .chars()
            .filter(|c| !c.is_control())
            .take(120)
            .collect();
        let mut out = io::stdout().lock();
        let _ = write!(out, "\x1b]0;{clean}\x07");
        let _ = out.flush();
    }

    pub fn invalidate(&mut self) {
        let _ = self.terminal.clear();
    }

    /// Writes `text` to the host clipboard via OSC 52 (with tmux DCS passthrough
    /// when `$TMUX` is set), so copying works both locally and over SSH.
    pub fn copy_to_clipboard(&self, text: &str) -> Result<()> {
        let seq = osc52_sequence(text, std::env::var_os("TMUX").is_some());
        let mut out = io::stdout().lock();
        out.write_all(seq.as_bytes()).context("write OSC 52")?;
        out.flush().context("flush OSC 52")
    }

    /// Renders one frame inside terminal synchronized-output brackets so
    /// repaints never tear during streaming or scrolling. `pre_draw` emits
    /// raw escape sequences (e.g. Kitty graphics transmit/virtual-place)
    /// inside the same synchronized bracket before Ratatui writes cells.
    pub fn draw<F>(&mut self, pre_draw: &str, render: F)
    where
        F: FnOnce(&mut Frame<'_>),
    {
        if !self.active {
            return;
        }
        let _ = execute!(self.terminal.backend_mut(), BeginSynchronizedUpdate);
        if !pre_draw.is_empty() {
            let _ = self.terminal.backend_mut().write_all(pre_draw.as_bytes());
        }
        let _ = self.terminal.draw(render);
        let _ = execute!(self.terminal.backend_mut(), EndSynchronizedUpdate);
    }

    /// Leaves the alternate screen, runs `$VISUAL` / `$EDITOR` on `path`, and
    /// cleanly re-enters fullscreen mode with a forced redraw.
    pub fn run_external_editor(&mut self, path: &Path) -> Result<()> {
        let editor = std::env::var("VISUAL")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| {
                std::env::var("EDITOR")
                    .ok()
                    .filter(|v| !v.trim().is_empty())
            })
            .unwrap_or_else(|| "vi".to_owned());

        self.leave();

        let status = run_editor_command(&editor, path);

        self.activate()?;
        let status = status?;
        if !status.success() {
            anyhow::bail!("editor exited with status {status}");
        }
        Ok(())
    }

    fn leave(&mut self) {
        if !self.active {
            return;
        }
        let mut out = io::stdout();
        let clear_kitty = crate::images::kitty_delete_all(std::env::var_os("TMUX").is_some());
        let _ = out.write_all(clear_kitty.as_bytes());
        if self.kitty_pushed {
            let _ = execute!(out, PopKeyboardEnhancementFlags);
            self.kitty_pushed = false;
        }
        let _ = out.write_all(b"\x1b[>4;0m");
        let _ = execute!(
            out,
            DisableBracketedPaste,
            DisableMouseCapture,
            LeaveAlternateScreen,
            Show,
        );
        let _ = ct::disable_raw_mode();
        let _ = out.flush();
        self.active = false;
    }

    fn activate(&mut self) -> Result<()> {
        if !supports_fullscreen() {
            anyhow::bail!("terminal does not support cursor addressing for fullscreen TUI");
        }
        ct::enable_raw_mode().context("enable terminal raw mode")?;
        let mut out = io::stdout();
        if let Err(err) = execute!(
            out,
            EnterAlternateScreen,
            Hide,
            EnableMouseCapture,
            EnableBracketedPaste,
        ) {
            let _ = ct::disable_raw_mode();
            return Err(err).context("enter alternate screen");
        }
        let _ = out.write_all(b"\x1b[>4;2m");
        self.kitty_pushed = execute!(
            out,
            PushKeyboardEnhancementFlags(
                KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                    | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS
            )
        )
        .is_ok();
        let _ = out.flush();
        self.active = true;
        let _ = self.terminal.clear();
        Ok(())
    }
}

impl Drop for FullscreenTerminal {
    fn drop(&mut self) {
        self.leave();
    }
}

/// Builds an OSC 52 escape sequence for copying `text` to the host clipboard.
/// Wraps in tmux DCS passthrough when `in_tmux` is true.
pub fn osc52_sequence(text: &str, in_tmux: bool) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(text);
    if in_tmux {
        format!("\x1bPtmux;\x1b\x1b]52;c;{encoded}\x07\x1b\\")
    } else {
        format!("\x1b]52;c;{encoded}\x07")
    }
}

fn supports_fullscreen() -> bool {
    !matches!(std::env::var("TERM").as_deref(), Ok("dumb") | Ok(""))
}

fn run_editor_command(editor: &str, path: &Path) -> Result<std::process::ExitStatus> {
    let mut parts = editor.split_whitespace();
    let bin = parts.next().unwrap_or("vi");
    let mut cmd = Command::new(bin);
    for arg in parts {
        cmd.arg(arg);
    }
    cmd.arg(path);
    cmd.status()
        .with_context(|| format!("launch editor '{editor}'"))
}

fn install_panic_restore() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let mut out = io::stdout();
            let _ = out.write_all(b"\x1b[>4;0m");
            let _ = execute!(
                out,
                PopKeyboardEnhancementFlags,
                DisableBracketedPaste,
                DisableMouseCapture,
                LeaveAlternateScreen,
                Show,
            );
            let _ = out.flush();
            let _ = ct::disable_raw_mode();
            prev(info);
        }));
    });
}

#[cfg(test)]
mod tests {
    use super::osc52_sequence;

    #[test]
    fn osc52_sequence_encodes_plain_and_tmux_passthrough() {
        assert_eq!(osc52_sequence("hello", false), "\x1b]52;c;aGVsbG8=\x07");
        assert_eq!(
            osc52_sequence("hello", true),
            "\x1bPtmux;\x1b\x1b]52;c;aGVsbG8=\x07\x1b\\"
        );
    }
}
