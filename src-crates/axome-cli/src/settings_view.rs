//! Interactive tabbed Settings view (`Alt+,` or Command Palette -> Settings).
//!
//! Edits Axome's global `~/.config/axome/settings.jsonc` live through
//! `axome-core`'s typed settings endpoints (`settings_set_axo`,
//! `settings_set_memory`, `settings_set_predict`), including full Model Roles
//! management (`@default`, `@reason`, `@work`, `@dash`, `@conduct`, `@memory`,
//! plus custom roles).

use axome_protocol::{
    axo_settings::{
        AxoCacheTtl, AxoCacheWarming, AxoQueueMode, AxoSubagentTier, AxoTierOnModelChange,
    },
    chat::ChatThinking,
};
use ratatui::text::{Line, Span};

use crate::state::{thinking_label, AppState};
use crate::theme::{join_spans, pad_line, truncate_line, Palette, Surface, ThemeMode};

/// Built-in Axome model role slots (always shown in order; custom roles follow).
pub const STANDARD_ROLES: &[(&str, &str)] = &[
    (
        "default",
        "Primary fallback model for chats and unset roles",
    ),
    ("reason", "Reasoning/planning modes (/plan, /research)"),
    ("work", "Bundled `task` subagent for implementation work"),
    (
        "dash",
        "Fast exploration (`scout` subagent, grounded fallback)",
    ),
    ("conduct", "Orchestration (`orchestrate` keyword)"),
    ("memory", "Background long-term memory capture writer"),
];

pub const SETTINGS_TABS: &[&str] = &[
    "Models & Roles",
    "Behavior",
    "Tools",
    "Memory & Predict",
    "Files",
];

/// State of the Settings modal.
#[derive(Debug, Clone, Default)]
pub struct SettingsModal {
    pub tab: usize,
    pub selected: usize,
    pub edit_prompt: Option<SettingsEdit>,
}

/// Active inline editor inside Settings (e.g. assigning a model role or editing `plansDir`).
#[derive(Debug, Clone)]
pub struct SettingsEdit {
    pub target: SettingsEditTarget,
    pub label: String,
    pub value: String,
    pub hint: String,
}

#[derive(Debug, Clone)]
pub enum SettingsEditTarget {
    DefaultModel,
    ModelRole(String),
    NewModelRoleName,
    DefaultPersona,
    PlansDir,
    ReadOutlineMinBytes,
}

/// One actionable setting row rendered in the active Settings tab.
#[derive(Debug)]
pub struct SettingRow {
    pub label: String,
    pub value: String,
    pub description: String,
    pub action: SettingAction,
}

#[derive(Debug)]
pub enum SettingAction {
    EditDefaultModel,
    CycleDefaultThinking,
    CycleTierOnModelChange,
    CycleSubagentTier,
    EditRole(String),
    AddCustomRole,
    EditDefaultPersona,
    ToggleTheme,
    ToggleProjectColors,
    ToggleShowImages,
    ToggleGenerateTitles,
    EditPlansDir,
    CycleCacheTtlRoot,
    CycleCacheTtlChild,
    CycleCacheWarming,
    CycleSteeringMode,
    CycleFollowUpMode,
    ToggleExtendedContext,
    ToggleNestedContextFiles,
    ToggleHomeAgentsDir,
    ToggleCodemode,
    ToggleBashBlockToolViews,
    ToggleBashCi,
    EditReadOutlineMinBytes,
    ToggleMemoryEnabled,
    ToggleMemorySemantic,
    ToggleMemoryCaptureCompaction,
    ToggleMemoryCaptureClose,
    ToggleMemoryCaptureNotify,
    TogglePredictEnabled,
    TogglePredictModel,
    CyclePredictNextWords,
    OpenGlobalSettingsFile,
    OpenFolderSettingsFile,
    OpenModelsFile,
    OpenProviders,
    OpenNix,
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
                    action: SettingAction::EditDefaultModel,
                },
                SettingRow {
                    label: "Default reasoning effort".into(),
                    value: thinking_label(axo.default_thinking_level).into(),
                    description: "Fallback when selector omits :effort".into(),
                    action: SettingAction::CycleDefaultThinking,
                },
                SettingRow {
                    label: "Tier after switching model".into(),
                    value: match axo.service_tier.on_model_change {
                        AxoTierOnModelChange::Reset => "reset".into(),
                        AxoTierOnModelChange::Keep => "keep".into(),
                    },
                    description: "Reset or preserve service tier on model switch".into(),
                    action: SettingAction::CycleTierOnModelChange,
                },
                SettingRow {
                    label: "Subagent service tier".into(),
                    value: match axo.subagents.service_tier {
                        AxoSubagentTier::Standard => "standard".into(),
                        AxoSubagentTier::Inherit => "inherit".into(),
                    },
                    description: "Tier for subagents without an explicit suffix".into(),
                    action: SettingAction::CycleSubagentTier,
                },
            ];

            // Standard model roles.
            for (role, desc) in STANDARD_ROLES {
                let assigned = axo
                    .model_roles
                    .get(*role)
                    .cloned()
                    .unwrap_or_else(|| "(inherits @default)".into());
                rows.push(SettingRow {
                    label: format!("@{role}"),
                    value: assigned,
                    description: (*desc).into(),
                    action: SettingAction::EditRole((*role).to_owned()),
                });
            }
            // Custom user roles.
            for (role, selector) in &axo.model_roles {
                if !STANDARD_ROLES.iter().any(|(std_name, _)| std_name == role) {
                    rows.push(SettingRow {
                        label: format!("@{role}"),
                        value: selector.clone(),
                        description: "Custom role (d to clear)".into(),
                        action: SettingAction::EditRole(role.clone()),
                    });
                }
            }
            rows.push(SettingRow {
                label: "+ Add custom model role".into(),
                value: String::new(),
                description: "Create a new @role mapping".into(),
                action: SettingAction::AddCustomRole,
            });
            rows
        }
        1 => vec![
            SettingRow {
                label: "CLI theme".into(),
                value: theme.label().into(),
                description: "Axome warm tokens vs Terminal ANSI colors (transparent bg)".into(),
                action: SettingAction::ToggleTheme,
            },
            SettingRow {
                label: "Project colors".into(),
                value: yes_no(state.project_colors).into(),
                description: "Tint Axome theme accents, logo, stipple & header to active project"
                    .into(),
                action: SettingAction::ToggleProjectColors,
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
                action: SettingAction::ToggleShowImages,
            },
            SettingRow {
                label: "Default persona".into(),
                value: axo
                    .default_agent
                    .clone()
                    .unwrap_or_else(|| "Default".into()),
                description: "Root persona for new chats".into(),
                action: SettingAction::EditDefaultPersona,
            },
            SettingRow {
                label: "Generate chat titles".into(),
                value: yes_no(axo.generate_titles).into(),
                description: "Auto-title & icon after first reply".into(),
                action: SettingAction::ToggleGenerateTitles,
            },
            SettingRow {
                label: "Plans directory".into(),
                value: axo.plans_dir.clone(),
                description: "Where accepted /plan drafts save".into(),
                action: SettingAction::EditPlansDir,
            },
            SettingRow {
                label: "Prompt cache TTL (root)".into(),
                value: match axo.cache_ttl.root {
                    None => "automatic".into(),
                    Some(AxoCacheTtl::Short) => "5m".into(),
                    Some(AxoCacheTtl::Long) => "1h".into(),
                },
                description: "automatic / 5m / 1h".into(),
                action: SettingAction::CycleCacheTtlRoot,
            },
            SettingRow {
                label: "Prompt cache TTL (child)".into(),
                value: match axo.cache_ttl.child {
                    AxoCacheTtl::Short => "5m".into(),
                    AxoCacheTtl::Long => "1h".into(),
                },
                description: "Subagent cache TTL".into(),
                action: SettingAction::CycleCacheTtlChild,
            },
            SettingRow {
                label: "Cache warming".into(),
                value: match axo.cache_warming {
                    AxoCacheWarming::Off => "off".into(),
                    AxoCacheWarming::Streaming => "streaming".into(),
                    AxoCacheWarming::Idle => "idle".into(),
                },
                description: "off / streaming / idle".into(),
                action: SettingAction::CycleCacheWarming,
            },
            SettingRow {
                label: "Steering queue mode".into(),
                value: queue_label(axo.steering_mode).into(),
                description: "Deliver all or one-at-a-time".into(),
                action: SettingAction::CycleSteeringMode,
            },
            SettingRow {
                label: "Follow-up queue mode".into(),
                value: queue_label(axo.follow_up_mode).into(),
                description: "Deliver all or one-at-a-time".into(),
                action: SettingAction::CycleFollowUpMode,
            },
            SettingRow {
                label: "Extended context".into(),
                value: yes_no(axo.extended_context).into(),
                description: "Request extended context window where supported".into(),
                action: SettingAction::ToggleExtendedContext,
            },
            SettingRow {
                label: "Nested context files".into(),
                value: yes_no(axo.nested_context_files).into(),
                description: "Load subdirectory AGENTS.md / CLAUDE.md files".into(),
                action: SettingAction::ToggleNestedContextFiles,
            },
            SettingRow {
                label: "Home agents directory".into(),
                value: yes_no(axo.home_agents_dir).into(),
                description: "Include ~/.agents definitions".into(),
                action: SettingAction::ToggleHomeAgentsDir,
            },
        ],
        2 => vec![
            SettingRow {
                label: "Codemode sandbox".into(),
                value: yes_no(axo.codemode.enabled).into(),
                description: "Offer QuickJS multi-step `codemode` tool".into(),
                action: SettingAction::ToggleCodemode,
            },
            SettingRow {
                label: "Bash: block tool-equivalent views".into(),
                value: yes_no(axo.bash.block_tool_views).into(),
                description: "Nudge agent to use read/grep/find over cat/rg".into(),
                action: SettingAction::ToggleBashBlockToolViews,
            },
            SettingRow {
                label: "Bash: CI mode".into(),
                value: yes_no(axo.bash.ci).into(),
                description: "Set CI=true for non-interactive command behavior".into(),
                action: SettingAction::ToggleBashCi,
            },
            SettingRow {
                label: "Read: outline threshold (bytes)".into(),
                value: axo.read.outline_min_bytes.to_string(),
                description: "0 disables outlines for large files (default 24000)".into(),
                action: SettingAction::EditReadOutlineMinBytes,
            },
        ],
        3 => vec![
            SettingRow {
                label: "Memory: enabled".into(),
                value: yes_no(eff.memory.enabled).into(),
                description: "Long-term Markdown memory bank across sessions".into(),
                action: SettingAction::ToggleMemoryEnabled,
            },
            SettingRow {
                label: "Memory: semantic search".into(),
                value: yes_no(eff.memory.semantic).into(),
                description: "CPU embeddings (BAAI/bge-small-en-v1.5)".into(),
                action: SettingAction::ToggleMemorySemantic,
            },
            SettingRow {
                label: "Memory: capture on compaction".into(),
                value: yes_no(eff.memory.capture.compaction).into(),
                description: "Extract durable facts when compacting".into(),
                action: SettingAction::ToggleMemoryCaptureCompaction,
            },
            SettingRow {
                label: "Memory: capture on close".into(),
                value: yes_no(eff.memory.capture.close).into(),
                description: "Extract durable facts when closing a session".into(),
                action: SettingAction::ToggleMemoryCaptureClose,
            },
            SettingRow {
                label: "Memory: capture notifications".into(),
                value: yes_no(eff.memory.capture.notify).into(),
                description: "Show status notices when memory updates".into(),
                action: SettingAction::ToggleMemoryCaptureNotify,
            },
            SettingRow {
                label: "Predict: ghost text enabled".into(),
                value: yes_no(eff.predict.enabled).into(),
                description: "Inline completion learned from your prompts".into(),
                action: SettingAction::TogglePredictEnabled,
            },
            SettingRow {
                label: "Predict: local language model".into(),
                value: yes_no(eff.predict.model).into(),
                description: "145 MB CPU SLM for next-word suggestions".into(),
                action: SettingAction::TogglePredictModel,
            },
            SettingRow {
                label: "Predict: next words".into(),
                value: eff.predict.next_words.to_string(),
                description: "0, 1, or 2 words ahead".into(),
                action: SettingAction::CyclePredictNextWords,
            },
        ],
        _ => vec![
            SettingRow {
                label: "Edit global settings.jsonc".into(),
                value: "~/.config/axome/settings.jsonc".into(),
                description: "Open in $EDITOR".into(),
                action: SettingAction::OpenGlobalSettingsFile,
            },
            SettingRow {
                label: "Edit project .axome/settings.jsonc".into(),
                value: ".axome/settings.jsonc".into(),
                description: "Folder overrides in $EDITOR".into(),
                action: SettingAction::OpenFolderSettingsFile,
            },
            SettingRow {
                label: "Edit custom models.jsonc".into(),
                value: "~/.config/axome/models.jsonc".into(),
                description: "Custom providers & models in $EDITOR".into(),
                action: SettingAction::OpenModelsFile,
            },
            SettingRow {
                label: "Providers, API Keys & Subscriptions".into(),
                value: "Ctrl+L".into(),
                description: "Manage credentials, OAuth login, usage windows".into(),
                action: SettingAction::OpenProviders,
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
                action: SettingAction::OpenNix,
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
        if matches!(
            edit.target,
            SettingsEditTarget::ModelRole(_) | SettingsEditTarget::DefaultModel
        ) {
            if let Some(cat) = state.catalog.as_ref() {
                out.push(Line::default());
                out.push(Line::from(
                    palette.dim("Available models (type selector or filter prefix):"),
                ));
                let q = edit.value.to_lowercase();
                for m in cat
                    .models
                    .iter()
                    .filter(|m| q.is_empty() || m.selector.to_lowercase().contains(&q))
                    .take(6)
                {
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

pub fn next_thinking(cur: ChatThinking) -> ChatThinking {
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

fn queue_label(m: AxoQueueMode) -> &'static str {
    match m {
        AxoQueueMode::All => "all",
        AxoQueueMode::OneAtATime => "one-at-a-time",
    }
}
