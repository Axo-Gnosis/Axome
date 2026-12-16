//! Slash command, argument, JSON-Schema, and `@file` fuzzy completion engine.

use std::ops::Range;
use std::path::Path;

use axome_protocol::{
    axo_settings::AxoSettings,
    chat::{
        ChatAgentRunAs, ChatCommand, ChatCommandKind, ChatCommandPolicy, ChatModelCatalog,
        ChatThinking, ChatToolbox,
    },
    notes::Note,
    session::IndexedSession,
};

use crate::model_choices;
use crate::state::thinking_label;

use super::LOCAL_COMMANDS;

/// Visual category for `/` completion items — conveyed by icon + color alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SlashKind {
    Mode,
    Skill,
    Harness,
    Extension,
}

/// Live context passed into `Composer::refresh_popup` so command arguments
/// autocomplete against real models, roles, modes, personas, and sessions.
pub struct CompletionContext<'a> {
    pub commands: &'a [ChatCommand],
    pub catalog: Option<&'a ChatModelCatalog>,
    pub settings: &'a AxoSettings,
    pub toolbox: Option<&'a ChatToolbox>,
    pub sessions: &'a [IndexedSession],
    pub notes: &'a [Note],
    pub current_model: Option<&'a str>,
    pub running: bool,
}

#[derive(Debug, Clone)]
pub struct NoteMentionItem {
    pub id: String,
    pub title: String,
    pub tags: String,
    pub pinned: bool,
}

/// Active completion popup: one selection over typed contents.
#[derive(Debug, Clone)]
pub struct ComposerPopup {
    pub selected: usize,
    pub contents: PopupContents,
}

/// What a completion popup lists, and the editor range it replaces.
#[derive(Debug, Clone)]
pub enum PopupContents {
    /// `/partial`; acceptance replaces `0..cursor` at accept time.
    Slash { items: Vec<SlashItem> },
    /// `/cmd <arg>`; may hold zero items to show only the usage hint.
    CommandArg {
        header: String,
        usage: String,
        arg_range: Range<usize>,
        items: Vec<ArgItem>,
    },
    Mention {
        token_range: Range<usize>,
        items: Vec<String>,
    },
    NoteMention {
        token_range: Range<usize>,
        items: Vec<NoteMentionItem>,
    },
}

impl PopupContents {
    pub fn len(&self) -> usize {
        match self {
            Self::Slash { items } => items.len(),
            Self::CommandArg { items, .. } => items.len(),
            Self::Mention { items, .. } => items.len(),
            Self::NoteMention { items, .. } => items.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl ComposerPopup {
    /// Wraps fresh contents, keeping the previous selection (clamped) only
    /// when the previous popup listed the same kind of items.
    pub(super) fn refreshed(previous: Option<&Self>, contents: PopupContents) -> Self {
        let selected = previous
            .filter(|prev| {
                std::mem::discriminant(&prev.contents) == std::mem::discriminant(&contents)
            })
            .map_or(0, |prev| {
                prev.selected.min(contents.len().saturating_sub(1))
            });
        Self { selected, contents }
    }

    /// Moves the selection by `delta`, wrapping; no-op without items.
    pub fn move_selection(&mut self, delta: isize) {
        let len = self.contents.len() as isize;
        if len > 0 {
            self.selected = (self.selected as isize + delta).rem_euclid(len) as usize;
        }
    }
}

#[derive(Debug, Clone)]
pub struct SlashItem {
    pub name: String,
    pub kind: SlashKind,
    pub hint: Option<String>,
    pub description: String,
    pub insert: String,
    pub disabled: bool,
}

#[derive(Debug, Clone)]
pub struct ArgItem {
    pub label: String,
    pub insert: String,
    pub description: String,
    pub is_role: bool,
}

/// What pressing `Enter` should do when a completion popup is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopupEnter {
    /// Insert the selected completion and keep editing (e.g. `@file` or partial `/cmd`).
    Accept,
    /// Insert the selected completion AND immediately submit the command (e.g. `/tier f` -> `/tier fast`).
    AcceptAndSubmit,
    /// Do not intercept `Enter`; submit the composer as-is (exact match or hint-only).
    Submit,
}

pub fn scan_project_files(folder: &Path, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    let walker = ignore::WalkBuilder::new(folder)
        .hidden(false)
        .git_ignore(true)
        .filter_entry(|entry| entry.file_name() != ".git")
        .build();
    for entry in walker.flatten() {
        if entry.depth() == 0 {
            continue;
        }
        if let Ok(rel) = entry.path().strip_prefix(folder) {
            let mut s = rel.to_string_lossy().into_owned();
            if entry.file_type().is_some_and(|ft| ft.is_dir()) {
                s.push('/');
            }
            out.push(s);
            if out.len() >= limit {
                break;
            }
        }
    }
    out.sort();
    out
}

pub(super) fn build_slash_items(
    query: &str,
    commands: &[ChatCommand],
    running: bool,
) -> Vec<SlashItem> {
    let mut items = Vec::new();
    for cmd in commands {
        let (kind, hint) = match &cmd.kind {
            ChatCommandKind::Mode { argument_hint } => (SlashKind::Mode, argument_hint.clone()),
            ChatCommandKind::Skill { argument_hint } => (SlashKind::Skill, argument_hint.clone()),
            ChatCommandKind::Builtin { parameters } => {
                if !is_offered_builtin(parameters) {
                    continue;
                }
                (SlashKind::Harness, schema_usage_hint(&cmd.name, parameters))
            }
            ChatCommandKind::Registered { argument_hint } => {
                (SlashKind::Extension, argument_hint.clone())
            }
        };
        let disabled = running && cmd.policy == ChatCommandPolicy::WhenIdle;
        items.push(SlashItem {
            name: cmd.name.clone(),
            kind,
            hint,
            description: cmd.description.clone(),
            insert: format!("/{} ", cmd.name),
            disabled,
        });
    }

    for local in LOCAL_COMMANDS {
        let Some(popup) = &local.popup else {
            continue;
        };
        let name = local.names[0];
        if commands.iter().any(|cmd| cmd.name == name) {
            continue;
        }
        items.push(SlashItem {
            name: name.to_owned(),
            kind: popup.kind,
            hint: Some(popup.hint.to_owned()),
            description: popup.description.to_owned(),
            insert: format!("/{name} "),
            disabled: false,
        });
    }

    if !query.is_empty() {
        items.retain(|it| {
            it.name.to_lowercase().contains(query) || it.description.to_lowercase().contains(query)
        });
        items.sort_by(|a, b| {
            let a_prefix = !a.name.to_lowercase().starts_with(query);
            let b_prefix = !b.name.to_lowercase().starts_with(query);
            a.kind
                .cmp(&b.kind)
                .then(a_prefix.cmp(&b_prefix))
                .then(a.name.cmp(&b.name))
        });
    } else {
        items.sort_by(|a, b| a.kind.cmp(&b.kind).then(a.name.cmp(&b.name)));
    }
    items
}

/// Builds live argument completions or a usage hint for `/<cmd> <arg>`.
/// Returns `(header, usage, items, slot_offset)` where `slot_offset` is the
/// byte offset inside `arg_raw` where the active positional argument begins.
pub(super) fn build_arg_completions(
    cmd_name: &str,
    arg_raw: &str,
    ctx: &CompletionContext<'_>,
) -> Option<(String, String, Vec<ArgItem>, usize)> {
    let q = arg_raw.trim().to_lowercase();
    let lower = cmd_name.to_lowercase();

    match lower.as_str() {
        "model" => {
            let mut items = Vec::new();
            for role in model_choices::selectable_roles(ctx.settings, ctx.catalog) {
                let (tag, desc) = (format!("@{}", role.name), role.description());
                if q.is_empty()
                    || fuzzy_score(&format!("{tag} {} {desc}", role.model.unwrap_or("")), &q)
                        .is_some()
                {
                    let info = role
                        .model
                        .map(|m| format!("{m} · {desc}"))
                        .unwrap_or_else(|| format!("inherits @default · {desc}"));
                    items.push(ArgItem {
                        label: tag.clone(),
                        insert: tag,
                        description: info,
                        is_role: true,
                    });
                }
            }
            if let Some(cat) = ctx.catalog {
                for m in &cat.models {
                    if q.is_empty()
                        || fuzzy_score(&format!("{} {}", m.selector, m.name), &q).is_some()
                    {
                        items.push(ArgItem {
                            label: m.selector.clone(),
                            insert: m.selector.clone(),
                            description: format!("{} ({}k)", m.name, m.context_window / 1000),
                            is_role: false,
                        });
                    }
                }
            }
            return Some((
                "/model".into(),
                "Pick @role or provider/id · Tab/Enter complete".into(),
                items,
                0,
            ));
        }
        "thinking" | "effort" => {
            let levels = ctx
                .current_model
                .and_then(|sel| {
                    ctx.catalog
                        .and_then(|c| c.models.iter().find(|m| m.selector == sel))
                })
                .map(|m| m.thinking.clone())
                .unwrap_or_else(|| {
                    vec![
                        ChatThinking::Off,
                        ChatThinking::Minimal,
                        ChatThinking::Low,
                        ChatThinking::Medium,
                        ChatThinking::High,
                        ChatThinking::Xhigh,
                        ChatThinking::Max,
                    ]
                });
            let items: Vec<ArgItem> = levels
                .into_iter()
                .map(|t| {
                    let lbl = thinking_label(t).to_owned();
                    ArgItem {
                        label: lbl.clone(),
                        insert: lbl,
                        description: "Reasoning effort level".into(),
                        is_role: false,
                    }
                })
                .filter(|it| q.is_empty() || it.label.contains(&q))
                .collect();
            return Some(("/thinking".into(), "Select effort level".into(), items, 0));
        }
        "tier" => {
            let tiers = [
                ("standard", "Default pricing and latency"),
                ("flex", "Lower cost, relaxed latency"),
                ("fast", "Priority throughput"),
                ("ultrafast", "Lowest latency where supported"),
            ];
            let items: Vec<ArgItem> = tiers
                .into_iter()
                .filter(|(k, _)| q.is_empty() || k.contains(&q))
                .map(|(k, d)| ArgItem {
                    label: k.to_owned(),
                    insert: k.to_owned(),
                    description: d.to_owned(),
                    is_role: false,
                })
                .collect();
            return Some(("/tier".into(), "Select service tier".into(), items, 0));
        }
        "persona" | "agent" => {
            let mut items = vec![ArgItem {
                label: "default".into(),
                insert: "default".into(),
                description: "Built-in harness persona".into(),
                is_role: false,
            }];
            if let Some(tb) = ctx.toolbox {
                for a in &tb.agents {
                    if matches!(
                        a.run_as,
                        Some(ChatAgentRunAs::Root) | Some(ChatAgentRunAs::Any)
                    ) {
                        items.push(ArgItem {
                            label: a.name.clone(),
                            insert: a.name.clone(),
                            description: a.description.clone(),
                            is_role: false,
                        });
                    }
                }
            }
            items.retain(|it| {
                q.is_empty()
                    || fuzzy_score(&format!("{} {}", it.label, it.description), &q).is_some()
            });
            return Some(("/persona".into(), "Pick root persona".into(), items, 0));
        }
        "mode" => {
            let mut items = vec![ArgItem {
                label: "off".into(),
                insert: "off".into(),
                description: "Leave active mode".into(),
                is_role: false,
            }];
            if let Some(tb) = ctx.toolbox {
                for m in &tb.modes {
                    items.push(ArgItem {
                        label: m.name.clone(),
                        insert: m.name.clone(),
                        description: m.description.clone(),
                        is_role: false,
                    });
                }
            }
            items.retain(|it| {
                q.is_empty()
                    || fuzzy_score(&format!("{} {}", it.label, it.description), &q).is_some()
            });
            return Some(("/mode".into(), "Enter or leave mode".into(), items, 0));
        }
        "theme" => {
            let themes = [
                ("axome", "Axome warm design tokens (transparent background)"),
                ("terminal", "Follow your terminal's ANSI 16-color palette"),
            ];
            let items: Vec<ArgItem> = themes
                .into_iter()
                .filter(|(k, _)| q.is_empty() || k.contains(&q))
                .map(|(k, d)| ArgItem {
                    label: k.to_owned(),
                    insert: k.to_owned(),
                    description: d.to_owned(),
                    is_role: false,
                })
                .collect();
            return Some(("/theme".into(), "Switch CLI theme".into(), items, 0));
        }
        "resume" => {
            let parsed = crate::session_query::SessionQuery::parse(arg_raw);
            let items: Vec<ArgItem> = ctx
                .sessions
                .iter()
                .filter(|s| parsed.matches("", s))
                .take(10)
                .map(|s| {
                    let title = s
                        .title
                        .as_deref()
                        .or_else(|| s.last_message.as_ref().map(|m| m.text.as_str()))
                        .unwrap_or("(untitled)");
                    let short_id = &s.session_id[..s.session_id.len().min(8)];
                    ArgItem {
                        label: short_id.to_owned(),
                        insert: s.session_id.clone(),
                        description: title.to_owned(),
                        is_role: false,
                    }
                })
                .collect();
            return Some((
                "/resume".into(),
                "Pick a session or press Enter for full switcher".into(),
                items,
                0,
            ));
        }
        _ => {}
    }

    // Generic JSON Schema argument completion & usage hint from the session catalog.
    let cmd = ctx.commands.iter().find(|c| c.name == cmd_name)?;
    match &cmd.kind {
        ChatCommandKind::Builtin { parameters } => {
            if !is_offered_builtin(parameters) {
                return None;
            }
            let (slot_offset, items) = extract_schema_completions(parameters, arg_raw, ctx);
            let mut items = items;
            items.truncate(10);
            let usage = schema_usage_hint(&cmd.name, parameters)
                .map(|h| format!("/{} {h} · {}", cmd.name, cmd.description))
                .unwrap_or_else(|| cmd.description.clone());
            Some((format!("/{}", cmd.name), usage, items, slot_offset))
        }
        ChatCommandKind::Mode { argument_hint }
        | ChatCommandKind::Skill { argument_hint }
        | ChatCommandKind::Registered { argument_hint } => {
            let usage = argument_hint
                .as_deref()
                .map(|h| format!("/{} {h} · {}", cmd.name, cmd.description))
                .unwrap_or_else(|| cmd.description.clone());
            Some((format!("/{}", cmd.name), usage, Vec::new(), 0))
        }
    }
}

/// Lists declared JSON Schema properties in order (preserving `axo`'s schema
/// declaration order via `serde_json/preserve_order`).
pub(super) fn builtin_fields(schema: &serde_json::Value) -> Vec<(&str, &serde_json::Value)> {
    schema
        .get("properties")
        .and_then(|v| v.as_object())
        .map(|props| props.iter().map(|(k, v)| (k.as_str(), v)).collect())
        .unwrap_or_default()
}

/// Mirrors desktop Axome's `offeredCommand`: hides internal built-ins whose
/// schema expects a raw transcript entry ID (`format: "entry"`).
pub(super) fn is_offered_builtin(schema: &serde_json::Value) -> bool {
    !builtin_fields(schema)
        .iter()
        .any(|(_, field)| field.get("format").and_then(|v| v.as_str()) == Some("entry"))
}

fn is_free_text_field(field: &serde_json::Value) -> bool {
    field.get("type").and_then(|v| v.as_str()) == Some("string")
        && field.get("enum").is_none()
        && field.get("format").and_then(|v| v.as_str()) != Some("model")
}

/// Parses whitespace-separated positional arguments for a `ChatCommandKind::Builtin`
/// into a JSON object matching `parameters["properties"]`, mirroring desktop
/// Axome's `parseCommandLine` + `commandArguments`.
pub(super) fn parse_builtin_args(parameters: &serde_json::Value, rest: &str) -> serde_json::Value {
    let trimmed = rest.trim();
    if trimmed.is_empty() {
        return serde_json::json!({});
    }
    if trimmed.starts_with('{') {
        if let Ok(val @ serde_json::Value::Object(_)) = serde_json::from_str(trimmed) {
            return val;
        }
    }
    let fields = builtin_fields(parameters);
    if fields.is_empty() {
        return serde_json::json!({});
    }

    let tokens = whitespace_token_spans(trimmed);
    let mut map = serde_json::Map::new();
    for (idx, (name, field)) in fields.iter().enumerate() {
        let Some(&(start, end)) = tokens.get(idx) else {
            break;
        };
        let is_last = idx + 1 == fields.len();
        let raw_val = if is_last && is_free_text_field(field) {
            &trimmed[start..]
        } else {
            &trimmed[start..end]
        };
        map.insert((*name).to_owned(), coerce_schema_value(field, raw_val));
        if is_last && is_free_text_field(field) {
            break;
        }
    }
    serde_json::Value::Object(map)
}

fn whitespace_token_spans(s: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut start: Option<usize> = None;
    for (idx, ch) in s.char_indices() {
        if ch.is_whitespace() {
            if let Some(st) = start.take() {
                spans.push((st, idx));
            }
        } else if start.is_none() {
            start = Some(idx);
        }
    }
    if let Some(st) = start {
        spans.push((st, s.len()));
    }
    spans
}

fn coerce_schema_value(field: &serde_json::Value, raw: &str) -> serde_json::Value {
    if let Some(enums) = field.get("enum").and_then(|v| v.as_array()) {
        for option in enums {
            let matches = match option {
                serde_json::Value::String(s) => s == raw,
                serde_json::Value::Bool(b) => raw == if *b { "true" } else { "false" },
                serde_json::Value::Number(n) => n.to_string() == raw,
                _ => false,
            };
            if matches {
                return option.clone();
            }
        }
        return serde_json::Value::String(raw.to_owned());
    }
    match field.get("type").and_then(|v| v.as_str()) {
        Some("integer") => raw
            .parse::<i64>()
            .map(serde_json::Value::from)
            .unwrap_or_else(|_| serde_json::Value::String(raw.to_owned())),
        Some("number") => raw
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(serde_json::Value::Number)
            .unwrap_or_else(|| serde_json::Value::String(raw.to_owned())),
        Some("boolean") => match raw {
            "true" => serde_json::Value::Bool(true),
            "false" => serde_json::Value::Bool(false),
            _ => serde_json::Value::String(raw.to_owned()),
        },
        _ => serde_json::Value::String(raw.to_owned()),
    }
}

fn schema_usage_hint(name: &str, schema: &serde_json::Value) -> Option<String> {
    let fields = builtin_fields(schema);
    if !fields.is_empty() {
        let req: Vec<&str> = schema
            .get("required")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        let parts: Vec<String> = fields
            .iter()
            .take(3)
            .map(|(k, _)| {
                if req.contains(k) {
                    format!("<{k}>")
                } else {
                    format!("[{k}]")
                }
            })
            .collect();
        return Some(parts.join(" "));
    }
    match name {
        "compact" => Some("[instructions]".into()),
        "model" => Some("<@role|provider/id>".into()),
        "thinking" => Some("<level>".into()),
        "tier" => Some("<standard|flex|fast|ultrafast>".into()),
        _ => None,
    }
}

fn extract_schema_completions(
    schema: &serde_json::Value,
    arg_raw: &str,
    ctx: &CompletionContext<'_>,
) -> (usize, Vec<ArgItem>) {
    let mut items = Vec::new();
    let fields = builtin_fields(schema);
    if fields.is_empty() {
        return (0, items);
    }

    let tokens = whitespace_token_spans(arg_raw);
    let trailing_ws = arg_raw.chars().next_back().is_some_and(char::is_whitespace);
    let (field_idx, slot_offset, query) = if tokens.is_empty() {
        (0, 0, String::new())
    } else if trailing_ws {
        (tokens.len(), arg_raw.len(), String::new())
    } else {
        let last = *tokens.last().unwrap();
        (
            tokens.len() - 1,
            last.0,
            arg_raw[last.0..last.1].to_lowercase(),
        )
    };
    let Some((_, prop)) = fields.get(field_idx) else {
        return (slot_offset, items);
    };

    if let Some(enums) = prop.get("enum").and_then(|v| v.as_array()) {
        let desc = prop
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("Option");
        for val in enums {
            let label = val
                .as_str()
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| val.to_string());
            if query.is_empty() || label.to_lowercase().contains(&query) {
                items.push(ArgItem {
                    label: label.clone(),
                    insert: label,
                    description: desc.to_owned(),
                    is_role: false,
                });
            }
        }
    } else if prop.get("type").and_then(|v| v.as_str()) == Some("boolean") {
        for b in ["true", "false"] {
            if query.is_empty() || b.starts_with(&query) {
                items.push(ArgItem {
                    label: b.to_owned(),
                    insert: b.to_owned(),
                    description: "Boolean flag".into(),
                    is_role: false,
                });
            }
        }
    } else if prop.get("format").and_then(|v| v.as_str()) == Some("model") {
        if let Some(cat) = ctx.catalog {
            for m in &cat.models {
                if query.is_empty() || m.selector.to_lowercase().contains(&query) {
                    items.push(ArgItem {
                        label: m.selector.clone(),
                        insert: m.selector.clone(),
                        description: m.name.clone(),
                        is_role: false,
                    });
                }
            }
        }
    }
    (slot_offset, items)
}

pub(super) fn split_cmd_and_arg(rest: &str) -> Option<(&str, &str)> {
    let ws = rest.find(char::is_whitespace)?;
    let cmd = &rest[..ws];
    let after = rest[ws..].trim_start();
    if cmd.is_empty() {
        None
    } else {
        Some((cmd, after))
    }
}

/// The `prefix`-led token ending at the cursor, as `(start byte, query)`.
/// The start is derived from the token's byte length, so multibyte
/// whitespace (e.g. U+3000) never yields a mid-character offset.
pub(super) fn active_token(before: &str, prefix: char) -> Option<(usize, &str)> {
    let token = before.rsplit(char::is_whitespace).next().unwrap_or(before);
    let query = token.strip_prefix(prefix)?;
    Some((before.len() - token.len(), query))
}

pub(super) fn fuzzy_match_notes(notes: &[Note], query: &str, limit: usize) -> Vec<NoteMentionItem> {
    let q = query.to_lowercase();
    let mut scored: Vec<(i32, bool, &Note)> = notes
        .iter()
        .filter(|n| !n.archived)
        .filter_map(|n| {
            let haystack = if n.tags.is_empty() {
                format!("{} {}", n.title, n.id)
            } else {
                format!("{} {} {}", n.title, n.tags.join(" "), n.id)
            };
            let score = if q.is_empty() {
                0
            } else {
                fuzzy_score(&haystack, &q)?
            };
            Some((score, n.pinned, n))
        })
        .collect();
    scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
    scored
        .into_iter()
        .take(limit)
        .map(|(_, _, n)| NoteMentionItem {
            id: n.id.clone(),
            title: n.title.clone(),
            tags: n
                .tags
                .iter()
                .map(|t| format!("#{t}"))
                .collect::<Vec<_>>()
                .join(" "),
            pinned: n.pinned,
        })
        .collect()
}

pub(super) fn fuzzy_match_files(files: &[String], query: &str, limit: usize) -> Vec<String> {
    if query.is_empty() {
        return files.iter().take(limit).cloned().collect();
    }
    let q = query.to_lowercase();
    let mut scored: Vec<(i32, &String)> = files
        .iter()
        .filter_map(|f| fuzzy_score(f, &q).map(|s| (s, f)))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.len().cmp(&b.1.len())));
    scored
        .into_iter()
        .take(limit)
        .map(|(_, f)| f.clone())
        .collect()
}

pub fn fuzzy_score(haystack: &str, needle_lower: &str) -> Option<i32> {
    if needle_lower.is_empty() {
        return Some(0);
    }
    let h = haystack.to_lowercase();
    if let Some(pos) = h.find(needle_lower) {
        return Some(200 - pos as i32);
    }
    let mut score = 0i32;
    let mut hi = 0usize;
    let h_bytes = h.as_bytes();
    for nb in needle_lower.bytes() {
        let mut found = None;
        for (idx, &hb) in h_bytes.iter().enumerate().skip(hi) {
            if hb == nb {
                found = Some(idx);
                break;
            }
        }
        let idx = found?;
        if idx == hi {
            score += 12;
        } else {
            score += 4;
        }
        hi = idx + 1;
    }
    Some(score)
}
