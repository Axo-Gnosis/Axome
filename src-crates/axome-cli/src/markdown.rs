//! Focused Markdown + `syntect` syntax-highlighted renderer emitting native
//! Ratatui [`Line`]s directly (transparent background, matching Axome's Shiki
//! tokens in `ThemeMode::Axome` and strict ANSI-16 in `ThemeMode::Terminal`).

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use syntect::parsing::{ParseState, ScopeStack, SyntaxSet};

use crate::theme::{truncate_str, visible_width, wrap_line, Palette};

const MAX_MERMAID_SOURCE_BYTES: usize = 16 * 1024;
const MAX_MERMAID_ART_ROWS: usize = 200;
const MERMAID_CACHE_CAP: usize = 32;

type MermaidCacheKey = (bool, String);
type MermaidCacheEntry = (MermaidCacheKey, Option<(usize, Vec<String>)>);

fn mermaid_cache() -> &'static Mutex<VecDeque<MermaidCacheEntry>> {
    static CACHE: OnceLock<Mutex<VecDeque<MermaidCacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(VecDeque::with_capacity(MERMAID_CACHE_CAP)))
}

fn render_mermaid_cached(source: &str, unicode: bool) -> Option<(usize, Vec<String>)> {
    if source.len() > MAX_MERMAID_SOURCE_BYTES || source.trim().is_empty() {
        return None;
    }
    let key = (unicode, source.to_owned());
    if let Ok(cache) = mermaid_cache().lock() {
        if let Some((_, val)) = cache.iter().find(|(k, _)| *k == key) {
            return val.clone();
        }
    }

    let format = if unicode {
        mmdflux::OutputFormat::Text
    } else {
        mmdflux::OutputFormat::Ascii
    };
    let rendered = mmdflux::render_diagram(source, format, &mmdflux::RenderConfig::default())
        .ok()
        .and_then(|raw| {
            let lines: Vec<String> = raw.lines().map(|l| l.trim_end().to_owned()).collect();
            if lines.is_empty() || lines.len() > MAX_MERMAID_ART_ROWS {
                return None;
            }
            let max_w = lines.iter().map(|l| visible_width(l)).max().unwrap_or(0);
            if max_w == 0 {
                None
            } else {
                Some((max_w, lines))
            }
        });

    if let Ok(mut cache) = mermaid_cache().lock() {
        if cache.len() >= MERMAID_CACHE_CAP {
            cache.pop_front();
        }
        cache.push_back((key, rendered.clone()));
    }
    rendered
}

fn syntax_set() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(SyntaxSet::load_defaults_newlines)
}

#[derive(Clone, Copy)]
struct MdStyles {
    heading: Style,
    link: Style,
    inline_code: Style,
    quote_border: Style,
    border: Style,
    muted: Style,
    accent: Style,
    comment: Style,
    keyword: Style,
    function: Style,
    string: Style,
    number: Style,
    ty: Style,
    operator: Style,
    punctuation: Style,
    unicode: bool,
}

impl MdStyles {
    fn from_palette(p: Palette) -> Self {
        if p.plain() {
            let s = Style::default();
            return Self {
                heading: s,
                link: s,
                inline_code: s,
                quote_border: s,
                border: s,
                muted: s,
                accent: s,
                comment: s,
                keyword: s,
                function: s,
                string: s,
                number: s,
                ty: s,
                operator: s,
                punctuation: s,
                unicode: p.caps.unicode,
            };
        }
        if p.use_axome_rgb() {
            // Desktop Axome Shiki + Markdown tokens from `src/app.css` (transparent bg).
            Self {
                heading: Style::default()
                    .fg(Color::Rgb(255, 181, 159))
                    .add_modifier(Modifier::BOLD),
                link: Style::default()
                    .fg(Color::Rgb(158, 255, 239))
                    .add_modifier(Modifier::UNDERLINED),
                inline_code: Style::default().fg(Color::Rgb(255, 174, 87)),
                quote_border: Style::default().fg(Color::Rgb(242, 157, 132)),
                border: Style::default().fg(Color::Rgb(74, 64, 58)),
                muted: Style::default().fg(Color::Rgb(110, 104, 100)),
                accent: Style::default().fg(Color::Rgb(255, 181, 159)),
                comment: Style::default()
                    .fg(Color::Rgb(110, 104, 100))
                    .add_modifier(Modifier::ITALIC),
                keyword: Style::default().fg(Color::Rgb(214, 172, 255)),
                function: Style::default().fg(Color::Rgb(127, 186, 255)),
                string: Style::default().fg(Color::Rgb(152, 255, 127)),
                number: Style::default().fg(Color::Rgb(255, 174, 87)),
                ty: Style::default().fg(Color::Rgb(127, 219, 202)),
                operator: Style::default().fg(Color::Rgb(242, 157, 132)),
                punctuation: Style::default().fg(Color::Rgb(165, 156, 153)),
                unicode: p.caps.unicode,
            }
        } else {
            Self {
                heading: Style::default()
                    .fg(Color::Blue)
                    .add_modifier(Modifier::BOLD),
                link: Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::UNDERLINED),
                inline_code: Style::default().fg(Color::Yellow),
                quote_border: Style::default().fg(Color::Cyan),
                border: Style::default().fg(Color::DarkGray),
                muted: Style::default().fg(Color::DarkGray),
                accent: Style::default().fg(Color::Cyan),
                comment: Style::default()
                    .fg(Color::DarkGray)
                    .add_modifier(Modifier::ITALIC),
                keyword: Style::default().fg(Color::Magenta),
                function: Style::default().fg(Color::Blue),
                string: Style::default().fg(Color::Green),
                number: Style::default().fg(Color::Yellow),
                ty: Style::default().fg(Color::Cyan),
                operator: Style::default().fg(Color::Red),
                punctuation: Style::default().fg(Color::Gray),
                unicode: p.caps.unicode,
            }
        }
    }

    fn style_for_scopes(&self, scopes: &ScopeStack) -> Style {
        let joined = scopes.to_string();
        if joined.contains("comment") {
            self.comment
        } else if joined.contains("string") {
            self.string
        } else if joined.contains("constant.numeric") || joined.contains("constant.language") {
            self.number
        } else if joined.contains("keyword") || joined.contains("storage") {
            self.keyword
        } else if joined.contains("entity.name.function") || joined.contains("support.function") {
            self.function
        } else if joined.contains("entity.name.type")
            || joined.contains("entity.name.struct")
            || joined.contains("entity.name.enum")
            || joined.contains("support.type")
            || joined.contains("storage.type")
        {
            self.ty
        } else if joined.contains("operator") {
            self.operator
        } else if joined.contains("punctuation") {
            self.punctuation
        } else {
            Style::default()
        }
    }
}

/// Markdown + syntax-highlighting renderer backed by `pulldown-cmark` and `syntect`.
/// One rendered fenced code block (or Mermaid diagram) inside a Markdown document,
/// with its header line index in `RenderedMarkdown::lines` and raw source text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeBlockSpan {
    pub header_line: usize,
    pub lang: String,
    pub code: String,
}

/// Rendered Markdown lines plus copyable fenced code-block metadata.
struct RenderedMarkdown {
    pub lines: Vec<Line<'static>>,
    pub code_blocks: Vec<CodeBlockSpan>,
}

#[derive(Clone, Copy)]
pub struct MarkdownRenderer {
    styles: MdStyles,
}

impl MarkdownRenderer {
    pub fn new(palette: Palette) -> Self {
        Self {
            styles: MdStyles::from_palette(palette),
        }
    }

    #[cfg(test)]
    pub fn plain() -> Self {
        Self::new(Palette {
            caps: crate::theme::TerminalCaps {
                plain: true,
                unicode: true,
                color_depth: crate::theme::ColorDepth::None,
            },
            mode: crate::theme::ThemeMode::Terminal,
            folder_tone: None,
        })
    }

    #[cfg(test)]
    pub fn render(&self, markdown: &str, width: usize) -> Vec<Line<'static>> {
        self.render_with_blocks(markdown, width).lines
    }

    /// Renders `markdown` into `width` cells shifted right by `indent` (the body
    /// never narrower than 16 cells) and appends the rows to `out`. Returns the
    /// fenced code blocks with `header_line` relative to the first appended row.
    pub fn append(
        &self,
        markdown: &str,
        width: usize,
        indent: usize,
        out: &mut Vec<Line<'static>>,
    ) -> Vec<CodeBlockSpan> {
        let rendered = self.render_with_blocks(markdown, width.saturating_sub(indent).max(16));
        let pad = " ".repeat(indent);
        out.extend(rendered.lines.into_iter().map(|mut line| {
            if indent > 0 && !line.spans.is_empty() {
                line.spans.insert(0, Span::raw(pad.clone()));
            }
            line
        }));
        rendered.code_blocks
    }

    fn render_with_blocks(&self, markdown: &str, width: usize) -> RenderedMarkdown {
        let w = width.max(12);
        let mut opts = Options::empty();
        opts.insert(Options::ENABLE_TABLES);
        opts.insert(Options::ENABLE_STRIKETHROUGH);
        opts.insert(Options::ENABLE_TASKLISTS);

        let parser = Parser::new_ext(markdown, opts);
        let mut ctx = RenderCtx::new(self.styles, w);
        for event in parser {
            ctx.handle(event);
        }
        ctx.finish()
    }
}

enum ListKind {
    Unordered,
    Ordered(u64),
}

struct TableState {
    alignments: Vec<Alignment>,
    rows: Vec<Vec<String>>,
    current_row: Vec<String>,
    current_cell: String,
    in_cell: bool,
}

struct RenderCtx {
    styles: MdStyles,
    width: usize,
    out: Vec<Line<'static>>,
    code_blocks: Vec<CodeBlockSpan>,
    cur_spans: Vec<Span<'static>>,
    style_stack: Vec<Style>,
    quote_depth: usize,
    lists: Vec<ListKind>,
    pending_bullet: Option<String>,
    in_code_block: bool,
    code_lang: String,
    code_buf: String,
    in_heading: Option<HeadingLevel>,
    link_url: Option<String>,
    table: Option<TableState>,
}

impl RenderCtx {
    fn new(styles: MdStyles, width: usize) -> Self {
        Self {
            styles,
            width,
            out: Vec::new(),
            code_blocks: Vec::new(),
            cur_spans: Vec::new(),
            style_stack: Vec::new(),
            quote_depth: 0,
            lists: Vec::new(),
            pending_bullet: None,
            in_code_block: false,
            code_lang: String::new(),
            code_buf: String::new(),
            in_heading: None,
            link_url: None,
            table: None,
        }
    }

    fn current_style(&self) -> Style {
        let mut s = Style::default();
        for layer in &self.style_stack {
            s = s.patch(*layer);
        }
        s
    }

    fn handle(&mut self, event: Event<'_>) {
        if let Some(table) = self.table.as_mut() {
            match event {
                Event::Start(Tag::TableHead | Tag::TableRow) => {
                    table.current_row.clear();
                }
                Event::End(TagEnd::TableHead | TagEnd::TableRow) => {
                    let row = std::mem::take(&mut table.current_row);
                    if !row.is_empty() {
                        table.rows.push(row);
                    }
                }
                Event::Start(Tag::TableCell) => {
                    table.current_cell.clear();
                    table.in_cell = true;
                }
                Event::End(TagEnd::TableCell) => {
                    table.in_cell = false;
                    let cell = std::mem::take(&mut table.current_cell);
                    table.current_row.push(cell.trim().to_owned());
                }
                Event::Text(t) | Event::Code(t) if table.in_cell => {
                    table.current_cell.push_str(&t);
                }
                Event::SoftBreak | Event::HardBreak if table.in_cell => {
                    table.current_cell.push(' ');
                }
                Event::End(TagEnd::Table) => {
                    let table = self.table.take().unwrap();
                    self.render_table(table);
                }
                _ => {}
            }
            return;
        }

        if self.in_code_block {
            match event {
                Event::Text(t) => self.code_buf.push_str(&t),
                Event::End(TagEnd::CodeBlock) => {
                    self.in_code_block = false;
                    let lang = std::mem::take(&mut self.code_lang);
                    let code = std::mem::take(&mut self.code_buf);
                    self.render_code_block(&lang, &code);
                }
                _ => {}
            }
            return;
        }

        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {}
                Tag::Heading { level, .. } => {
                    self.push_blank();
                    self.in_heading = Some(level);
                    self.style_stack.push(self.styles.heading);
                }
                Tag::BlockQuote(_) => {
                    self.flush_paragraph();
                    self.quote_depth += 1;
                }
                Tag::CodeBlock(kind) => {
                    self.flush_paragraph();
                    self.in_code_block = true;
                    self.code_lang = match kind {
                        CodeBlockKind::Fenced(info) => {
                            info.split_whitespace().next().unwrap_or("").to_owned()
                        }
                        CodeBlockKind::Indented => String::new(),
                    };
                    self.code_buf.clear();
                }
                Tag::List(start) => {
                    self.flush_paragraph();
                    let kind = match start {
                        Some(n) => ListKind::Ordered(n),
                        None => ListKind::Unordered,
                    };
                    self.lists.push(kind);
                }
                Tag::Item => {
                    self.flush_paragraph();
                    let marker = match self.lists.last_mut() {
                        Some(ListKind::Ordered(n)) => {
                            let cur = *n;
                            *n += 1;
                            format!("{cur}. ")
                        }
                        _ => {
                            if self.styles.unicode {
                                "• ".to_owned()
                            } else {
                                "- ".to_owned()
                            }
                        }
                    };
                    self.pending_bullet = Some(marker);
                }
                Tag::Emphasis => {
                    self.style_stack
                        .push(Style::default().add_modifier(Modifier::ITALIC));
                }
                Tag::Strong => {
                    self.style_stack
                        .push(Style::default().add_modifier(Modifier::BOLD));
                }
                Tag::Strikethrough => {
                    self.style_stack
                        .push(Style::default().add_modifier(Modifier::CROSSED_OUT));
                }
                Tag::Link { dest_url, .. } => {
                    self.link_url = Some(dest_url.to_string());
                    self.style_stack.push(self.styles.link);
                }
                Tag::Table(alignments) => {
                    self.flush_paragraph();
                    self.push_blank();
                    self.table = Some(TableState {
                        alignments,
                        rows: Vec::new(),
                        current_row: Vec::new(),
                        current_cell: String::new(),
                        in_cell: false,
                    });
                }
                _ => {}
            },
            Event::End(end) => match end {
                TagEnd::Paragraph => {
                    self.flush_paragraph();
                    if self.lists.is_empty() && self.quote_depth == 0 {
                        self.push_blank();
                    }
                }
                TagEnd::Heading(_) => {
                    self.style_stack.pop();
                    self.flush_heading();
                    self.in_heading = None;
                    self.push_blank();
                }
                TagEnd::BlockQuote(_) => {
                    self.flush_paragraph();
                    self.quote_depth = self.quote_depth.saturating_sub(1);
                    if self.quote_depth == 0 {
                        self.push_blank();
                    }
                }
                TagEnd::List(_) => {
                    self.flush_paragraph();
                    self.lists.pop();
                    if self.lists.is_empty() {
                        self.push_blank();
                    }
                }
                TagEnd::Item => {
                    self.flush_paragraph();
                }
                TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                    self.style_stack.pop();
                }
                TagEnd::Link => {
                    self.style_stack.pop();
                    if let Some(url) = self.link_url.take() {
                        let shown = self
                            .cur_spans
                            .last()
                            .map(|s| s.content.as_ref())
                            .unwrap_or("");
                        if !url.is_empty() && shown != url {
                            self.cur_spans
                                .push(Span::styled(format!(" ({url})"), self.styles.muted));
                        }
                    }
                }
                _ => {}
            },
            Event::Text(text) => {
                let style = self.current_style();
                self.cur_spans.push(Span::styled(text.to_string(), style));
            }
            Event::Code(code) => {
                self.cur_spans
                    .push(Span::styled(code.to_string(), self.styles.inline_code));
            }
            Event::SoftBreak => {
                self.cur_spans.push(Span::raw(" "));
            }
            Event::HardBreak => {
                self.flush_paragraph();
            }
            Event::Rule => {
                self.flush_paragraph();
                let ch = if self.styles.unicode { "─" } else { "-" };
                self.push_row(Line::from(Span::styled(
                    ch.repeat(self.width),
                    self.styles.border,
                )));
                self.push_blank();
            }
            Event::TaskListMarker(checked) => {
                let mark = match (self.styles.unicode, checked) {
                    (true, true) => "☑ ",
                    (true, false) => "☐ ",
                    (false, true) => "[x] ",
                    (false, false) => "[ ] ",
                };
                self.cur_spans.push(Span::styled(mark, self.styles.accent));
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                self.cur_spans
                    .push(Span::styled(html.to_string(), self.styles.muted));
            }
            _ => {}
        }
    }

    /// The single emission point. Structurally empty rows (no spans; styled
    /// whitespace and framed rows are content) only separate blocks, so leading
    /// and repeated ones are dropped here and `finish` trims the trailing one:
    /// recorded header offsets are final.
    fn push_row(&mut self, line: Line<'static>) {
        if line.spans.is_empty() && self.out.last().is_none_or(|l| l.spans.is_empty()) {
            return;
        }
        self.out.push(line);
    }

    fn push_blank(&mut self) {
        self.push_row(Line::default());
    }

    fn prefix_spans(&mut self, first_line: bool) -> (Vec<Span<'static>>, usize) {
        let mut spans = Vec::new();
        let mut w = 0usize;
        let qbar = if self.styles.unicode { "│ " } else { "| " };
        for _ in 0..self.quote_depth {
            spans.push(Span::styled(qbar, self.styles.quote_border));
            w += 2;
        }
        let list_indent = self.lists.len().saturating_sub(1) * 2;
        if list_indent > 0 {
            spans.push(Span::raw(" ".repeat(list_indent)));
            w += list_indent;
        }
        if first_line {
            if let Some(bullet) = self.pending_bullet.take() {
                w += visible_width(&bullet);
                spans.push(Span::styled(bullet, self.styles.accent));
            } else if !self.lists.is_empty() {
                spans.push(Span::raw("  "));
                w += 2;
            }
        } else if !self.lists.is_empty() {
            spans.push(Span::raw("  "));
            w += 2;
        }
        (spans, w)
    }

    fn flush_paragraph(&mut self) {
        if self.cur_spans.is_empty() {
            return;
        }
        let spans = std::mem::take(&mut self.cur_spans);
        let (first_prefix, first_w) = self.prefix_spans(true);
        let (cont_prefix, cont_w) = self.prefix_spans(false);
        let avail = self.width.saturating_sub(first_w.max(cont_w)).max(8);

        for (idx, wrapped) in wrap_line(Line::from(spans), avail).into_iter().enumerate() {
            let mut row = if idx == 0 {
                first_prefix.clone()
            } else {
                cont_prefix.clone()
            };
            row.extend(wrapped.spans);
            self.push_row(Line::from(row));
        }
    }

    fn flush_heading(&mut self) {
        if self.cur_spans.is_empty() {
            return;
        }
        let level_prefix = match self.in_heading {
            Some(HeadingLevel::H1) => "# ",
            Some(HeadingLevel::H2) => "## ",
            Some(HeadingLevel::H3) => "### ",
            _ => "",
        };
        let mut spans = Vec::new();
        if !level_prefix.is_empty() {
            spans.push(Span::styled(level_prefix, self.styles.muted));
        }
        spans.extend(std::mem::take(&mut self.cur_spans));
        for wrapped in wrap_line(Line::from(spans), self.width) {
            self.push_row(wrapped);
        }
    }

    /// Emits one framed fenced block: Mermaid art when the diagram renders and
    /// fits, otherwise syntax-highlighted (or plain) source rows wrapped inside
    /// the frame. Either way one header with copy cue and one [`CodeBlockSpan`].
    fn render_code_block(&mut self, lang: &str, code: &str) {
        let source = code.strip_suffix('\n').unwrap_or(code);
        let art = if lang.eq_ignore_ascii_case("mermaid") {
            self.fit_mermaid(code)
        } else {
            None
        };
        let vt = if self.styles.unicode { "│" } else { "|" };
        let border = self.styles.border;
        let gutter = move || Span::styled(format!("{vt} "), border);

        if let Some(art) = art {
            let label = Span::styled(" mermaid ", self.styles.accent);
            self.open_code_frame(Some(label), "mermaid", source);
            for art_line in art {
                let mut row = vec![gutter()];
                row.extend(style_mermaid_line(&art_line, self.styles));
                self.push_row(Line::from(row));
            }
        } else {
            let label =
                (!lang.is_empty()).then(|| Span::styled(format!(" {lang} "), self.styles.muted));
            self.open_code_frame(label, lang, source);
            let inner_w = self.width.saturating_sub(4).max(8);
            // Highlight each line with syntect (falling back to plain text).
            let ss = syntax_set();
            let syntax = if lang.is_empty() {
                None
            } else {
                ss.find_syntax_by_token(lang)
                    .or_else(|| ss.find_syntax_by_extension(lang))
            };
            let mut parse_state = syntax.map(ParseState::new);
            let mut scopes = ScopeStack::new();
            for raw_line in source.split('\n') {
                let styled_line = if let Some(state) = parse_state.as_mut() {
                    highlight_line(
                        &format!("{raw_line}\n"),
                        state,
                        &mut scopes,
                        ss,
                        self.styles,
                    )
                } else {
                    Line::from(Span::raw(raw_line.to_owned()))
                };
                for wrapped in wrap_line(styled_line, inner_w) {
                    let mut row = vec![gutter()];
                    row.extend(wrapped.spans);
                    self.push_row(Line::from(row));
                }
            }
        }

        let (bl, br, hz) = if self.styles.unicode {
            ("╰", "╯", "─")
        } else {
            ("+", "+", "-")
        };
        let bot_fill = self.width.saturating_sub(2);
        self.push_row(Line::from(Span::styled(
            format!("{bl}{}{br}", hz.repeat(bot_fill)),
            self.styles.border,
        )));
        self.push_blank();
    }

    /// Rendered Mermaid art when the diagram parses and fits inside the frame.
    fn fit_mermaid(&self, code: &str) -> Option<Vec<String>> {
        let inner_w = self.width.saturating_sub(4);
        if inner_w < 12 {
            return None;
        }
        let (art_w, art_lines) = render_mermaid_cached(code, self.styles.unicode)?;
        (art_w <= inner_w).then_some(art_lines)
    }

    /// Top border with optional language label and subtle right-aligned copy
    /// cue; records the copyable block at this header row.
    fn open_code_frame(&mut self, label: Option<Span<'static>>, lang: &str, source: &str) {
        self.push_blank();
        let (tl, tr, hz) = if self.styles.unicode {
            ("╭", "╮", "─")
        } else {
            ("+", "+", "-")
        };
        let copy_cue = " copy ";
        let label_w = label.as_ref().map_or(0, |l| visible_width(&l.content));
        let copy_w = visible_width(copy_cue);
        let show_copy = self.width >= 3 + label_w + copy_w + 3;
        let top_fill = if show_copy {
            self.width.saturating_sub(3 + label_w + copy_w + 1)
        } else {
            self.width.saturating_sub(3 + label_w)
        };
        let mut top_spans = vec![Span::styled(format!("{tl}{hz}"), self.styles.border)];
        top_spans.extend(label);
        top_spans.push(Span::styled(hz.repeat(top_fill), self.styles.border));
        if show_copy {
            top_spans.push(Span::styled(copy_cue, self.styles.muted));
            top_spans.push(Span::styled(format!("{hz}{tr}"), self.styles.border));
        } else {
            top_spans.push(Span::styled(tr.to_owned(), self.styles.border));
        }
        self.code_blocks.push(CodeBlockSpan {
            header_line: self.out.len(),
            lang: lang.to_owned(),
            code: source.to_owned(),
        });
        self.push_row(Line::from(top_spans));
    }

    fn render_table(&mut self, table: TableState) {
        if table.rows.is_empty() {
            return;
        }
        let cols = table.rows.iter().map(Vec::len).max().unwrap_or(0);
        if cols == 0 {
            return;
        }

        let mut col_w = vec![3usize; cols];
        for row in &table.rows {
            for (c, cell) in row.iter().enumerate() {
                col_w[c] = col_w[c].max(visible_width(cell));
            }
        }
        // Shrink widest columns proportionally if the table exceeds `self.width`.
        let overhead = cols * 3 + 1;
        let max_total = self.width.saturating_sub(overhead).max(cols * 3);
        let sum: usize = col_w.iter().sum();
        if sum > max_total {
            for w in &mut col_w {
                *w = ((*w * max_total) / sum).max(3);
            }
        }

        let (vt, hz, cross) = if self.styles.unicode {
            ("│", "─", "┼")
        } else {
            ("|", "-", "+")
        };

        for (r_idx, row) in table.rows.iter().enumerate() {
            let mut spans = vec![Span::styled(vt, self.styles.border)];
            for (c, &cw) in col_w.iter().enumerate() {
                let cell = row.get(c).map(String::as_str).unwrap_or("");
                let clipped = truncate_str(cell, cw, Some("…"));
                let pad = cw.saturating_sub(visible_width(&clipped));
                let align = table.alignments.get(c).copied().unwrap_or(Alignment::None);
                let padded = match align {
                    Alignment::Right => format!("{}{clipped}", " ".repeat(pad)),
                    Alignment::Center => {
                        let left = pad / 2;
                        format!("{}{clipped}{}", " ".repeat(left), " ".repeat(pad - left))
                    }
                    _ => format!("{clipped}{}", " ".repeat(pad)),
                };
                let style = if r_idx == 0 {
                    self.styles.heading
                } else {
                    Style::default()
                };
                spans.push(Span::styled(format!(" {padded} "), style));
                spans.push(Span::styled(vt, self.styles.border));
            }
            self.push_row(Line::from(spans));

            if r_idx == 0 {
                let mut sep = String::from(vt);
                for (c, &cw) in col_w.iter().enumerate() {
                    sep.push_str(&hz.repeat(cw + 2));
                    sep.push_str(if c + 1 < cols { cross } else { vt });
                }
                self.push_row(Line::from(Span::styled(sep, self.styles.border)));
            }
        }
        self.push_blank();
    }

    fn finish(mut self) -> RenderedMarkdown {
        self.flush_paragraph();
        while self.out.last().is_some_and(|l| l.spans.is_empty()) {
            self.out.pop();
        }
        RenderedMarkdown {
            lines: self.out,
            code_blocks: self.code_blocks,
        }
    }
}

fn style_mermaid_line(line: &str, styles: MdStyles) -> Vec<Span<'static>> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    for ch in line.chars() {
        let style = if is_mermaid_arrow(ch) {
            styles.accent
        } else if is_mermaid_box(ch) {
            styles.quote_border
        } else {
            Style::default()
        };
        if let Some(last) = spans.last_mut().filter(|s| s.style == style) {
            last.content.to_mut().push(ch);
        } else {
            spans.push(Span::styled(ch.to_string(), style));
        }
    }
    spans
}

fn is_mermaid_arrow(ch: char) -> bool {
    matches!(
        ch,
        '►' | '◄'
            | '▲'
            | '▼'
            | '▶'
            | '◀'
            | '▸'
            | '◂'
            | '▾'
            | '▴'
            | '→'
            | '←'
            | '↑'
            | '↓'
    )
}

fn is_mermaid_box(ch: char) -> bool {
    matches!(
        ch,
        '┌' | '┐'
            | '└'
            | '┘'
            | '╭'
            | '╮'
            | '╰'
            | '╯'
            | '─'
            | '│'
            | '├'
            | '┤'
            | '┬'
            | '┴'
            | '┼'
            | '═'
            | '║'
            | '╔'
            | '╗'
            | '╚'
            | '╝'
            | '╠'
            | '╣'
            | '╦'
            | '╩'
            | '╬'
            | '╌'
            | '╎'
            | '┄'
            | '┆'
    )
}

fn highlight_line(
    line_with_nl: &str,
    state: &mut ParseState,
    scopes: &mut ScopeStack,
    ss: &SyntaxSet,
    styles: MdStyles,
) -> Line<'static> {
    let Ok(ops) = state.parse_line(line_with_nl, ss) else {
        let plain = line_with_nl.trim_end_matches('\n');
        return Line::from(Span::raw(plain.to_owned()));
    };
    let line = line_with_nl.trim_end_matches('\n');
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut prev = 0usize;

    for (pos, op) in ops {
        let clamped = pos.min(line.len());
        if clamped > prev {
            let chunk = &line[prev..clamped];
            let style = styles.style_for_scopes(scopes);
            if let Some(last) = spans.last_mut().filter(|s| s.style == style) {
                last.content.to_mut().push_str(chunk);
            } else {
                spans.push(Span::styled(chunk.to_owned(), style));
            }
            prev = clamped;
        }
        let _ = scopes.apply(&op);
    }
    if prev < line.len() {
        let chunk = &line[prev..];
        let style = styles.style_for_scopes(scopes);
        spans.push(Span::styled(chunk.to_owned(), style));
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{line_plain_text, ColorDepth, TerminalCaps, ThemeMode};

    #[test]
    fn renders_headings_code_lists_and_tables() {
        let p = Palette {
            caps: TerminalCaps {
                plain: false,
                unicode: true,
                color_depth: ColorDepth::TrueColor,
            },
            mode: ThemeMode::Axome,
            folder_tone: None,
        };
        let md = MarkdownRenderer::new(p);
        let src = "# Title\n\n- one\n- two\n\n```rust\nfn main() { let x = 42; }\n```\n\n| A | B |\n|---|---|\n| 1 | 2 |\n";
        let lines = md.render(src, 60);
        let plain: String = lines
            .iter()
            .map(line_plain_text)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(plain.contains("Title"));
        assert!(plain.contains("• one"));
        assert!(plain.contains("rust"));
        assert!(plain.contains("fn main()"));
        assert!(plain.contains("| A |") || plain.contains("│ A "));
    }

    #[test]
    fn renders_mermaid_flowchart_and_sequence_and_falls_back_when_narrow_or_invalid() {
        let p = Palette {
            caps: TerminalCaps {
                plain: false,
                unicode: true,
                color_depth: ColorDepth::TrueColor,
            },
            mode: ThemeMode::Axome,
            folder_tone: None,
        };
        let md = MarkdownRenderer::new(p);

        let flow = "```mermaid\ngraph TD\n  A[Start] --> B[Finish]\n```\n";
        let lines = md.render(flow, 80);
        let plain: String = lines
            .iter()
            .map(line_plain_text)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(plain.contains("mermaid"), "{plain}");
        assert!(
            plain.contains("Start") && plain.contains("Finish"),
            "{plain}"
        );
        assert!(plain.contains('┌') && plain.contains('▼'), "{plain}");
        assert!(lines
            .iter()
            .all(|l| l.spans.iter().all(|s| s.style.bg.is_none())));

        // Sequence diagram (beyond flowchart-only renderers).
        let seq = "```mermaid\nsequenceDiagram\n  Alice->>Bob: Ping\n  Bob-->>Alice: Pong\n```\n";
        let seq_lines = md.render(seq, 80);
        let seq_plain: String = seq_lines
            .iter()
            .map(line_plain_text)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            seq_plain.contains("Alice") && seq_plain.contains("Bob") && seq_plain.contains("Ping"),
            "{seq_plain}"
        );
        assert!(seq_plain.contains('┌'), "{seq_plain}");

        // Narrow viewport falls back cleanly to raw mermaid source instead of wrapping boxes.
        let narrow = md.render(flow, 14);
        let narrow_plain: String = narrow
            .iter()
            .map(line_plain_text)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(narrow_plain.contains("graph TD"), "{narrow_plain}");

        // Invalid/partial syntax falls back cleanly to source.
        let bad = "```mermaid\nnot a valid diagram\n```\n";
        let bad_lines = md.render(bad, 80);
        let bad_plain: String = bad_lines
            .iter()
            .map(line_plain_text)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(bad_plain.contains("not a valid diagram"), "{bad_plain}");

        // Terminal theme emits zero RGB escapes on rendered Mermaid art.
        let term_p = Palette {
            caps: TerminalCaps {
                plain: false,
                unicode: true,
                color_depth: ColorDepth::TrueColor,
            },
            mode: ThemeMode::Terminal,
            folder_tone: None,
        };
        let term_lines = MarkdownRenderer::new(term_p).render(flow, 80);
        for line in term_lines {
            assert!(
                line.spans
                    .iter()
                    .all(|s| !matches!(s.style.fg, Some(Color::Rgb(_, _, _)))
                        && !matches!(s.style.bg, Some(Color::Rgb(_, _, _)))),
                "unexpected RGB in Terminal mermaid: {line:?}"
            );
        }
    }
}
