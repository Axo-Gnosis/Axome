//! Grapheme-safe multi-line text editor with visual-line wrapping projection,
//! word navigation, kill/delete operations, and undo/redo history.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const MAX_UNDO: usize = 200;

/// Editing and cursor-movement actions dispatched by the interactive composer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextEditAction {
    Char(char),
    Newline,
    Paste(String),
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    WordLeft,
    WordRight,
    Backspace,
    Delete,
    DeleteWordBackward,
    DeleteWordForward,
    DeleteToLineStart,
    DeleteToLineEnd,
    Undo,
    Redo,
}

/// Cursor coordinates within a wrapped [`TextProjection`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProjectedCursor {
    row: usize,
    column: usize,
    offset: usize,
}

impl ProjectedCursor {
    pub fn row(self) -> usize {
        self.row
    }

    pub fn column(self) -> usize {
        self.column
    }

    pub fn offset(self) -> usize {
        self.offset
    }
}

/// Visual-line wrapping layout of a [`TextEditor`] at a specific cell width.
#[derive(Debug, Clone)]
pub struct TextProjection {
    lines: Vec<Range<usize>>,
    cursor: ProjectedCursor,
}

impl TextProjection {
    pub fn lines(&self) -> &[Range<usize>] {
        &self.lines
    }

    pub fn line<'a>(&self, text: &'a str, row: usize) -> Option<&'a str> {
        let range = self.lines.get(row)?;
        text.get(range.clone())
    }

    pub fn cursor(&self) -> ProjectedCursor {
        self.cursor
    }
}

/// Multi-line text buffer backing [`crate::composer::Composer`].
#[derive(Debug, Clone, Default)]
pub struct TextEditor {
    text: String,
    cursor: usize,
    revision: u64,
    undo_stack: Vec<(String, usize)>,
    redo_stack: Vec<(String, usize)>,
    preferred_col: Option<usize>,
}

impl TextEditor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn text_revision(&self) -> u64 {
        self.revision
    }

    pub fn clear(&mut self) {
        if !self.text.is_empty() {
            self.push_undo();
            self.text.clear();
            self.revision = self.revision.wrapping_add(1);
        }
        self.cursor = 0;
        self.preferred_col = None;
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        let next = text.into();
        if next != self.text {
            self.push_undo();
            self.text = next;
            self.revision = self.revision.wrapping_add(1);
        }
        self.cursor = self.cursor.min(self.text.len());
        self.cursor = snap_to_grapheme(&self.text, self.cursor);
        self.preferred_col = None;
    }

    pub fn set_cursor(&mut self, offset: usize) {
        self.cursor = snap_to_grapheme(&self.text, offset.min(self.text.len()));
        self.preferred_col = None;
    }

    pub fn move_to_end(&mut self) {
        self.cursor = self.text.len();
        self.preferred_col = None;
    }

    pub fn replace_range(&mut self, range: Range<usize>, replacement: &str) {
        let start = snap_to_char_boundary(&self.text, range.start.min(self.text.len()));
        let end = snap_to_char_boundary(&self.text, range.end.min(self.text.len())).max(start);
        self.push_undo();
        self.text.replace_range(start..end, replacement);
        self.cursor = start + replacement.len();
        self.revision = self.revision.wrapping_add(1);
        self.preferred_col = None;
    }

    pub fn normalize_paste(raw: &str) -> String {
        raw.replace("\r\n", "\n").replace('\r', "\n")
    }

    pub fn apply(&mut self, action: TextEditAction, wrap_width: usize) {
        let wrap = wrap_width.max(1);
        match action {
            TextEditAction::Char(ch) => {
                self.push_undo();
                self.text.insert(self.cursor, ch);
                self.cursor += ch.len_utf8();
                self.revision = self.revision.wrapping_add(1);
                self.preferred_col = None;
            }
            TextEditAction::Newline => {
                self.push_undo();
                self.text.insert(self.cursor, '\n');
                self.cursor += 1;
                self.revision = self.revision.wrapping_add(1);
                self.preferred_col = None;
            }
            TextEditAction::Paste(raw) => {
                let normalized = Self::normalize_paste(&raw);
                if normalized.is_empty() {
                    return;
                }
                self.push_undo();
                self.text.insert_str(self.cursor, &normalized);
                self.cursor += normalized.len();
                self.revision = self.revision.wrapping_add(1);
                self.preferred_col = None;
            }
            TextEditAction::Left => {
                self.cursor = prev_grapheme(&self.text, self.cursor);
                self.preferred_col = None;
            }
            TextEditAction::Right => {
                self.cursor = next_grapheme(&self.text, self.cursor);
                self.preferred_col = None;
            }
            TextEditAction::Up => {
                self.move_vertical(-1, wrap);
            }
            TextEditAction::Down => {
                self.move_vertical(1, wrap);
            }
            TextEditAction::Home => {
                let proj = self.projection(wrap);
                let row = proj.cursor().row();
                if let Some(range) = proj.lines.get(row) {
                    self.cursor = range.start;
                }
                self.preferred_col = None;
            }
            TextEditAction::End => {
                let proj = self.projection(wrap);
                let row = proj.cursor().row();
                if let Some(range) = proj.lines.get(row) {
                    self.cursor = range.end;
                }
                self.preferred_col = None;
            }
            TextEditAction::WordLeft => {
                self.cursor = prev_word_boundary(&self.text, self.cursor);
                self.preferred_col = None;
            }
            TextEditAction::WordRight => {
                self.cursor = next_word_boundary(&self.text, self.cursor);
                self.preferred_col = None;
            }
            TextEditAction::Backspace => {
                if self.cursor > 0 {
                    let prev = prev_grapheme(&self.text, self.cursor);
                    self.delete_range(prev..self.cursor);
                }
            }
            TextEditAction::Delete => {
                if self.cursor < self.text.len() {
                    let next = next_grapheme(&self.text, self.cursor);
                    self.delete_range(self.cursor..next);
                }
            }
            TextEditAction::DeleteWordBackward => {
                if self.cursor > 0 {
                    let prev = prev_word_boundary(&self.text, self.cursor);
                    self.delete_range(prev..self.cursor);
                }
            }
            TextEditAction::DeleteWordForward => {
                if self.cursor < self.text.len() {
                    let next = next_word_boundary(&self.text, self.cursor);
                    self.delete_range(self.cursor..next);
                }
            }
            TextEditAction::DeleteToLineStart => {
                let start = self.text[..self.cursor]
                    .rfind('\n')
                    .map(|i| i + 1)
                    .unwrap_or(0);
                if start < self.cursor {
                    self.delete_range(start..self.cursor);
                }
            }
            TextEditAction::DeleteToLineEnd => {
                let end = self.text[self.cursor..]
                    .find('\n')
                    .map(|rel| self.cursor + rel)
                    .unwrap_or(self.text.len());
                if self.cursor < end {
                    self.delete_range(self.cursor..end);
                }
            }
            TextEditAction::Undo => {
                if let Some((prev_text, prev_cursor)) = self.undo_stack.pop() {
                    self.redo_stack.push((self.text.clone(), self.cursor));
                    self.text = prev_text;
                    self.cursor = prev_cursor.min(self.text.len());
                    self.revision = self.revision.wrapping_add(1);
                    self.preferred_col = None;
                }
            }
            TextEditAction::Redo => {
                if let Some((next_text, next_cursor)) = self.redo_stack.pop() {
                    self.undo_stack.push((self.text.clone(), self.cursor));
                    self.text = next_text;
                    self.cursor = next_cursor.min(self.text.len());
                    self.revision = self.revision.wrapping_add(1);
                    self.preferred_col = None;
                }
            }
        }
    }

    pub fn projection(&self, wrap_width: usize) -> TextProjection {
        let wrap = wrap_width.max(1);
        let mut lines: Vec<Range<usize>> = Vec::new();

        // Split into logical lines on '\n' while keeping exact byte ranges.
        let mut line_start = 0usize;
        let bytes = self.text.as_bytes();
        loop {
            let line_end = self.text[line_start..]
                .find('\n')
                .map(|rel| line_start + rel)
                .unwrap_or(self.text.len());

            let seg = &self.text[line_start..line_end];
            if seg.is_empty() {
                lines.push(line_start..line_start);
            } else {
                let mut row_start = line_start;
                let mut row_w = 0usize;
                for (rel_idx, g) in seg.grapheme_indices(true) {
                    let abs_idx = line_start + rel_idx;
                    let gw = display_grapheme_width(g);
                    if row_w > 0 && row_w + gw > wrap {
                        lines.push(row_start..abs_idx);
                        row_start = abs_idx;
                        row_w = gw;
                    } else {
                        row_w += gw;
                    }
                }
                lines.push(row_start..line_end);
            }

            if line_end < bytes.len() && bytes[line_end] == b'\n' {
                line_start = line_end + 1;
            } else {
                break;
            }
        }

        if lines.is_empty() {
            lines.push(0..0);
        }

        // Locate cursor row & display column.
        let cursor = self.cursor.min(self.text.len());
        let mut cur_row = lines.len() - 1;
        for (idx, range) in lines.iter().enumerate() {
            let is_last = idx + 1 == lines.len();
            let next_starts_at_end = lines
                .get(idx + 1)
                .is_some_and(|next| next.start == range.end && range.end < self.text.len());
            if cursor >= range.start
                && (cursor < range.end || (cursor == range.end && (is_last || !next_starts_at_end)))
            {
                cur_row = idx;
                break;
            }
        }

        let range = &lines[cur_row];
        let prefix = &self.text[range.start..cursor.clamp(range.start, range.end)];
        let cur_col = display_str_width(prefix);

        TextProjection {
            lines,
            cursor: ProjectedCursor {
                row: cur_row,
                column: cur_col,
                offset: cursor,
            },
        }
    }

    fn move_vertical(&mut self, delta: isize, wrap: usize) {
        let proj = self.projection(wrap);
        let cur = proj.cursor();
        let target_col = self.preferred_col.unwrap_or(cur.column());
        self.preferred_col = Some(target_col);

        let target_row = if delta < 0 {
            if cur.row() == 0 {
                return;
            }
            cur.row() - 1
        } else {
            if cur.row() + 1 >= proj.lines.len() {
                return;
            }
            cur.row() + 1
        };

        let range = &proj.lines[target_row];
        let seg = &self.text[range.clone()];
        let mut acc_w = 0usize;
        let mut best_offset = range.start;
        for (rel_idx, g) in seg.grapheme_indices(true) {
            let gw = display_grapheme_width(g);
            if acc_w + gw > target_col {
                break;
            }
            acc_w += gw;
            best_offset = range.start + rel_idx + g.len();
        }
        self.cursor = best_offset;
    }

    fn delete_range(&mut self, range: Range<usize>) {
        if range.start >= range.end {
            return;
        }
        self.push_undo();
        self.text.drain(range.clone());
        self.cursor = range.start;
        self.revision = self.revision.wrapping_add(1);
        self.preferred_col = None;
    }

    fn push_undo(&mut self) {
        self.undo_stack.push((self.text.clone(), self.cursor));
        if self.undo_stack.len() > MAX_UNDO {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }
}

fn display_grapheme_width(g: &str) -> usize {
    if g == "\t" {
        4
    } else {
        UnicodeWidthStr::width(g)
    }
}

fn display_str_width(s: &str) -> usize {
    s.graphemes(true).map(display_grapheme_width).sum()
}

fn snap_to_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn snap_to_grapheme(s: &str, offset: usize) -> usize {
    let target = snap_to_char_boundary(s, offset);
    let mut last = 0usize;
    for (idx, _) in s.grapheme_indices(true) {
        if idx == target {
            return idx;
        }
        if idx > target {
            return last;
        }
        last = idx;
    }
    if target >= s.len() {
        s.len()
    } else {
        last
    }
}

fn prev_grapheme(s: &str, cursor: usize) -> usize {
    let prefix = &s[..cursor.min(s.len())];
    prefix
        .grapheme_indices(true)
        .next_back()
        .map(|(i, _)| i)
        .unwrap_or(0)
}

fn next_grapheme(s: &str, cursor: usize) -> usize {
    let cur = cursor.min(s.len());
    let suffix = &s[cur..];
    suffix
        .graphemes(true)
        .next()
        .map(|g| cur + g.len())
        .unwrap_or(s.len())
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn prev_word_boundary(s: &str, cursor: usize) -> usize {
    let prefix = &s[..cursor.min(s.len())];
    let mut chars: Vec<(usize, char)> = prefix.char_indices().collect();
    while let Some(&(_, c)) = chars.last() {
        if c.is_whitespace() {
            chars.pop();
        } else {
            break;
        }
    }
    let Some(&(_, last_ch)) = chars.last() else {
        return 0;
    };
    let target_word = is_word_char(last_ch);
    while let Some(&(idx, c)) = chars.last() {
        if c.is_whitespace() || is_word_char(c) != target_word {
            return idx + c.len_utf8();
        }
        chars.pop();
    }
    0
}

fn next_word_boundary(s: &str, cursor: usize) -> usize {
    let cur = cursor.min(s.len());
    let suffix = &s[cur..];
    let mut iter = suffix.char_indices().peekable();
    while let Some(&(_, c)) = iter.peek() {
        if c.is_whitespace() {
            iter.next();
        } else {
            break;
        }
    }
    let Some(&(_, first_ch)) = iter.peek() else {
        return s.len();
    };
    let target_word = is_word_char(first_ch);
    while let Some(&(rel, c)) = iter.peek() {
        if c.is_whitespace() || is_word_char(c) != target_word {
            return cur + rel;
        }
        iter.next();
    }
    s.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_deletion_and_undo_redo() {
        let mut ed = TextEditor::new();
        ed.set_text("hello world foo");
        ed.move_to_end();
        ed.apply(TextEditAction::DeleteWordBackward, 80);
        assert_eq!(ed.text(), "hello world ");
        ed.apply(TextEditAction::DeleteWordBackward, 80);
        assert_eq!(ed.text(), "hello ");
        ed.apply(TextEditAction::Undo, 80);
        assert_eq!(ed.text(), "hello world ");
        ed.apply(TextEditAction::Redo, 80);
        assert_eq!(ed.text(), "hello ");
    }

    #[test]
    fn visual_wrapping_and_vertical_motion() {
        let mut ed = TextEditor::new();
        ed.set_text("abcdefghij");
        ed.move_to_end();
        let proj = ed.projection(4);
        assert_eq!(proj.lines().len(), 3);
        assert_eq!(proj.line(ed.text(), 0), Some("abcd"));
        assert_eq!(proj.line(ed.text(), 1), Some("efgh"));
        assert_eq!(proj.line(ed.text(), 2), Some("ij"));
        assert_eq!(proj.cursor().row(), 2);
        assert_eq!(proj.cursor().column(), 2);

        ed.apply(TextEditAction::Up, 4);
        let proj = ed.projection(4);
        assert_eq!(proj.cursor().row(), 1);
        assert_eq!(proj.cursor().column(), 2);
    }

    #[test]
    fn replace_range_updates_cursor_and_revision() {
        let mut ed = TextEditor::new();
        ed.set_text("/mo");
        ed.move_to_end();
        let r0 = ed.text_revision();
        ed.replace_range(0..3, "/models ");
        assert_eq!(ed.text(), "/models ");
        assert_eq!(ed.cursor(), 8);
        assert_ne!(ed.text_revision(), r0);
    }
}
