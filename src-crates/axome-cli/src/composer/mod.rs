//! Multi-line composer built on [`TextEditor`].
//!
//! Features:
//! - Solid elevated input bar with half-block caps (no ASCII boxes).
//! - Compact `/` command popup with a right-aligned icon/color legend.
//! - Live argument autocomplete for `/model`, `/thinking`, `/tier`, `/persona`,
//!   `/mode`, `/resume`, `/theme`, and JSON-Schema built-in parameters.
//! - `@` project file fuzzy mentions, paste folding, `axo-predict` ghost text,
//!   and full keyboard editing (`Ctrl+Backspace`, `Ctrl+Delete`, word nav, undo/redo).

mod completion;

use std::path::Path;

use axome_protocol::chat::{ChatCommand, ChatCommandKind, ChatKeywordMatch, ChatPart};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::text::{Line, Span};

use crate::editor::{TextEditAction, TextEditor};
use crate::images::{hash_key, is_image_path, ImageRender, ImageSource, ImageStore};
use crate::theme::{
    join_left_right, join_spans, pad_line, truncate_str, visible_width, Palette, Surface,
};

use self::completion::{
    active_mention_token, active_note_token, build_arg_completions, build_slash_items,
    fuzzy_match_files, fuzzy_match_notes, parse_builtin_args, split_cmd_and_arg,
};
pub use self::completion::{
    fuzzy_score, scan_project_files, CompletionContext, ComposerPopup, PopupEnter, SlashKind,
};

/// Thresholds matching desktop Axome's paste folding.
const PASTE_COLLAPSE_LINES: usize = 20;
const PASTE_COLLAPSE_CHARS: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalCommand {
    Quit,
    Help,
    Resume,
    Theme,
    Tree,
    Settings,
    Sessions,
    New,
    Roles,
    Models,
    Tier,
    Persona,
    Providers,
    Nix,
    Worktree,
    Title,
    Fork,
}

#[derive(Clone, Copy)]
enum LocalTarget {
    Command(LocalCommand),
    Mode,
}

struct LocalPopup {
    kind: SlashKind,
    hint: &'static str,
    description: &'static str,
}

struct LocalSlash {
    // The first name is canonical; aliases are accepted on submission only.
    names: &'static [&'static str],
    target: LocalTarget,
    popup: Option<LocalPopup>,
}

impl LocalSlash {
    const fn command(names: &'static [&'static str], command: LocalCommand) -> Self {
        Self {
            names,
            target: LocalTarget::Command(command),
            popup: None,
        }
    }
}

static LOCAL_COMMANDS: &[LocalSlash] = &[
    LocalSlash {
        popup: Some(LocalPopup {
            kind: SlashKind::Harness,
            hint: "[session]",
            description: "Resume a previous session or open picker",
        }),
        ..LocalSlash::command(&["resume"], LocalCommand::Resume)
    },
    LocalSlash {
        popup: Some(LocalPopup {
            kind: SlashKind::Harness,
            hint: "[axome|terminal]",
            description: "Toggle or pick CLI theme (Axome tokens vs Terminal ANSI)",
        }),
        ..LocalSlash::command(&["theme"], LocalCommand::Theme)
    },
    LocalSlash {
        names: &["mode"],
        target: LocalTarget::Mode,
        popup: Some(LocalPopup {
            kind: SlashKind::Mode,
            hint: "<name|off>",
            description: "Switch or exit active mode",
        }),
    },
    LocalSlash::command(&["tree"], LocalCommand::Tree),
    LocalSlash::command(&["settings", "config"], LocalCommand::Settings),
    LocalSlash::command(&["sessions"], LocalCommand::Sessions),
    LocalSlash::command(&["new"], LocalCommand::New),
    LocalSlash::command(&["models"], LocalCommand::Models),
    LocalSlash::command(&["roles"], LocalCommand::Roles),
    LocalSlash::command(&["persona"], LocalCommand::Persona),
    LocalSlash::command(&["tier"], LocalCommand::Tier),
    LocalSlash::command(&["providers", "login"], LocalCommand::Providers),
    LocalSlash::command(&["nix"], LocalCommand::Nix),
    LocalSlash::command(&["worktree"], LocalCommand::Worktree),
    LocalSlash::command(&["title"], LocalCommand::Title),
    LocalSlash::command(&["fork"], LocalCommand::Fork),
    LocalSlash::command(&["help"], LocalCommand::Help),
    LocalSlash::command(&["quit", "exit"], LocalCommand::Quit),
];

/// Result of parsing a submitted composer draft.
#[derive(Debug, Clone, PartialEq)]
pub enum ParsedSubmission {
    /// Explicit CLI shortcut (`/resume`, `/tree`, `/settings`, etc.).
    CliCommand { command: LocalCommand, arg: String },
    /// Enter or leave an Axo mode (`/plan ...`, `/research ...`, `/mode off`).
    Mode {
        mode: Option<String>,
        parts: Vec<ChatPart>,
    },
    /// Run a session catalog command (`ChatCommandKind::Builtin` or `Registered`).
    SessionCommand {
        name: String,
        args: serde_json::Value,
    },
    /// Inline shell escape (`!cmd` runs locally; `!!cmd` also attaches output to the draft).
    Shell { command: String, attach: bool },
    /// Regular prompt, steer, or follow-up (including skills, which are sent as text).
    Parts(Vec<ChatPart>),
}

/// Interactive composer widget state.
pub struct Composer {
    pub editor: TextEditor,
    pub pastes: Vec<String>,
    pub attachments: Vec<(String, String)>,
    pub history: Vec<String>,
    pub history_cursor: Option<usize>,
    pub saved_draft: Option<String>,
    pub popup: Option<ComposerPopup>,
    /// Editor revision where popup was explicitly dismissed or finished,
    /// preventing it from immediately re-opening on the same unchanged text.
    pub dismissed_at_rev: Option<u64>,
    pub ghost: Option<String>,
    pub keywords: Vec<ChatKeywordMatch>,
    pub project_files: Vec<String>,
}

impl Default for Composer {
    fn default() -> Self {
        Self::new()
    }
}

impl Composer {
    pub fn new() -> Self {
        Self {
            editor: TextEditor::new(),
            pastes: Vec::new(),
            attachments: Vec::new(),
            history: Vec::new(),
            history_cursor: None,
            saved_draft: None,
            popup: None,
            dismissed_at_rev: None,
            ghost: None,
            keywords: Vec::new(),
            project_files: Vec::new(),
        }
    }

    pub fn text(&self) -> &str {
        self.editor.text()
    }

    pub fn is_empty(&self) -> bool {
        self.editor.is_empty()
    }

    pub fn clear(&mut self) {
        self.editor.clear();
        self.pastes.clear();
        self.attachments.clear();
        self.popup = None;
        self.dismissed_at_rev = None;
        self.ghost = None;
        self.keywords.clear();
        self.history_cursor = None;
        self.saved_draft = None;
    }

    pub fn prepend_parts(&mut self, parts: &[ChatPart]) {
        let mut prefix = String::new();
        for part in parts {
            match part {
                ChatPart::Text { text } => prefix.push_str(text),
                ChatPart::Paste { text } => {
                    let marker = self.store_paste(text.clone());
                    prefix.push_str(&marker);
                }
                ChatPart::File { path } => {
                    prefix.push('@');
                    prefix.push_str(path);
                }
                ChatPart::Content { name, .. } => {
                    prefix.push_str(&format!("[file:{name}]"));
                }
                ChatPart::Saved { url, .. } => {
                    prefix.push_str(url);
                }
            }
        }
        let current = self.editor.text().to_owned();
        let combined = if current.is_empty() {
            prefix
        } else {
            format!("{prefix}\n{current}")
        };
        self.editor.set_text(combined);
        self.editor.move_to_end();
    }

    pub fn insert_paste(&mut self, raw: &str, wrap_width: usize) {
        let normalized = TextEditor::normalize_paste(raw);
        let line_count = normalized.lines().count();
        if line_count > PASTE_COLLAPSE_LINES || normalized.chars().count() > PASTE_COLLAPSE_CHARS {
            let marker = self.store_paste(normalized);
            self.editor
                .apply(TextEditAction::Paste(marker), wrap_width.max(10));
        } else {
            self.editor
                .apply(TextEditAction::Paste(normalized), wrap_width.max(10));
        }
        self.ghost = None;
    }

    fn store_paste(&mut self, text: String) -> String {
        self.pastes.push(text);
        let idx = self.pastes.len();
        let lines = self.pastes[idx - 1].lines().count().max(1);
        format!("[paste #{idx}: {lines} lines]")
    }

    /// Attaches raw image bytes (base64-encoded) as an inline `[img #N: name]` chip
    /// that expands to `ChatPart::Content` on send.
    pub fn insert_image_attachment(&mut self, name: String, bytes_b64: String, wrap_width: usize) {
        self.attachments.push((name.clone(), bytes_b64));
        let idx = self.attachments.len();
        let marker = format!("[img #{idx}: {name}] ");
        self.editor
            .apply(TextEditAction::Paste(marker), wrap_width.max(10));
        self.ghost = None;
    }

    /// Inserts a `note://<id>` reference chip into the composer.
    pub fn insert_note_ref(&mut self, note_id: &str, wrap_width: usize) {
        self.editor.apply(
            TextEditAction::Paste(format!("note://{note_id} ")),
            wrap_width.max(10),
        );
        self.ghost = None;
    }

    pub fn accept_ghost(&mut self, wrap_width: usize) -> bool {
        let Some(ghost) = self.ghost.take() else {
            return false;
        };
        if ghost.is_empty() {
            return false;
        }
        self.editor
            .apply(TextEditAction::Paste(ghost), wrap_width.max(10));
        true
    }

    pub fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let next_idx = match self.history_cursor {
            None => {
                self.saved_draft = Some(self.editor.text().to_owned());
                self.history.len() - 1
            }
            Some(0) => 0,
            Some(i) => i - 1,
        };
        self.history_cursor = Some(next_idx);
        let text = self.history[next_idx].clone();
        self.editor.set_text(text);
        self.editor.move_to_end();
        self.ghost = None;
    }

    pub fn history_next(&mut self) {
        let Some(idx) = self.history_cursor else {
            return;
        };
        if idx + 1 < self.history.len() {
            let next = idx + 1;
            self.history_cursor = Some(next);
            let text = self.history[next].clone();
            self.editor.set_text(text);
            self.editor.move_to_end();
        } else {
            self.history_cursor = None;
            let draft = self.saved_draft.take().unwrap_or_default();
            self.editor.set_text(draft);
            self.editor.move_to_end();
        }
        self.ghost = None;
    }

    pub fn record_history(&mut self, raw: &str) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.history.last().map(|s| s.as_str()) != Some(trimmed) {
            self.history.push(trimmed.to_owned());
            if self.history.len() > 200 {
                self.history.remove(0);
            }
        }
        self.history_cursor = None;
        self.saved_draft = None;
    }

    /// Dismisses the active popup until the editor text changes again.
    pub fn dismiss_popup(&mut self) {
        self.popup = None;
        self.dismissed_at_rev = Some(self.editor.text_revision());
    }

    /// Recomputes `/command`, `/command <arg>`, or `@file` completion popup.
    pub fn refresh_popup(&mut self, ctx: &CompletionContext<'_>) {
        if self.dismissed_at_rev == Some(self.editor.text_revision()) {
            self.popup = None;
            return;
        }
        self.dismissed_at_rev = None;

        let text = self.editor.text();
        let cursor = self.editor.cursor().min(text.len());
        let before = &text[..cursor];

        // Suppress completion popups inside inline `!cmd` / `!!cmd` shell commands.
        if text.trim_start().starts_with('!') {
            self.popup = None;
            return;
        }

        // 1. Slash command name completion: `/partial`
        if let Some(rest) = before.strip_prefix('/') {
            if !rest.contains(char::is_whitespace) {
                let query = rest.to_lowercase();
                let items = build_slash_items(&query, ctx.commands, ctx.running);
                if items.is_empty() {
                    self.popup = None;
                } else {
                    let prev_sel = match &self.popup {
                        Some(ComposerPopup::Slash { selected, .. }) => *selected,
                        _ => 0,
                    };
                    self.popup = Some(ComposerPopup::Slash {
                        selected: prev_sel.min(items.len().saturating_sub(1)),
                        items,
                    });
                }
                return;
            }

            // 2. Slash command ARGUMENT completion: `/cmd <arg>` (when no `@` mention is active)
            if active_mention_token(before).is_none() {
                if let Some((cmd_name, after_cmd)) = split_cmd_and_arg(rest) {
                    let arg_start = cursor.saturating_sub(after_cmd.len());
                    if let Some((header, usage, items, slot_offset)) =
                        build_arg_completions(cmd_name, after_cmd, ctx)
                    {
                        let prev_sel = match &self.popup {
                            Some(ComposerPopup::CommandArg { selected, .. }) => *selected,
                            _ => 0,
                        };
                        self.popup = Some(ComposerPopup::CommandArg {
                            header,
                            usage,
                            arg_range: (arg_start + slot_offset)..cursor,
                            selected: prev_sel.min(items.len().saturating_sub(1)),
                            items,
                        });
                        return;
                    }
                }
            }
        }

        // 3. `@path` file mention popup.
        if let Some((start, query)) = active_mention_token(before) {
            let items = fuzzy_match_files(&self.project_files, query, 10);
            if items.is_empty() {
                self.popup = None;
            } else {
                let prev_sel = match &self.popup {
                    Some(ComposerPopup::Mention { selected, .. }) => *selected,
                    _ => 0,
                };
                self.popup = Some(ComposerPopup::Mention {
                    token_range: start..cursor,
                    selected: prev_sel.min(items.len().saturating_sub(1)),
                    items,
                });
            }
            return;
        }

        // 4. `#note` project note mention popup.
        if let Some((start, query)) = active_note_token(before) {
            let items = fuzzy_match_notes(ctx.notes, query, 8);
            if items.is_empty() {
                self.popup = None;
            } else {
                let prev_sel = match &self.popup {
                    Some(ComposerPopup::NoteMention { selected, .. }) => *selected,
                    _ => 0,
                };
                self.popup = Some(ComposerPopup::NoteMention {
                    token_range: start..cursor,
                    selected: prev_sel.min(items.len().saturating_sub(1)),
                    items,
                });
            }
            return;
        }

        self.popup = None;
    }

    pub fn popup_has_selectable_items(&self) -> bool {
        match &self.popup {
            Some(ComposerPopup::Slash { items, .. }) => !items.is_empty(),
            Some(ComposerPopup::CommandArg { items, .. }) => !items.is_empty(),
            Some(ComposerPopup::Mention { items, .. }) => !items.is_empty(),
            Some(ComposerPopup::NoteMention { items, .. }) => !items.is_empty(),
            None => false,
        }
    }

    pub fn popup_move(&mut self, delta: isize) {
        match &mut self.popup {
            Some(ComposerPopup::Slash { items, selected }) if !items.is_empty() => {
                let len = items.len() as isize;
                *selected = ((*selected as isize + delta).rem_euclid(len)) as usize;
            }
            Some(ComposerPopup::CommandArg {
                items, selected, ..
            }) if !items.is_empty() => {
                let len = items.len() as isize;
                *selected = ((*selected as isize + delta).rem_euclid(len)) as usize;
            }
            Some(ComposerPopup::Mention {
                items, selected, ..
            }) if !items.is_empty() => {
                let len = items.len() as isize;
                *selected = ((*selected as isize + delta).rem_euclid(len)) as usize;
            }
            Some(ComposerPopup::NoteMention {
                items, selected, ..
            }) if !items.is_empty() => {
                let len = items.len() as isize;
                *selected = ((*selected as isize + delta).rem_euclid(len)) as usize;
            }
            _ => {}
        }
    }

    /// Decides what pressing `Enter` should do while `self.popup` is open,
    /// preventing the popup from trapping the user when they want to fire a command.
    pub fn popup_enter_action(&self) -> PopupEnter {
        let Some(popup) = self.popup.as_ref() else {
            return PopupEnter::Submit;
        };
        let trimmed = self.editor.text().trim();
        match popup {
            ComposerPopup::Slash { items, selected } => {
                let Some(item) = items.get(*selected) else {
                    return PopupEnter::Submit;
                };
                if item.disabled {
                    return PopupEnter::Accept;
                }
                let exact = trimmed
                    .strip_prefix('/')
                    .is_some_and(|name| name.eq_ignore_ascii_case(&item.name));
                if exact {
                    PopupEnter::Submit
                } else if item.hint.is_none() {
                    PopupEnter::AcceptAndSubmit
                } else {
                    PopupEnter::Accept
                }
            }
            ComposerPopup::CommandArg {
                arg_range,
                items,
                selected,
                ..
            } => {
                let Some(item) = items.get(*selected) else {
                    return PopupEnter::Submit;
                };
                let current_arg = self
                    .editor
                    .text()
                    .get(arg_range.clone())
                    .unwrap_or("")
                    .trim();
                if current_arg.eq_ignore_ascii_case(item.insert.trim())
                    || current_arg.eq_ignore_ascii_case(item.label.trim())
                {
                    PopupEnter::Submit
                } else {
                    PopupEnter::AcceptAndSubmit
                }
            }
            ComposerPopup::Mention { items, .. } => {
                if items.is_empty() {
                    PopupEnter::Submit
                } else {
                    PopupEnter::Accept
                }
            }
            ComposerPopup::NoteMention { items, .. } => {
                if items.is_empty() {
                    PopupEnter::Submit
                } else {
                    PopupEnter::Accept
                }
            }
        }
    }

    /// Applies the highlighted popup item into the editor. Returns `true` if
    /// something was inserted.
    pub fn accept_popup(&mut self) -> bool {
        let Some(popup) = self.popup.take() else {
            return false;
        };
        match popup {
            ComposerPopup::Slash { items, selected } => {
                let Some(item) = items.get(selected) else {
                    return false;
                };
                if item.disabled {
                    return false;
                }
                let cursor = self.editor.cursor();
                self.editor.replace_range(0..cursor, &item.insert);
                self.ghost = None;
                self.dismissed_at_rev = None;
                true
            }
            ComposerPopup::CommandArg {
                arg_range,
                items,
                selected,
                ..
            } => {
                let Some(item) = items.get(selected) else {
                    return false;
                };
                self.editor.replace_range(arg_range, &item.insert);
                self.ghost = None;
                // Keep popup closed after accepting an argument so the next Enter fires!
                self.dismissed_at_rev = Some(self.editor.text_revision());
                true
            }
            ComposerPopup::Mention {
                token_range,
                items,
                selected,
            } => {
                let Some(path) = items.get(selected) else {
                    return false;
                };
                self.editor.replace_range(token_range, &format!("@{path} "));
                self.ghost = None;
                self.dismissed_at_rev = Some(self.editor.text_revision());
                true
            }
            ComposerPopup::NoteMention {
                token_range,
                items,
                selected,
            } => {
                let Some(note) = items.get(selected) else {
                    return false;
                };
                self.editor
                    .replace_range(token_range, &format!("note://{} ", note.id));
                self.ghost = None;
                self.dismissed_at_rev = Some(self.editor.text_revision());
                true
            }
        }
    }

    pub fn parse_submission(
        &self,
        commands: &[ChatCommand],
        folder: &Path,
    ) -> Option<ParsedSubmission> {
        let raw = self.editor.text();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }

        if let Some(after_bang) = trimmed.strip_prefix('!') {
            let (attach, cmd) = match after_bang.strip_prefix('!') {
                Some(rest) => (true, rest.trim()),
                None => (false, after_bang.trim()),
            };
            if !cmd.is_empty() {
                return Some(ParsedSubmission::Shell {
                    command: cmd.to_owned(),
                    attach,
                });
            }
        }

        if let Some(after_slash) = trimmed.strip_prefix('/') {
            let (cmd_name, rest) = split_first_word(after_slash);

            if let Some(cmd) = commands.iter().find(|c| c.name == cmd_name) {
                match &cmd.kind {
                    ChatCommandKind::Mode { .. } => {
                        let parts = if rest.trim().is_empty() {
                            Vec::new()
                        } else {
                            self.build_parts(rest.trim(), folder)
                        };
                        return Some(ParsedSubmission::Mode {
                            mode: Some(cmd.name.clone()),
                            parts,
                        });
                    }
                    ChatCommandKind::Builtin { parameters } => {
                        let args = parse_builtin_args(parameters, rest);
                        return Some(ParsedSubmission::SessionCommand {
                            name: cmd.name.clone(),
                            args,
                        });
                    }
                    ChatCommandKind::Registered { .. } => {
                        return Some(ParsedSubmission::SessionCommand {
                            name: cmd.name.clone(),
                            args: serde_json::json!({ "args": rest }),
                        });
                    }
                    ChatCommandKind::Skill { .. } => {
                        return Some(ParsedSubmission::Parts(self.build_parts(raw, folder)));
                    }
                }
            }

            if let Some(local) = LOCAL_COMMANDS.iter().find(|entry| {
                entry
                    .names
                    .iter()
                    .any(|name| cmd_name.eq_ignore_ascii_case(name))
            }) {
                let arg = rest.trim();
                return Some(match local.target {
                    LocalTarget::Command(command) => ParsedSubmission::CliCommand {
                        command,
                        arg: arg.to_owned(),
                    },
                    LocalTarget::Mode => {
                        let exits = arg.is_empty()
                            || arg.eq_ignore_ascii_case("off")
                            || arg.eq_ignore_ascii_case("none");
                        ParsedSubmission::Mode {
                            mode: (!exits).then(|| arg.to_owned()),
                            parts: Vec::new(),
                        }
                    }
                });
            }
        }

        Some(ParsedSubmission::Parts(self.build_parts(raw, folder)))
    }

    pub fn build_parts(&self, raw: &str, folder: &Path) -> Vec<ChatPart> {
        let mut parts = Vec::new();
        let mut buf = String::new();
        let bytes = raw.as_bytes();
        let mut i = 0;

        while i < bytes.len() {
            if raw[i..].starts_with("[paste #") {
                if let Some(end_rel) = raw[i..].find(']') {
                    let marker = &raw[i..=i + end_rel];
                    if let Some(idx) = parse_paste_index(marker) {
                        if let Some(paste_text) = self.pastes.get(idx.saturating_sub(1)) {
                            if !buf.is_empty() {
                                parts.push(ChatPart::Text {
                                    text: std::mem::take(&mut buf),
                                });
                            }
                            parts.push(ChatPart::Paste {
                                text: paste_text.clone(),
                            });
                            i += end_rel + 1;
                            continue;
                        }
                    }
                }
            }

            if raw[i..].starts_with("[img #") {
                if let Some(end_rel) = raw[i..].find(']') {
                    let marker = &raw[i..=i + end_rel];
                    if let Some(idx) = parse_img_index(marker) {
                        if let Some((name, bytes_b64)) = self.attachments.get(idx.saturating_sub(1))
                        {
                            if !buf.is_empty() {
                                parts.push(ChatPart::Text {
                                    text: std::mem::take(&mut buf),
                                });
                            }
                            parts.push(ChatPart::Content {
                                name: name.clone(),
                                bytes: bytes_b64.clone(),
                            });
                            i += end_rel + 1;
                            continue;
                        }
                    }
                }
            }

            let prev_is_ws = i == 0
                || raw[..i]
                    .chars()
                    .next_back()
                    .is_some_and(char::is_whitespace);
            if prev_is_ws && raw[i..].starts_with("note://") {
                let token_end = raw[i..]
                    .find(char::is_whitespace)
                    .map(|rel| i + rel)
                    .unwrap_or(raw.len());
                let candidate = &raw[i..token_end];
                if candidate.len() > "note://".len() {
                    if !buf.is_empty() {
                        parts.push(ChatPart::Text {
                            text: std::mem::take(&mut buf),
                        });
                    }
                    parts.push(ChatPart::File {
                        path: candidate.to_owned(),
                    });
                    i = token_end;
                    continue;
                }
            }
            if prev_is_ws && bytes[i] == b'@' {
                let token_end = raw[i + 1..]
                    .find(char::is_whitespace)
                    .map(|rel| i + 1 + rel)
                    .unwrap_or(raw.len());
                let candidate = &raw[i + 1..token_end];
                if !candidate.is_empty() && looks_like_file_mention(candidate, folder) {
                    if !buf.is_empty() {
                        parts.push(ChatPart::Text {
                            text: std::mem::take(&mut buf),
                        });
                    }
                    parts.push(ChatPart::File {
                        path: candidate.to_owned(),
                    });
                    i = token_end;
                    continue;
                }
            }

            let ch = raw[i..].chars().next().unwrap();
            buf.push(ch);
            i += ch.len_utf8();
        }

        if !buf.is_empty() {
            parts.push(ChatPart::Text { text: buf });
        }
        parts
    }

    /// Renders a clean, decluttered borderless composer surface (no static
    /// shortcut spam, no ASCII box borders), plus a horizontal thumbnail strip
    /// above the input bar when image attachments are present and inline images
    /// are active.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &self,
        width: u16,
        focused: bool,
        running: bool,
        active_mode: Option<&str>,
        placeholder: &str,
        folder: &Path,
        palette: &Palette,
        images: &mut ImageStore,
    ) -> (
        Vec<Line<'static>>,
        Vec<Line<'static>>,
        Option<(usize, usize)>,
    ) {
        let w = usize::from(width.max(24));
        let inner_w = w.saturating_sub(4).max(10);

        let popup_lines = self.render_popup(w, palette);
        let surface = if focused {
            Surface::Composer
        } else {
            Surface::ComposerIdle
        };
        let thumb_lines = self.render_image_thumbnails(w, folder, surface, palette, images);

        let proj = self.editor.projection(inner_w);
        let text = self.editor.text();
        let total_rows = proj.lines().len().max(1);
        let max_visible_rows = 6usize;
        let cursor = proj.cursor();
        let scroll_top = if cursor.row() >= max_visible_rows {
            cursor.row() + 1 - max_visible_rows
        } else {
            0
        };
        let visible_rows = total_rows.min(max_visible_rows);

        let prompt_ch = if palette.caps.unicode { "›" } else { ">" };
        let prompt_glyph = if !focused {
            palette.muted(prompt_ch)
        } else if running {
            palette.warn(prompt_ch)
        } else if active_mode.is_some() {
            palette.violet(prompt_ch)
        } else {
            palette.accent(prompt_ch)
        };
        // Optional contextual strip ONLY when something meaningful is active
        // (active mode, fired keywords, or running steer/follow-up indicator).
        let mut context_tags: Vec<Span<'static>> = Vec::new();
        if let Some(mode) = active_mode {
            context_tags.push(palette.mode_badge(format!(" ◆ /{mode} ")));
        }
        for kw in &self.keywords {
            context_tags.push(palette.keyword_chip(format!(" {} ", kw.name)));
        }
        if let Some(after_bang) = text.trim_start().strip_prefix('!') {
            let label = if after_bang.starts_with('!') {
                "!! shell -> attach output to draft"
            } else {
                "! local shell (not sent to model)"
            };
            context_tags.push(palette.accent_soft(label));
        }
        if running {
            context_tags.push(palette.warn("Enter steer · Alt+Enter follow-up"));
        }

        let has_context_row = !context_tags.is_empty();
        // Default single-line state: thin half-block top cap (`▄`), solid middle
        // input row (` › <input>`), and thin half-block bottom cap (`▀`).
        // Image thumbnails sit natively inside the solid composer surface above
        // the input row (no wireframe box borders).
        let mut lines =
            Vec::with_capacity(thumb_lines.len() + visible_rows + usize::from(has_context_row) + 2);
        lines.push(palette.composer_cap_top(focused, w));
        lines.extend(thumb_lines);
        if has_context_row {
            let mut spans = vec![Span::raw("   ")];
            spans.extend(join_spans(context_tags, Span::raw(" ")).spans);
            lines.push(palette.surface_line(Line::from(spans), surface, w));
        }

        let text_start_row = lines.len();
        let mut rel_cursor = None;
        for row_offset in 0..visible_rows {
            let row_idx = scroll_top + row_offset;
            let raw_line = proj.line(text, row_idx).unwrap_or("");
            let is_cursor_row = row_idx == cursor.row();

            let display: Line<'static> = if text.is_empty() && row_offset == 0 {
                Line::from(palette.muted(truncate_str(placeholder, inner_w, Some("…"))))
            } else if is_cursor_row {
                if let Some(ghost) = self.ghost.as_deref() {
                    if cursor.offset() == text.len() && !ghost.is_empty() {
                        let mut spans = style_composer_spans(raw_line, palette);
                        let rem = inner_w.saturating_sub(visible_width(raw_line));
                        let ghost_fit = truncate_str(ghost, rem, None);
                        if !ghost_fit.is_empty() {
                            spans.push(palette.ghost(ghost_fit));
                        }
                        Line::from(spans)
                    } else {
                        Line::from(style_composer_spans(raw_line, palette))
                    }
                } else {
                    Line::from(style_composer_spans(raw_line, palette))
                }
            } else {
                Line::from(style_composer_spans(raw_line, palette))
            };

            if focused && is_cursor_row {
                rel_cursor = Some((
                    text_start_row + row_offset,
                    3 + cursor.column().min(inner_w),
                ));
            }

            let mut row_spans = if row_idx == 0 {
                vec![Span::raw(" "), prompt_glyph.clone(), Span::raw(" ")]
            } else {
                vec![Span::raw("   ")]
            };
            row_spans.extend(pad_line(display, inner_w).spans);
            lines.push(palette.surface_line(Line::from(row_spans), surface, w));
        }
        lines.push(palette.composer_cap_bottom(focused, w));

        (popup_lines, lines, rel_cursor)
    }

    fn active_image_chips(&self, folder: &Path) -> Vec<(String, ImageSource)> {
        let raw = self.editor.text();
        let bytes = raw.as_bytes();
        let mut seen = std::collections::HashSet::new();
        let mut chips = Vec::new();
        let mut i = 0usize;

        while i < bytes.len() {
            if raw[i..].starts_with("[img #") {
                if let Some(end_rel) = raw[i..].find(']') {
                    let marker = &raw[i..=i + end_rel];
                    if let Some(idx) = parse_img_index(marker) {
                        if let Some((_name, bytes_b64)) =
                            self.attachments.get(idx.saturating_sub(1))
                        {
                            let key = hash_key("composer", bytes_b64);
                            if seen.insert(key.clone()) {
                                chips.push((
                                    format!("#{idx}"),
                                    ImageSource::Base64 {
                                        key,
                                        data: bytes_b64.clone(),
                                    },
                                ));
                            }
                            i += end_rel + 1;
                            continue;
                        }
                    }
                }
            }

            let prev_is_ws = i == 0
                || raw[..i]
                    .chars()
                    .next_back()
                    .is_some_and(char::is_whitespace);
            if prev_is_ws && bytes[i] == b'@' {
                let token_end = raw[i + 1..]
                    .find(char::is_whitespace)
                    .map(|rel| i + 1 + rel)
                    .unwrap_or(raw.len());
                let candidate = &raw[i + 1..token_end];
                if !candidate.is_empty() && is_image_path(Path::new(candidate)) {
                    let full = {
                        let p = Path::new(candidate);
                        if p.is_absolute() {
                            p.to_path_buf()
                        } else {
                            folder.join(p)
                        }
                    };
                    if full.is_file() {
                        let key = format!("file:{}", full.display());
                        if seen.insert(key.clone()) {
                            let label = full
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or(candidate)
                                .to_owned();
                            chips.push((label, ImageSource::LocalPath { key, path: full }));
                        }
                    }
                }
                i = token_end;
                continue;
            }

            let ch = raw[i..].chars().next().unwrap();
            i += ch.len_utf8();
        }

        chips
    }

    fn render_image_thumbnails(
        &self,
        w: usize,
        folder: &Path,
        surface: Surface,
        palette: &Palette,
        images: &mut ImageStore,
    ) -> Vec<Line<'static>> {
        if !images.active() {
            return Vec::new();
        }
        let chips = self.active_image_chips(folder);
        if chips.is_empty() {
            return Vec::new();
        }

        const TILE_COLS: usize = 14;
        const THUMB_ROWS: usize = 3;
        const TILE_GAP: usize = 3;
        const TOTAL_ROWS: usize = THUMB_ROWS + 1;

        let mut rows: Vec<Vec<Span<'static>>> = vec![vec![Span::raw("   ")]; TOTAL_ROWS];
        let mut x = 3usize;
        let mut drawn = 0usize;

        for (label, source) in &chips {
            let need = if drawn > 0 {
                TILE_GAP + TILE_COLS
            } else {
                TILE_COLS
            };
            if x + need > w.saturating_sub(1) {
                break;
            }
            if drawn > 0 {
                for row in &mut rows {
                    row.push(Span::raw(" ".repeat(TILE_GAP)));
                }
                x += TILE_GAP;
            }

            let tile_rows =
                render_thumb_tile(label, source, TILE_COLS, THUMB_ROWS, palette, images);
            for (r, tile_line) in tile_rows.into_iter().enumerate() {
                rows[r].extend(tile_line.spans);
            }
            x += TILE_COLS;
            drawn += 1;
        }

        if drawn == 0 {
            return Vec::new();
        }

        let remaining = chips.len().saturating_sub(drawn);
        if remaining > 0 {
            let more = format!("  +{remaining}");
            if x + visible_width(&more) <= w.saturating_sub(1) {
                rows[THUMB_ROWS / 2].push(palette.dim(more));
            }
        }

        let mut out: Vec<Line<'static>> = rows
            .into_iter()
            .map(|spans| palette.surface_line(Line::from(spans), surface, w))
            .collect();
        out.push(palette.surface_line(Line::default(), surface, w));
        out
    }

    fn render_popup(&self, w: usize, palette: &Palette) -> Vec<Line<'static>> {
        let Some(popup) = self.popup.as_ref() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        out.push(palette.divider(w));
        let inner = w.saturating_sub(4).max(20);
        match popup {
            ComposerPopup::Slash { items, selected } => {
                // Single compact header row with right-aligned icon/color legend.
                let legend = Line::from(vec![
                    palette.warn("◆"),
                    Span::raw(" "),
                    palette.muted("mode"),
                    Span::raw("  "),
                    palette.ok("✦"),
                    Span::raw(" "),
                    palette.muted("skill"),
                    Span::raw("  "),
                    palette.accent_soft("▸"),
                    Span::raw(" "),
                    palette.muted("harness"),
                    Span::raw("  "),
                    palette.violet("⚡"),
                    Span::raw(" "),
                    palette.muted("ext"),
                    Span::raw(" "),
                ]);
                let hdr = join_left_right(
                    Line::from(vec![Span::raw("  "), palette.dim("Commands")]),
                    legend,
                    w,
                );
                out.push(palette.surface_line(hdr, Surface::Popup, w));

                let start = selected.saturating_sub(7);
                for (i, item) in items.iter().enumerate().skip(start).take(9) {
                    let (icon, styled_name) = if item.disabled {
                        (palette.muted("·"), palette.muted(format!("/{}", item.name)))
                    } else {
                        match item.kind {
                            SlashKind::Mode => {
                                (palette.warn("◆"), palette.warn(format!("/{}", item.name)))
                            }
                            SlashKind::Skill => {
                                (palette.ok("✦"), palette.ok(format!("/{}", item.name)))
                            }
                            SlashKind::Harness => (
                                palette.accent_soft("▸"),
                                palette.accent_soft(format!("/{}", item.name)),
                            ),
                            SlashKind::Extension => (
                                palette.violet("⚡"),
                                palette.violet(format!("/{}", item.name)),
                            ),
                        }
                    };
                    let mut name_spans = vec![icon, Span::raw(" "), styled_name];
                    if let Some(h) = item.hint.as_deref() {
                        name_spans.push(Span::raw(" "));
                        name_spans.push(palette.muted(h));
                    }
                    let name_col = pad_line(Line::from(name_spans), 26);
                    let desc_budget = inner.saturating_sub(28);
                    let desc = truncate_str(&item.description, desc_budget, Some("…"));
                    let desc_styled = if item.disabled {
                        palette.muted(format!("{desc} (idle only)"))
                    } else {
                        palette.dim(desc)
                    };
                    let mut row_spans = vec![Span::raw("  ")];
                    row_spans.extend(name_col.spans);
                    row_spans.push(Span::raw(" "));
                    row_spans.push(desc_styled);
                    let row = Line::from(row_spans);
                    if i == *selected {
                        out.push(palette.selected_line(row, w));
                    } else {
                        out.push(palette.surface_line(row, Surface::Popup, w));
                    }
                }
            }
            ComposerPopup::CommandArg {
                header,
                usage,
                items,
                selected,
                ..
            } => {
                let hdr = join_left_right(
                    Line::from(vec![Span::raw("  "), palette.accent_soft(header.as_str())]),
                    Line::from(vec![palette.muted(usage.as_str()), Span::raw(" ")]),
                    w,
                );
                out.push(palette.surface_line(hdr, Surface::Popup, w));

                let start = selected.saturating_sub(7);
                for (i, item) in items.iter().enumerate().skip(start).take(8) {
                    let lbl = if item.is_role {
                        palette.role_badge(format!(" {} ", item.label))
                    } else {
                        palette.bright(item.label.as_str())
                    };
                    let left = pad_line(Line::from(lbl), 30);
                    let desc_budget = inner.saturating_sub(32);
                    let desc = palette.dim(truncate_str(&item.description, desc_budget, Some("…")));
                    let mut row_spans = vec![Span::raw("  ")];
                    row_spans.extend(left.spans);
                    row_spans.push(Span::raw(" "));
                    row_spans.push(desc);
                    let row = Line::from(row_spans);
                    if i == *selected {
                        out.push(palette.selected_line(row, w));
                    } else {
                        out.push(palette.surface_line(row, Surface::Popup, w));
                    }
                }
            }
            ComposerPopup::Mention {
                items, selected, ..
            } => {
                let hdr = Line::from(vec![
                    Span::raw("  "),
                    palette.accent_soft(format!("@ Mention file ({})", items.len())),
                ]);
                out.push(palette.surface_line(hdr, Surface::Popup, w));
                let start = selected.saturating_sub(7);
                for (i, path) in items.iter().enumerate().skip(start).take(8) {
                    let row = Line::from(vec![
                        Span::raw("  "),
                        palette.muted("@"),
                        Span::raw(" "),
                        Span::raw(truncate_str(path, inner, Some("…"))),
                    ]);
                    if i == *selected {
                        out.push(palette.selected_line(row, w));
                    } else {
                        out.push(palette.surface_line(row, Surface::Popup, w));
                    }
                }
            }
            ComposerPopup::NoteMention {
                items, selected, ..
            } => {
                let hdr = Line::from(vec![
                    Span::raw("  "),
                    palette.accent_soft(format!("# Mention note ({})", items.len())),
                ]);
                out.push(palette.surface_line(hdr, Surface::Popup, w));
                let start = selected.saturating_sub(7);
                for (i, note) in items.iter().enumerate().skip(start).take(8) {
                    let pin = if note.pinned { "★ " } else { "" };
                    let mut spans = vec![
                        Span::raw("  "),
                        palette.muted("#"),
                        Span::raw(" "),
                        Span::raw(format!(
                            "{pin}{}",
                            truncate_str(&note.title, inner.saturating_sub(18), Some("…"))
                        )),
                    ];
                    if !note.tags.is_empty() {
                        spans.push(Span::raw("  "));
                        spans.push(palette.dim(truncate_str(&note.tags, 16, Some("…"))));
                    }
                    let row = Line::from(spans);
                    if i == *selected {
                        out.push(palette.selected_line(row, w));
                    } else {
                        out.push(palette.surface_line(row, Surface::Popup, w));
                    }
                }
            }
        }
        out
    }
}

/// Shared single-line text-input handler for overlay search & prompt boxes,
/// giving consistent `Ctrl+Backspace`, `Alt+Backspace`, `Ctrl+W`, `Ctrl+U`,
/// and `Ctrl+H` word/line deletion everywhere.
pub fn edit_line_input(buf: &mut String, key: KeyEvent) -> bool {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    match (ctrl, alt, key.code) {
        (true, false, KeyCode::Backspace)
        | (false, true, KeyCode::Backspace)
        | (true, false, KeyCode::Char('w'))
        | (true, false, KeyCode::Char('h')) => {
            delete_last_word(buf);
            true
        }
        (true, false, KeyCode::Char('u')) => {
            buf.clear();
            true
        }
        (false, false, KeyCode::Backspace) => {
            buf.pop();
            true
        }
        (false, false, KeyCode::Char(c)) => {
            buf.push(c);
            true
        }
        _ => false,
    }
}

pub fn delete_last_word(buf: &mut String) {
    while buf.chars().next_back().is_some_and(char::is_whitespace) {
        buf.pop();
    }
    while buf
        .chars()
        .next_back()
        .is_some_and(|c| !char::is_whitespace(c) && !matches!(c, '/' | '.' | ':' | '-' | '_'))
    {
        buf.pop();
    }
    if buf
        .chars()
        .next_back()
        .is_some_and(|c| matches!(c, '/' | '.' | ':' | '-' | '_'))
    {
        buf.pop();
    }
}

fn style_composer_spans(line: &str, palette: &Palette) -> Vec<Span<'static>> {
    if palette.plain() {
        return vec![Span::raw(line.to_owned())];
    }
    let mut out = Vec::new();
    let mut plain = String::new();
    let mut i = 0;
    while i < line.len() {
        if line[i..].starts_with("[paste #") || line[i..].starts_with("[img #") {
            if let Some(end) = line[i..].find(']') {
                if !plain.is_empty() {
                    out.push(Span::raw(std::mem::take(&mut plain)));
                }
                out.push(palette.chip(&line[i..=i + end]));
                i += end + 1;
                continue;
            }
        }
        if line[i..].starts_with("note://") {
            let end = line[i..]
                .find(char::is_whitespace)
                .unwrap_or(line.len() - i);
            if end > "note://".len() {
                if !plain.is_empty() {
                    out.push(Span::raw(std::mem::take(&mut plain)));
                }
                out.push(palette.chip(&line[i..i + end]));
                i += end;
                continue;
            }
        }
        let ch = line[i..].chars().next().unwrap();
        plain.push(ch);
        i += ch.len_utf8();
    }
    if !plain.is_empty() {
        out.push(Span::raw(plain));
    }
    out
}

fn render_thumb_tile(
    label: &str,
    source: &ImageSource,
    tile_cols: usize,
    thumb_rows: usize,
    palette: &Palette,
    images: &mut ImageStore,
) -> Vec<Line<'static>> {
    let rendered = images.render(source, tile_cols as u16, thumb_rows as u16);
    let dims = match &rendered {
        ImageRender::Ready(img) => Some((img.width_px, img.height_px)),
        _ => images.dimensions(source.key()),
    };

    let mut out: Vec<Line<'static>> = match rendered {
        ImageRender::Ready(img) => {
            let img_rows = img.lines.len().min(thumb_rows);
            let img_cols = usize::from(img.cols).min(tile_cols);
            let top_pad = thumb_rows - img_rows;
            let right_pad = tile_cols - img_cols;
            (0..thumb_rows)
                .map(|r| {
                    if r >= top_pad {
                        let mut spans = img.lines[r - top_pad].spans.clone();
                        if right_pad > 0 {
                            spans.push(Span::raw(" ".repeat(right_pad)));
                        }
                        Line::from(spans)
                    } else {
                        Line::from(Span::raw(" ".repeat(tile_cols)))
                    }
                })
                .collect()
        }
        ImageRender::Pending => tile_placeholder_rows("loading…", tile_cols, thumb_rows, palette),
        ImageRender::Unavailable => {
            tile_placeholder_rows("▣ image", tile_cols, thumb_rows, palette)
        }
    };

    let caption_spans = if let Some((w_px, h_px)) = dims {
        let dim_str = format!(" · {w_px}×{h_px}");
        let dim_w = visible_width(&dim_str);
        if dim_w + 2 <= tile_cols {
            let lbl = truncate_str(label, tile_cols - dim_w, Some("…"));
            let used = visible_width(&lbl) + dim_w;
            let mut spans = vec![palette.accent_soft(lbl), palette.dim(dim_str)];
            if used < tile_cols {
                spans.push(Span::raw(" ".repeat(tile_cols - used)));
            }
            spans
        } else {
            let cut = truncate_str(label, tile_cols, Some("…"));
            let used = visible_width(&cut);
            let mut spans = vec![palette.accent_soft(cut)];
            if used < tile_cols {
                spans.push(Span::raw(" ".repeat(tile_cols - used)));
            }
            spans
        }
    } else {
        let cut = truncate_str(label, tile_cols, Some("…"));
        let used = visible_width(&cut);
        let mut spans = vec![palette.accent_soft(cut)];
        if used < tile_cols {
            spans.push(Span::raw(" ".repeat(tile_cols - used)));
        }
        spans
    };
    out.push(Line::from(caption_spans));
    out
}

fn tile_placeholder_rows(
    text: &str,
    tile_cols: usize,
    thumb_rows: usize,
    palette: &Palette,
) -> Vec<Line<'static>> {
    let mid = thumb_rows / 2;
    let cut = truncate_str(text, tile_cols, Some("…"));
    let tw = visible_width(&cut);
    let right = tile_cols.saturating_sub(tw);
    (0..thumb_rows)
        .map(|r| {
            if r == mid {
                Line::from(vec![palette.dim(cut.clone()), Span::raw(" ".repeat(right))])
            } else {
                Line::from(Span::raw(" ".repeat(tile_cols)))
            }
        })
        .collect()
}

fn split_first_word(s: &str) -> (&str, &str) {
    match s.find(char::is_whitespace) {
        Some(idx) => (&s[..idx], &s[idx..]),
        None => (s, ""),
    }
}

fn parse_paste_index(marker: &str) -> Option<usize> {
    let rest = marker.strip_prefix("[paste #")?;
    let num = rest.split(':').next()?;
    num.trim().parse::<usize>().ok()
}

fn parse_img_index(marker: &str) -> Option<usize> {
    let rest = marker.strip_prefix("[img #")?;
    let num = rest.split(':').next()?;
    num.trim().parse::<usize>().ok()
}

fn looks_like_file_mention(candidate: &str, folder: &Path) -> bool {
    if candidate.starts_with("local://")
        || candidate.starts_with("artifact://")
        || candidate.starts_with("skill://")
        || candidate.starts_with("memory://")
        || candidate.starts_with("note://")
        || candidate.starts_with("~/")
        || candidate.starts_with("../")
        || candidate.starts_with('/')
    {
        return true;
    }
    folder.join(candidate).exists()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axome_protocol::chat::ChatCommandPolicy;

    #[test]
    fn large_paste_folds_into_marker_and_expands_to_paste_part() {
        let mut c = Composer::new();
        let big = (0..25)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        c.insert_paste(&big, 80);
        assert!(c.text().contains("[paste #1: 25 lines]"));

        let parts = c.build_parts(c.text(), Path::new("."));
        assert_eq!(parts, vec![ChatPart::Paste { text: big }]);
    }

    #[test]
    fn parses_mode_command_with_prompt() {
        let mut c = Composer::new();
        c.editor.set_text("/plan build the cli");
        let commands = vec![ChatCommand {
            name: "plan".into(),
            description: "Plan mode".into(),
            policy: ChatCommandPolicy::Alongside,
            origin: None,
            kind: ChatCommandKind::Mode {
                argument_hint: None,
            },
        }];
        let parsed = c.parse_submission(&commands, Path::new(".")).unwrap();
        assert_eq!(
            parsed,
            ParsedSubmission::Mode {
                mode: Some("plan".into()),
                parts: vec![ChatPart::Text {
                    text: "build the cli".into()
                }]
            }
        );
    }

    #[test]
    fn registered_persona_precedes_local_fallback_on_exact_name() {
        let mut c = Composer::new();
        let folder = Path::new(".");
        let commands = [ChatCommand {
            name: "persona".into(),
            description: "Switch the persona; no name selects Default".into(),
            policy: ChatCommandPolicy::WhenIdle,
            origin: None,
            kind: ChatCommandKind::Registered {
                argument_hint: Some("[name]".into()),
            },
        }];

        c.editor.set_text("/persona  default");
        assert_eq!(
            c.parse_submission(&commands, folder),
            Some(ParsedSubmission::SessionCommand {
                name: "persona".into(),
                args: serde_json::json!({ "args": "  default" }),
            })
        );
        assert_eq!(
            c.parse_submission(&[], folder),
            Some(ParsedSubmission::CliCommand {
                command: LocalCommand::Persona,
                arg: "default".into(),
            })
        );

        c.editor.set_text("/PERSONA  default");
        assert_eq!(
            c.parse_submission(&commands, folder),
            Some(ParsedSubmission::CliCommand {
                command: LocalCommand::Persona,
                arg: "default".into(),
            })
        );
    }

    #[test]
    fn local_aliases_resolve_to_canonical_commands() {
        let mut c = Composer::new();
        for (input, command) in [
            ("/EXIT", LocalCommand::Quit),
            ("/CONFIG", LocalCommand::Settings),
            ("/LOGIN", LocalCommand::Providers),
        ] {
            c.editor.set_text(input);
            assert_eq!(
                c.parse_submission(&[], Path::new(".")),
                Some(ParsedSubmission::CliCommand {
                    command,
                    arg: String::new(),
                })
            );
        }
    }

    #[test]
    fn mode_fallback_enters_and_exits_without_prompt_parts() {
        let mut c = Composer::new();
        for (input, mode) in [
            ("/mode", None),
            ("/MODE Off", None),
            ("/mode NONE", None),
            ("/mode  Roadmap ", Some("Roadmap")),
        ] {
            c.editor.set_text(input);
            assert_eq!(
                c.parse_submission(&[], Path::new(".")),
                Some(ParsedSubmission::Mode {
                    mode: mode.map(str::to_owned),
                    parts: Vec::new(),
                })
            );
        }
    }

    #[test]
    fn unknown_slash_submission_preserves_prompt_text() {
        let mut c = Composer::new();
        let input = "  /not-a-command keep this  ";
        c.editor.set_text(input);
        assert_eq!(
            c.parse_submission(&[], Path::new(".")),
            Some(ParsedSubmission::Parts(vec![ChatPart::Text {
                text: input.into(),
            }]))
        );
    }

    #[test]
    fn ctrl_backspace_deletes_last_word_cleanly() {
        let mut s = "hello world/foo".to_owned();
        delete_last_word(&mut s);
        assert_eq!(s, "hello world");
        delete_last_word(&mut s);
        assert_eq!(s, "hello ");
    }

    #[test]
    fn slash_popup_synthesizes_only_missing_select_fallbacks() {
        let cmds = [
            ChatCommand {
                name: "theme".into(),
                description: "Override the theme".into(),
                policy: ChatCommandPolicy::WhenIdle,
                origin: None,
                kind: ChatCommandKind::Registered {
                    argument_hint: Some("<name>".into()),
                },
            },
            ChatCommand {
                name: "plan".into(),
                description: "Plan mode".into(),
                policy: ChatCommandPolicy::Alongside,
                origin: None,
                kind: ChatCommandKind::Mode {
                    argument_hint: None,
                },
            },
        ];
        let items = build_slash_items("", &cmds, true);
        let rows: Vec<_> = items
            .iter()
            .map(|item| {
                (
                    item.name.as_str(),
                    item.kind,
                    item.hint.as_deref(),
                    item.disabled,
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("mode", SlashKind::Mode, Some("<name|off>"), false),
                ("plan", SlashKind::Mode, None, false),
                ("resume", SlashKind::Harness, Some("[session]"), false),
                ("theme", SlashKind::Extension, Some("<name>"), true),
            ]
        );
    }

    #[test]
    fn slash_popup_completes_command_args() {
        let mut c = Composer::new();
        c.editor.set_text("/tier f");
        c.editor.move_to_end();
        let ctx = CompletionContext {
            commands: &[],
            catalog: None,
            roles: &[],
            toolbox: None,
            sessions: &[],
            notes: &[],
            current_model: None,
            running: false,
        };
        c.refresh_popup(&ctx);
        match &c.popup {
            Some(ComposerPopup::CommandArg { items, .. }) => {
                assert!(items.iter().any(|i| i.label == "fast"));
                assert!(items.iter().any(|i| i.label == "flex"));
            }
            other => panic!("expected CommandArg popup, got {other:?}"),
        }

        // Partial arg `/tier f` + Enter accepts & submits immediately.
        assert_eq!(c.popup_enter_action(), PopupEnter::AcceptAndSubmit);

        // Tab accepts `flex` and keeps popup closed so the next Enter fires without Esc.
        assert!(c.accept_popup());
        c.refresh_popup(&ctx);
        assert!(c.popup.is_none());

        // Typing exact `/tier fast` also submits immediately on Enter.
        c.editor.set_text("/tier fast");
        c.editor.move_to_end();
        c.refresh_popup(&ctx);
        assert_eq!(c.popup_enter_action(), PopupEnter::Submit);
    }

    #[test]
    fn parses_shell_escapes_note_mentions_and_image_attachments() {
        use axome_protocol::notes::Note;

        let mut c = Composer::new();
        c.editor.set_text("!git status -sb");
        assert_eq!(
            c.parse_submission(&[], Path::new("/tmp")),
            Some(ParsedSubmission::Shell {
                command: "git status -sb".into(),
                attach: false,
            })
        );
        c.editor.set_text("!!cargo check");
        assert_eq!(
            c.parse_submission(&[], Path::new("/tmp")),
            Some(ParsedSubmission::Shell {
                command: "cargo check".into(),
                attach: true,
            })
        );

        // `#` note popup selects note and emits `ChatPart::File { path: "note://<id>" }`.
        let notes = vec![Note {
            id: "n42".into(),
            title: "Release checklist".into(),
            parts: Vec::new(),
            tags: vec!["release".into()],
            color: None,
            pinned: true,
            archived: false,
            closed_by_axo: false,
            comments: Vec::new(),
            created_at: String::new(),
            updated_at: String::new(),
        }];
        let ctx = CompletionContext {
            commands: &[],
            catalog: None,
            roles: &[],
            toolbox: None,
            sessions: &[],
            notes: &notes,
            current_model: None,
            running: false,
        };
        c.clear();
        c.editor.set_text("check #rel");
        c.editor.move_to_end();
        c.refresh_popup(&ctx);
        assert!(matches!(c.popup, Some(ComposerPopup::NoteMention { .. })));
        assert!(c.accept_popup());
        assert_eq!(c.text(), "check note://n42 ");

        // Inline image attachment expands to `ChatPart::Content`.
        c.insert_image_attachment("clipboard.png".into(), "iVBORw==".into(), 80);
        let parts = c.build_parts(c.text(), Path::new("/tmp"));
        assert!(parts
            .iter()
            .any(|p| matches!(p, ChatPart::File { path } if path == "note://n42")));
        assert!(parts.iter().any(
            |p| matches!(p, ChatPart::Content { name, bytes } if name == "clipboard.png" && bytes == "iVBORw==")
        ));
    }

    #[test]
    fn composer_renders_thumbnail_strip_and_adjusts_cursor_when_images_active() {
        use crate::images::{prepare_image_base64, ImageStore};
        use crate::theme::{Palette, ThemeMode};
        use base64::Engine as _;

        let img = image::RgbaImage::from_pixel(108, 72, image::Rgba([242, 108, 79, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);

        let mut c = Composer::new();
        c.insert_image_attachment("shot.png".into(), b64.clone(), 80);
        let key = hash_key("composer", &b64);

        let palette = Palette::with_mode(ThemeMode::Axome);
        let mut store = ImageStore::for_tests(true, true);
        store.install_prepared(key, prepare_image_base64(&b64));
        store.begin_frame();

        let (_popup, lines, cursor) = c.render(
            80,
            true,
            false,
            None,
            "placeholder",
            Path::new("/tmp"),
            &palette,
            &mut store,
        );
        // Top cap + 3 thumb rows + 1 caption row + 1 spacer row + 1 text row + bottom cap = 8 lines;
        // cursor lands on row 6, with no omp-style box borders.
        assert_eq!(lines.len(), 8);
        assert_eq!(cursor.map(|(r, _)| r), Some(6));
        let joined: String = lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("#1"));
        assert!(joined.contains("108×72"));
        assert!(joined.contains('\u{10EEEE}'));
        assert!(!joined.contains('╭'));

        // Disabling inline images removes the thumbnail strip cleanly.
        store.set_enabled(false);
        let (_popup, lines_off, cursor_off) = c.render(
            80,
            true,
            false,
            None,
            "placeholder",
            Path::new("/tmp"),
            &palette,
            &mut store,
        );
        assert_eq!(lines_off.len(), 3);
        assert_eq!(cursor_off.map(|(r, _)| r), Some(1));
    }

    #[test]
    fn builtin_commands_parse_args_from_json_schema_and_hide_entry_commands() {
        let commands = vec![
            ChatCommand {
                name: "shake".into(),
                description: "Trim older context".into(),
                policy: ChatCommandPolicy::WhenIdle,
                origin: None,
                kind: ChatCommandKind::Builtin {
                    parameters: serde_json::json!({
                        "type": "object",
                        "properties": {
                            "mode": { "type": "string", "enum": ["elide", "images"] }
                        },
                        "required": ["mode"]
                    }),
                },
            },
            ChatCommand {
                name: "compact".into(),
                description: "Summarize earlier turns".into(),
                policy: ChatCommandPolicy::WhenIdle,
                origin: None,
                kind: ChatCommandKind::Builtin {
                    parameters: serde_json::json!({
                        "type": "object",
                        "properties": {
                            "instructions": { "type": "string" }
                        }
                    }),
                },
            },
            ChatCommand {
                name: "note".into(),
                description: "Typed multi-arg builtin".into(),
                policy: ChatCommandPolicy::Alongside,
                origin: None,
                kind: ChatCommandKind::Builtin {
                    parameters: serde_json::json!({
                        "type": "object",
                        "properties": {
                            "level": { "type": "integer" },
                            "pinned": { "type": "boolean" },
                            "text": { "type": "string" }
                        }
                    }),
                },
            },
            ChatCommand {
                name: "navigate".into(),
                description: "Internal entry jump".into(),
                policy: ChatCommandPolicy::WhenIdle,
                origin: None,
                kind: ChatCommandKind::Builtin {
                    parameters: serde_json::json!({
                        "type": "object",
                        "properties": {
                            "entry": { "type": "string", "format": "entry" }
                        }
                    }),
                },
            },
        ];

        let mut c = Composer::new();
        let folder = Path::new(".");

        c.editor.set_text("/shake elide");
        assert_eq!(
            c.parse_submission(&commands, folder),
            Some(ParsedSubmission::SessionCommand {
                name: "shake".into(),
                args: serde_json::json!({ "mode": "elide" }),
            })
        );

        // Trailing free-text string consumes the rest of the line.
        c.editor.set_text("/compact keep the API notes and diffs");
        assert_eq!(
            c.parse_submission(&commands, folder),
            Some(ParsedSubmission::SessionCommand {
                name: "compact".into(),
                args: serde_json::json!({ "instructions": "keep the API notes and diffs" }),
            })
        );

        // Multi-argument typed coercion (integer + boolean + trailing free-text).
        c.editor.set_text("/note 2 true remember to check ghostty");
        assert_eq!(
            c.parse_submission(&commands, folder),
            Some(ParsedSubmission::SessionCommand {
                name: "note".into(),
                args: serde_json::json!({
                    "level": 2,
                    "pinned": true,
                    "text": "remember to check ghostty"
                }),
            })
        );

        // Slash popup hides `format: "entry"` commands and completes the active
        // positional slot on multi-arg built-ins without clobbering earlier args.
        let ctx = CompletionContext {
            commands: &commands,
            catalog: None,
            roles: &[],
            toolbox: None,
            sessions: &[],
            notes: &[],
            current_model: None,
            running: false,
        };
        c.editor.set_text("/nav");
        c.editor.move_to_end();
        c.refresh_popup(&ctx);
        assert!(c.popup.is_none());

        c.editor.set_text("/note 2 tr");
        c.editor.move_to_end();
        c.refresh_popup(&ctx);
        assert!(c.accept_popup());
        assert_eq!(c.text(), "/note 2 true");
    }
}
