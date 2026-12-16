//! Interactive tabbed Settings view (`Alt+,` or Command Palette -> Settings).
//!
//! Edits Axome's global `~/.config/axome/settings.jsonc` live through
//! `axome-core`'s typed settings endpoints (`settings_set_axo`,
//! `settings_set_memory`, `settings_set_predict`), including full Model Roles
//! management (`@default`, `@reason`, `@work`, `@dash`, `@conduct`, `@memory`,
//! plus custom roles).

use axome_protocol::{
    axo_settings::{
        AxoCacheTtl, AxoCacheWarming, AxoQueueMode, AxoSettings, AxoSubagentTier,
        AxoTierOnModelChange,
    },
    chat::{ChatModel, ChatThinking},
    settings::{MemorySettings, PredictSettings},
};
use ratatui::text::{Line, Span};
use serde_json::{json, Value};

use crate::model_choices::{editor_roles, RoleKind};
use crate::state::{thinking_label, AppState};
use crate::theme::{join_spans, pad_line, truncate_line, Palette, Surface, ThemeMode};

pub const SETTINGS_TABS: &[&str] = &[
    "Models & Roles",
    "Behavior",
    "Tools",
    "Memory & Predict",
    "Files",
];

/// State of the Settings modal.
#[derive(Default)]
pub struct SettingsModal {
    pub tab: usize,
    pub selected: usize,
    pub edit_prompt: Option<SettingsEdit>,
}

/// Active inline editor inside Settings (e.g. assigning a model role or editing `plansDir`).
pub struct SettingsEdit {
    pub target: SettingsEditTarget,
    pub label: String,
    pub value: String,
    pub hint: String,
}

#[derive(Clone)]
pub enum SettingsEditTarget {
    DefaultModel,
    ModelRole(String),
    NewModelRoleName,
    DefaultPersona,
    PlansDir,
    ReadOutlineMinBytes,
}

impl SettingsEditTarget {
    /// The inline editor for this target, seeded from the current settings.
    pub fn prompt(self, axo: &AxoSettings) -> SettingsEdit {
        let (label, value, hint) = match &self {
            Self::DefaultModel => (
                "Default model".into(),
                axo.default_model.clone().unwrap_or_default(),
                "provider/id[:effort][:tier] — leave blank to unset",
            ),
            Self::ModelRole(role) => (
                format!("Model for @{role}"),
                axo.model_roles.get(role).cloned().unwrap_or_default(),
                "provider/id[:effort][:tier] — leave blank to inherit @default",
            ),
            Self::NewModelRoleName => (
                "New model role name".into(),
                String::new(),
                "Role identifier without @ (e.g. review, fast)",
            ),
            Self::DefaultPersona => (
                "Default persona".into(),
                axo.default_agent.clone().unwrap_or_default(),
                "Root agent name, or blank for Default",
            ),
            Self::PlansDir => (
                "Plans directory".into(),
                axo.plans_dir.clone(),
                "Relative to project folder or absolute path",
            ),
            Self::ReadOutlineMinBytes => (
                "Read outline threshold (bytes)".into(),
                axo.read.outline_min_bytes.to_string(),
                "0 disables outlines (default 24000)",
            ),
        };
        SettingsEdit {
            target: self,
            label,
            value,
            hint: hint.into(),
        }
    }

    /// Whether the editor takes a model selector (Tab completes from the catalog).
    pub fn takes_model(&self) -> bool {
        matches!(self, Self::ModelRole(_) | Self::DefaultModel)
    }
}

/// The sparse `settings.jsonc` patch assigning `@role`; `None` clears it.
pub fn role_patch(role: &str, selector: Option<&str>) -> Value {
    json!({ "modelRoles": { role: selector } })
}

/// Catalog models whose selector contains `query` (case-insensitive), in
/// catalog order: the suggestions listed and the one Tab completes.
pub fn matching_models<'a>(
    models: &'a [ChatModel],
    query: &str,
) -> impl Iterator<Item = &'a ChatModel> {
    let q = query.to_lowercase();
    models
        .iter()
        .filter(move |m| m.selector.to_lowercase().contains(&q))
}

/// One actionable setting row rendered in the active Settings tab.
pub struct SettingRow {
    pub label: String,
    pub value: String,
    pub description: String,
    pub action: SettingAction,
}

/// The change a Settings row makes when activated. Lazy changes are plain
/// functions, so building rows for paint never builds patches or clones sections.
pub enum SettingAction {
    /// Opens the inline editor for a value.
    Edit(SettingsEditTarget),
    /// Saves the sparse axo patch built from current settings, then toasts.
    Axo(fn(&AxoSettings) -> Value, &'static str),
    /// Changes the memory section, then saves it whole.
    Memory(fn(&mut MemorySettings)),
    /// Changes the predict section, then saves it whole.
    Predict(fn(&mut PredictSettings)),
    /// Flips a CLI-only preference (`cli.json`).
    Pref(CliToggle),
    /// Opens a settings file in `$EDITOR`.
    OpenFile(SettingsFile),
    /// Replaces Settings with another sheet.
    Navigate(SettingsSheet),
}

pub enum CliToggle {
    Theme,
    ProjectColors,
    ShowImages,
}

pub enum SettingsFile {
    Global,
    Folder,
    Models,
}

pub enum SettingsSheet {
    Providers,
    Nix,
}

/// Builds the ordered list of rows for `tab` from current effective settings.
pub fn rows_for_tab(state: &AppState, tab: usize, theme: ThemeMode) -> Vec<SettingRow> {
    let eff = state.effective_settings();
    let axo = &eff.axo;

    match tab {
        0 => {
            let mut rows = vec![
                SettingRow {
                    label: "Default model".into(),
                    value: axo
                        .default_model
                        .clone()
                        .unwrap_or_else(|| "(follow @default / last picked)".into()),
                    description: "provider/id[:effort][:tier]".into(),
                    action: SettingAction::Edit(SettingsEditTarget::DefaultModel),
                },
                SettingRow {
                    label: "Default reasoning effort".into(),
                    value: thinking_label(axo.default_thinking_level).into(),
                    description: "Fallback when selector omits :effort".into(),
                    action: SettingAction::Axo(
                        |a| json!({ "defaultThinkingLevel": next_thinking(a.default_thinking_level) }),
                        "Updated default thinking",
                    ),
                },
                SettingRow {
                    label: "Tier after switching model".into(),
                    value: match axo.service_tier.on_model_change {
                        AxoTierOnModelChange::Reset => "reset".into(),
                        AxoTierOnModelChange::Keep => "keep".into(),
                    },
                    description: "Reset or preserve service tier on model switch".into(),
                    action: SettingAction::Axo(
                        |a| {
                            let next = match a.service_tier.on_model_change {
                                AxoTierOnModelChange::Reset => AxoTierOnModelChange::Keep,
                                AxoTierOnModelChange::Keep => AxoTierOnModelChange::Reset,
                            };
                            json!({ "serviceTier": { "onModelChange": next } })
                        },
                        "Updated tier-on-model-change",
                    ),
                },
                SettingRow {
                    label: "Subagent service tier".into(),
                    value: match axo.subagents.service_tier {
                        AxoSubagentTier::Standard => "standard".into(),
                        AxoSubagentTier::Inherit => "inherit".into(),
                    },
                    description: "Tier for subagents without an explicit suffix".into(),
                    action: SettingAction::Axo(
                        |a| {
                            let next = match a.subagents.service_tier {
                                AxoSubagentTier::Standard => AxoSubagentTier::Inherit,
                                AxoSubagentTier::Inherit => AxoSubagentTier::Standard,
                            };
                            json!({ "subagents": { "serviceTier": next } })
                        },
                        "Updated subagent tier",
                    ),
                },
            ];

            for role in editor_roles(axo) {
                rows.push(SettingRow {
                    label: format!("@{}", role.name),
                    value: role.model.unwrap_or("(inherits @default)").to_owned(),
                    description: match role.kind {
                        RoleKind::Standard(desc) => desc,
                        _ => "Custom role (d to clear)",
                    }
                    .into(),
                    action: SettingAction::Edit(SettingsEditTarget::ModelRole(
                        role.name.to_owned(),
                    )),
                });
            }
            rows.push(SettingRow {
                label: "+ Add custom model role".into(),
                value: String::new(),
                description: "Create a new @role mapping".into(),
                action: SettingAction::Edit(SettingsEditTarget::NewModelRoleName),
            });
            rows
        }
        1 => vec![
            SettingRow {
                label: "CLI theme".into(),
                value: theme.label().into(),
                description: "Axome warm tokens vs Terminal ANSI colors (transparent bg)".into(),
                action: SettingAction::Pref(CliToggle::Theme),
            },
            SettingRow {
                label: "Project colors".into(),
                value: yes_no(state.project_colors).into(),
                description: "Tint Axome theme accents, logo, stipple & header to active project"
                    .into(),
                action: SettingAction::Pref(CliToggle::ProjectColors),
            },
            SettingRow {
                label: "Inline images".into(),
                value: if !state.images_supported {
                    if state.show_images {
                        "on (unsupported terminal)".into()
                    } else {
                        "off (unsupported terminal)".into()
                    }
                } else {
                    yes_no(state.show_images).into()
                },
                description: "Render composer thumbnails and transcript images via Kitty graphics"
                    .into(),
                action: SettingAction::Pref(CliToggle::ShowImages),
            },
            SettingRow {
                label: "Default persona".into(),
                value: axo
                    .default_agent
                    .clone()
                    .unwrap_or_else(|| "Default".into()),
                description: "Root persona for new chats".into(),
                action: SettingAction::Edit(SettingsEditTarget::DefaultPersona),
            },
            SettingRow {
                label: "Generate chat titles".into(),
                value: yes_no(axo.generate_titles).into(),
                description: "Auto-title & icon after first reply".into(),
                action: SettingAction::Axo(
                    |a| json!({ "generateTitles": !a.generate_titles }),
                    "Toggled generateTitles",
                ),
            },
            SettingRow {
                label: "Plans directory".into(),
                value: axo.plans_dir.clone(),
                description: "Where accepted /plan drafts save".into(),
                action: SettingAction::Edit(SettingsEditTarget::PlansDir),
            },
            SettingRow {
                label: "Prompt cache TTL (root)".into(),
                value: match axo.cache_ttl.root {
                    None => "automatic".into(),
                    Some(AxoCacheTtl::Short) => "5m".into(),
                    Some(AxoCacheTtl::Long) => "1h".into(),
                },
                description: "automatic / 5m / 1h".into(),
                action: SettingAction::Axo(
                    |a| {
                        let next = match a.cache_ttl.root {
                            None => Some(AxoCacheTtl::Short),
                            Some(AxoCacheTtl::Short) => Some(AxoCacheTtl::Long),
                            Some(AxoCacheTtl::Long) => None,
                        };
                        json!({ "cacheTtl": { "root": next } })
                    },
                    "Updated root cache TTL",
                ),
            },
            SettingRow {
                label: "Prompt cache TTL (child)".into(),
                value: match axo.cache_ttl.child {
                    AxoCacheTtl::Short => "5m".into(),
                    AxoCacheTtl::Long => "1h".into(),
                },
                description: "Subagent cache TTL".into(),
                action: SettingAction::Axo(
                    |a| {
                        let next = match a.cache_ttl.child {
                            AxoCacheTtl::Short => AxoCacheTtl::Long,
                            AxoCacheTtl::Long => AxoCacheTtl::Short,
                        };
                        json!({ "cacheTtl": { "child": next } })
                    },
                    "Updated child cache TTL",
                ),
            },
            SettingRow {
                label: "Cache warming".into(),
                value: match axo.cache_warming {
                    AxoCacheWarming::Off => "off".into(),
                    AxoCacheWarming::Streaming => "streaming".into(),
                    AxoCacheWarming::Idle => "idle".into(),
                },
                description: "off / streaming / idle".into(),
                action: SettingAction::Axo(
                    |a| {
                        let next = match a.cache_warming {
                            AxoCacheWarming::Off => AxoCacheWarming::Streaming,
                            AxoCacheWarming::Streaming => AxoCacheWarming::Idle,
                            AxoCacheWarming::Idle => AxoCacheWarming::Off,
                        };
                        json!({ "cacheWarming": next })
                    },
                    "Updated cache warming",
                ),
            },
            SettingRow {
                label: "Steering queue mode".into(),
                value: queue_label(axo.steering_mode).into(),
                description: "Deliver all or one-at-a-time".into(),
                action: SettingAction::Axo(
                    |a| json!({ "steeringMode": next_queue_mode(a.steering_mode) }),
                    "Updated steering mode",
                ),
            },
            SettingRow {
                label: "Follow-up queue mode".into(),
                value: queue_label(axo.follow_up_mode).into(),
                description: "Deliver all or one-at-a-time".into(),
                action: SettingAction::Axo(
                    |a| json!({ "followUpMode": next_queue_mode(a.follow_up_mode) }),
                    "Updated follow-up mode",
                ),
            },
            SettingRow {
                label: "Extended context".into(),
                value: yes_no(axo.extended_context).into(),
                description: "Request extended context window where supported".into(),
                action: SettingAction::Axo(
                    |a| json!({ "extendedContext": !a.extended_context }),
                    "Toggled extendedContext",
                ),
            },
            SettingRow {
                label: "Nested context files".into(),
                value: yes_no(axo.nested_context_files).into(),
                description: "Load subdirectory AGENTS.md / CLAUDE.md files".into(),
                action: SettingAction::Axo(
                    |a| json!({ "nestedContextFiles": !a.nested_context_files }),
                    "Toggled nestedContextFiles",
                ),
            },
            SettingRow {
                label: "Home agents directory".into(),
                value: yes_no(axo.home_agents_dir).into(),
                description: "Include ~/.agents definitions".into(),
                action: SettingAction::Axo(
                    |a| json!({ "homeAgentsDir": !a.home_agents_dir }),
                    "Toggled homeAgentsDir",
                ),
            },
        ],
        2 => vec![
            SettingRow {
                label: "Codemode sandbox".into(),
                value: yes_no(axo.codemode.enabled).into(),
                description: "Offer QuickJS multi-step `codemode` tool".into(),
                action: SettingAction::Axo(
                    |a| json!({ "codemode": { "enabled": !a.codemode.enabled } }),
                    "Toggled codemode",
                ),
            },
            SettingRow {
                label: "Bash: block tool-equivalent views".into(),
                value: yes_no(axo.bash.block_tool_views).into(),
                description: "Nudge agent to use read/grep/find over cat/rg".into(),
                action: SettingAction::Axo(
                    |a| json!({ "bash": { "blockToolViews": !a.bash.block_tool_views } }),
                    "Toggled bash.blockToolViews",
                ),
            },
            SettingRow {
                label: "Bash: CI mode".into(),
                value: yes_no(axo.bash.ci).into(),
                description: "Set CI=true for non-interactive command behavior".into(),
                action: SettingAction::Axo(
                    |a| json!({ "bash": { "ci": !a.bash.ci } }),
                    "Toggled bash.ci",
                ),
            },
            SettingRow {
                label: "Read: outline threshold (bytes)".into(),
                value: axo.read.outline_min_bytes.to_string(),
                description: "0 disables outlines for large files (default 24000)".into(),
                action: SettingAction::Edit(SettingsEditTarget::ReadOutlineMinBytes),
            },
        ],
        3 => vec![
            SettingRow {
                label: "Memory: enabled".into(),
                value: yes_no(eff.memory.enabled).into(),
                description: "Long-term Markdown memory bank across sessions".into(),
                action: SettingAction::Memory(|m| m.enabled = !m.enabled),
            },
            SettingRow {
                label: "Memory: semantic search".into(),
                value: yes_no(eff.memory.semantic).into(),
                description: "CPU embeddings (BAAI/bge-small-en-v1.5)".into(),
                action: SettingAction::Memory(|m| m.semantic = !m.semantic),
            },
            SettingRow {
                label: "Memory: capture on compaction".into(),
                value: yes_no(eff.memory.capture.compaction).into(),
                description: "Extract durable facts when compacting".into(),
                action: SettingAction::Memory(|m| m.capture.compaction = !m.capture.compaction),
            },
            SettingRow {
                label: "Memory: capture on close".into(),
                value: yes_no(eff.memory.capture.close).into(),
                description: "Extract durable facts when closing a session".into(),
                action: SettingAction::Memory(|m| m.capture.close = !m.capture.close),
            },
            SettingRow {
                label: "Memory: capture notifications".into(),
                value: yes_no(eff.memory.capture.notify).into(),
                description: "Show status notices when memory updates".into(),
                action: SettingAction::Memory(|m| m.capture.notify = !m.capture.notify),
            },
            SettingRow {
                label: "Predict: ghost text enabled".into(),
                value: yes_no(eff.predict.enabled).into(),
                description: "Inline completion learned from your prompts".into(),
                action: SettingAction::Predict(|p| p.enabled = !p.enabled),
            },
            SettingRow {
                label: "Predict: local language model".into(),
                value: yes_no(eff.predict.model).into(),
                description: "145 MB CPU SLM for next-word suggestions".into(),
                action: SettingAction::Predict(|p| p.model = !p.model),
            },
            SettingRow {
                label: "Predict: next words".into(),
                value: eff.predict.next_words.to_string(),
                description: "0, 1, or 2 words ahead".into(),
                action: SettingAction::Predict(|p| p.next_words = (p.next_words + 1) % 3),
            },
        ],
        _ => vec![
            SettingRow {
                label: "Edit global settings.jsonc".into(),
                value: "~/.config/axome/settings.jsonc".into(),
                description: "Open in $EDITOR".into(),
                action: SettingAction::OpenFile(SettingsFile::Global),
            },
            SettingRow {
                label: "Edit project .axome/settings.jsonc".into(),
                value: ".axome/settings.jsonc".into(),
                description: "Folder overrides in $EDITOR".into(),
                action: SettingAction::OpenFile(SettingsFile::Folder),
            },
            SettingRow {
                label: "Edit custom models.jsonc".into(),
                value: "~/.config/axome/models.jsonc".into(),
                description: "Custom providers & models in $EDITOR".into(),
                action: SettingAction::OpenFile(SettingsFile::Models),
            },
            SettingRow {
                label: "Providers, API Keys & Subscriptions".into(),
                value: "Ctrl+L".into(),
                description: "Manage credentials, OAuth login, usage windows".into(),
                action: SettingAction::Navigate(SettingsSheet::Providers),
            },
            SettingRow {
                label: "Nix Project Environment".into(),
                value: state
                    .nix
                    .as_ref()
                    .and_then(|n| n.selected.as_ref())
                    .map(|r| format!("{} ({})", r.nix_file, r.status.as_str()))
                    .unwrap_or_else(|| "none".into()),
                description: "Select or evaluate flake.nix / shell.nix".into(),
                action: SettingAction::Navigate(SettingsSheet::Nix),
            },
        ],
    }
}

/// Renders the Settings modal body lines.
pub fn render_settings_content(
    modal: &SettingsModal,
    state: &AppState,
    palette: &Palette,
    w: usize,
) -> (String, String, Vec<Line<'static>>) {
    let mut out: Vec<Line<'static>> = Vec::new();
    let tab_spans: Vec<Span<'static>> = SETTINGS_TABS
        .iter()
        .enumerate()
        .map(|(i, label)| {
            if i == modal.tab {
                palette.user_badge(format!(" {label} "))
            } else {
                palette.muted(format!(" {label} "))
            }
        })
        .collect();
    out.push(truncate_line(
        join_spans(tab_spans, Span::raw(" ")),
        w,
        Some("…"),
    ));
    out.push(palette.divider(w));

    if let Some(edit) = modal.edit_prompt.as_ref() {
        out.push(Line::default());
        out.push(Line::from(palette.accent(edit.label.as_str())));
        out.push(Line::from(palette.muted(edit.hint.as_str())));
        out.push(Line::default());
        out.push(palette.surface_line(
            Line::from(format!(" > {}█", edit.value)),
            Surface::Modal,
            w,
        ));
        if edit.target.takes_model() {
            if let Some(cat) = state.catalog.as_ref() {
                out.push(Line::default());
                out.push(Line::from(
                    palette.dim("Available models (type selector or filter prefix):"),
                ));
                for m in matching_models(&cat.models, &edit.value).take(6) {
                    out.push(Line::from(vec![
                        Span::raw("   "),
                        palette.accent_soft(m.selector.as_str()),
                        Span::raw(" "),
                        palette.muted(m.name.as_str()),
                    ]));
                }
            }
        }
        return (
            "Settings".into(),
            "Enter save · Tab autocomplete model · Ctrl+Bksp word · Esc cancel".into(),
            out,
        );
    }

    let rows = rows_for_tab(state, modal.tab, palette.mode);
    let selected = modal.selected.min(rows.len().saturating_sub(1));
    let start = selected.saturating_sub(9);
    let val_col = 28usize.min(w / 2);
    let lbl_col = w.saturating_sub(val_col + 2);

    for (i, row) in rows.iter().enumerate().skip(start).take(11) {
        let is_role = row.label.starts_with('@');
        let left = if is_role {
            palette.role_badge(format!(" {} ", row.label))
        } else {
            palette.bright(row.label.as_str())
        };
        let right = if row.value == "on" {
            palette.ok("● on")
        } else if row.value == "off" {
            palette.muted("○ off")
        } else if row.value.starts_with('(') {
            palette.muted(row.value.as_str())
        } else {
            palette.accent_soft(row.value.as_str())
        };
        let mut line_spans = pad_line(Line::from(left), lbl_col).spans;
        line_spans.push(Span::raw("  "));
        line_spans.extend(truncate_line(Line::from(right), val_col, Some("…")).spans);
        let line = Line::from(line_spans);
        if i == selected {
            out.push(palette.selected_line(line, w));
        } else {
            out.push(line);
        }
    }

    if let Some(active) = rows.get(selected) {
        out.push(Line::default());
        out.push(Line::from(vec![
            Span::raw("  "),
            palette.dim(active.description.as_str()),
        ]));
    }

    let hint = if modal.tab == 0 {
        "Enter toggle/edit · d clear role · Tab/←→ section · Esc close"
    } else {
        "Enter toggle/edit · Tab/←→ section · Esc close"
    };
    ("Settings".into(), hint.into(), out)
}

fn next_thinking(cur: ChatThinking) -> ChatThinking {
    match cur {
        ChatThinking::Off => ChatThinking::Minimal,
        ChatThinking::Minimal => ChatThinking::Low,
        ChatThinking::Low => ChatThinking::Medium,
        ChatThinking::Medium => ChatThinking::High,
        ChatThinking::High => ChatThinking::Xhigh,
        ChatThinking::Xhigh => ChatThinking::Max,
        ChatThinking::Max => ChatThinking::Off,
    }
}

fn yes_no(v: bool) -> &'static str {
    if v {
        "on"
    } else {
        "off"
    }
}

fn next_queue_mode(m: AxoQueueMode) -> AxoQueueMode {
    match m {
        AxoQueueMode::All => AxoQueueMode::OneAtATime,
        AxoQueueMode::OneAtATime => AxoQueueMode::All,
    }
}

fn queue_label(m: AxoQueueMode) -> &'static str {
    match m {
        AxoQueueMode::All => "all",
        AxoQueueMode::OneAtATime => "one-at-a-time",
    }
}
