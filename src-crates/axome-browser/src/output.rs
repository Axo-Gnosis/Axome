use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;

use axo::SessionTools;

use crate::tab::{save_spill_target, ConsoleEntry, DialogEntry, NetworkEntry, TelemetryDelta};

const INLINE_TEXT_CAP_BYTES: usize = 24 * 1024;
const INLINE_TELEMETRY_CAP_BYTES: usize = 4 * 1024;
/// Per-entry cap for the automatic telemetry summary only; explicit `logs`/`network` actions
/// are bounded by the single call budget (`INLINE_TEXT_CAP_BYTES`) instead.
const MAX_TELEMETRY_ENTRY_BYTES: usize = 512;

pub(crate) struct RenderedLines {
    pub inline: String,
    /// Raw unmerged lines in original order when repeats were merged; `None` when nothing merged.
    pub raw: Option<String>,
}

fn format_dialog_line(entry: &DialogEntry) -> String {
    format!("[{} {}] {}", entry.kind, entry.action, entry.message)
}

fn format_console_line(entry: &ConsoleEntry) -> String {
    format!("[{}] {}", entry.level, entry.text)
}

fn format_network_line(entry: &NetworkEntry, fallback: &str) -> String {
    let code = entry
        .status
        .map(|s| s.to_string())
        .or_else(|| entry.failure.clone())
        .unwrap_or_else(|| fallback.to_owned());
    if entry.method.is_empty() {
        format!("[{code}] {}", entry.url)
    } else {
        format!("[{code} {}] {}", entry.method, entry.url)
    }
}

fn dedup_lines<T>(items: &[T], mut render: impl FnMut(&T) -> String) -> Vec<(String, usize)> {
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<(String, usize)> = Vec::new();
    for item in items {
        let line = render(item);
        if let Some(&pos) = index.get(&line) {
            out[pos].1 += 1;
        } else {
            let pos = out.len();
            index.insert(line.clone(), pos);
            out.push((line, 1));
        }
    }
    out
}

fn format_count_prefix(line: &str, count: usize) -> Cow<'_, str> {
    if count > 1 {
        Cow::Owned(format!("(x{count}) {line}"))
    } else {
        Cow::Borrowed(line)
    }
}

fn truncate_utf8(text: &str, max_bytes: usize) -> (Cow<'_, str>, bool) {
    if text.len() <= max_bytes {
        return (Cow::Borrowed(text), false);
    }
    let cut = text.floor_char_boundary(max_bytes);
    (Cow::Owned(format!("{}...", &text[..cut])), true)
}

fn render_log_lines<T>(items: &[T], mut render: impl FnMut(&T) -> String) -> RenderedLines {
    let raw_lines: Vec<String> = items.iter().map(&mut render).collect();
    let deduped = dedup_lines(&raw_lines, Clone::clone);
    let unique = deduped.len();
    let body = deduped
        .into_iter()
        .map(|(line, count)| format_count_prefix(&line, count).into_owned())
        .collect::<Vec<_>>()
        .join("\n");
    if unique < raw_lines.len() {
        let header = format!(
            "{} entries, {unique} unique; repeats merged at first occurrence, original order in the saved file",
            raw_lines.len()
        );
        RenderedLines {
            inline: format!("{header}\n{body}"),
            raw: Some(raw_lines.join("\n")),
        }
    } else {
        RenderedLines {
            inline: body,
            raw: None,
        }
    }
}

pub(crate) fn render_console_logs(entries: &[ConsoleEntry]) -> RenderedLines {
    render_log_lines(entries, format_console_line)
}

pub(crate) fn render_network_logs(entries: &[NetworkEntry]) -> RenderedLines {
    render_log_lines(entries, |entry| format_network_line(entry, "-"))
}

fn render_raw_telemetry(telemetry: &TelemetryDelta) -> String {
    let mut raw = String::new();
    if !telemetry.dialogs.is_empty() {
        raw.push_str("Dialogs:");
        for d in &telemetry.dialogs {
            raw.push_str(&format!("\n- {}", format_dialog_line(d)));
        }
    }
    if !telemetry.console_errors.is_empty() {
        if !raw.is_empty() {
            raw.push_str("\n\n");
        }
        raw.push_str("Console errors:");
        for e in &telemetry.console_errors {
            raw.push_str(&format!("\n- {}", format_console_line(e)));
        }
    }
    if !telemetry.failed_requests.is_empty() {
        if !raw.is_empty() {
            raw.push_str("\n\n");
        }
        raw.push_str("Failed requests:");
        for r in &telemetry.failed_requests {
            raw.push_str(&format!("\n- {}", format_network_line(r, "failed")));
        }
    }
    raw
}

fn append_bounded_section(
    out: &mut String,
    title: &str,
    total: usize,
    entries: Vec<(String, usize)>,
    budget: usize,
) -> bool {
    if entries.is_empty() {
        return false;
    }
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    let unique = entries.len();
    let mut altered = total > unique;
    if total > unique {
        out.push_str(&format!("{title} ({total} total, {unique} unique):"));
    } else {
        out.push_str(&format!("{title}:"));
    }
    let mut omitted = 0usize;
    for (idx, (line, count)) in entries.into_iter().enumerate() {
        let (preview, entry_truncated) = truncate_utf8(&line, MAX_TELEMETRY_ENTRY_BYTES);
        let formatted = format!("\n- {}", format_count_prefix(&preview, count));
        if idx > 0 && out.len() + formatted.len() > budget {
            omitted = unique - idx;
            altered = true;
            break;
        }
        altered |= entry_truncated;
        out.push_str(&formatted);
    }
    if omitted > 0 {
        out.push_str(&format!("\n- ... and {omitted} more unique entries"));
    }
    altered
}

fn render_inline_telemetry(telemetry: &TelemetryDelta) -> (String, bool) {
    if telemetry.is_empty() {
        return (String::new(), false);
    }
    let mut out = String::new();
    let mut altered = false;
    altered |= append_bounded_section(
        &mut out,
        "Dialogs",
        telemetry.dialogs.len(),
        dedup_lines(&telemetry.dialogs, format_dialog_line),
        INLINE_TELEMETRY_CAP_BYTES,
    );
    altered |= append_bounded_section(
        &mut out,
        "Console errors",
        telemetry.console_errors.len(),
        dedup_lines(&telemetry.console_errors, format_console_line),
        INLINE_TELEMETRY_CAP_BYTES,
    );
    altered |= append_bounded_section(
        &mut out,
        "Failed requests",
        telemetry.failed_requests.len(),
        dedup_lines(&telemetry.failed_requests, |r| {
            format_network_line(r, "failed")
        }),
        INLINE_TELEMETRY_CAP_BYTES,
    );
    (out, altered)
}

/// Bounds a browser call's combined step output and telemetry summary once.
///
/// The inline telemetry summary is always kept; step text gets the remaining budget of
/// `INLINE_TEXT_CAP_BYTES`, cut from the front at a char boundary. When step text is cut
/// or any log/telemetry line is merged or shortened, one spill file (`output-*.txt`) is
/// written with the full unmerged step text followed by the raw telemetry.
pub(crate) async fn bound_output(
    inline_steps: &str,
    raw_steps: &str,
    steps_merged: bool,
    telemetry: &TelemetryDelta,
    session_tools: Option<&SessionTools>,
    fallback_dir: &Path,
) -> (String, Option<String>) {
    let (telemetry_inline, telemetry_altered) = render_inline_telemetry(telemetry);
    let step_budget = INLINE_TEXT_CAP_BYTES.saturating_sub(telemetry_inline.len());
    let step_cut = inline_steps.len() > step_budget;
    let step_preview = if step_cut {
        &inline_steps[..inline_steps.floor_char_boundary(step_budget)]
    } else {
        inline_steps
    };

    let needs_spill = step_cut || steps_merged || telemetry_altered;
    let mut full = String::new();
    let spilled_path = if needs_spill {
        let raw_telemetry = render_raw_telemetry(telemetry);
        match (raw_steps.is_empty(), raw_telemetry.is_empty()) {
            (false, false) => {
                full.push_str(raw_steps);
                full.push_str("\n\n");
                full.push_str(&raw_telemetry);
            }
            (false, true) => full.push_str(raw_steps),
            (true, false) => full.push_str(&raw_telemetry),
            (true, true) => {}
        }
        save_spill_target(
            session_tools,
            fallback_dir,
            "output",
            "txt",
            full.as_bytes(),
        )
        .await
    } else {
        None
    };

    let mut out = step_preview.to_owned();
    if needs_spill {
        let notice = match (step_cut, &spilled_path) {
            (true, Some(target)) => format!(
                "[Truncated: {} total bytes. Full output saved to {target}]",
                full.len()
            ),
            (true, None) => format!("[Truncated: {} total bytes]", full.len()),
            (false, Some(target)) => format!(
                "[Truncated/merged: {} total bytes. Full output saved to {target}]",
                full.len()
            ),
            (false, None) => format!("[Truncated/merged: {} total bytes]", full.len()),
        };
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&notice);
    }
    if !telemetry_inline.is_empty() {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&telemetry_inline);
    }

    (out, spilled_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn large_step_keeps_telemetry_inline_and_writes_one_spill_file() {
        let dir = tempfile::tempdir().unwrap();
        let big_step = format!("START-{}END", "s".repeat(INLINE_TEXT_CAP_BYTES + 4096));
        let telemetry = TelemetryDelta {
            console_errors: vec![ConsoleEntry {
                level: "error".into(),
                text: "ReferenceError: missing symbol".into(),
            }],
            failed_requests: vec![NetworkEntry {
                method: "GET".into(),
                url: "http://localhost:5173/api".into(),
                status: Some(500),
                failure: None,
            }],
            dialogs: Vec::new(),
        };

        let (out, spilled) =
            bound_output(&big_step, &big_step, false, &telemetry, None, dir.path()).await;

        let path = spilled.expect("oversized step must spill");
        let files: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(files.len(), 1, "expected exactly one spill file");
        let full = std::fs::read_to_string(&path).unwrap();
        assert!(full.contains(&big_step));
        assert!(full.contains("ReferenceError: missing symbol"));
        assert!(full.contains("[500 GET] http://localhost:5173/api"));

        // Inline order: step preview, then notice, then telemetry summary (always kept).
        let notice_pos = out.find("[Truncated:").expect("truncation notice");
        let console_pos = out
            .find("Console errors:\n- [error] ReferenceError: missing symbol")
            .expect("console summary kept inline");
        let net_pos = out
            .find("Failed requests:\n- [500 GET] http://localhost:5173/api")
            .expect("network summary kept inline");
        assert!(out.starts_with("START-"));
        assert!(!out[..notice_pos].contains("END"));
        assert!(notice_pos < console_pos && console_pos < net_pos);
    }

    #[tokio::test]
    async fn alternating_repeated_errors_merge_inline_and_keep_original_order_in_spill() {
        let dir = tempfile::tempdir().unwrap();
        let mut entries = Vec::new();
        for _ in 0..3 {
            entries.push(ConsoleEntry {
                level: "error".into(),
                text: "alpha failed".into(),
            });
            entries.push(ConsoleEntry {
                level: "error".into(),
                text: "beta failed".into(),
            });
        }

        // Telemetry path
        let telemetry = TelemetryDelta {
            console_errors: entries.clone(),
            ..TelemetryDelta::default()
        };
        let (out, spilled) = bound_output(
            "Clicked @e1",
            "Clicked @e1",
            false,
            &telemetry,
            None,
            dir.path(),
        )
        .await;
        assert!(out.contains("Console errors (6 total, 2 unique):"));
        assert!(out.contains("- (x3) [error] alpha failed"));
        assert!(out.contains("- (x3) [error] beta failed"));
        let path = spilled.expect("merged telemetry must spill raw order");
        let full = std::fs::read_to_string(&path).unwrap();
        let expected_raw = "Console errors:\n\
- [error] alpha failed\n\
- [error] beta failed\n\
- [error] alpha failed\n\
- [error] beta failed\n\
- [error] alpha failed\n\
- [error] beta failed";
        assert!(full.contains(expected_raw), "full spill was:\n{full}");

        // Explicit `logs` action path
        let dir2 = tempfile::tempdir().unwrap();
        let rendered = render_console_logs(&entries);
        let raw = rendered
            .raw
            .as_deref()
            .expect("merged logs must produce raw");
        let (logs_out, logs_spilled) = bound_output(
            &rendered.inline,
            raw,
            true,
            &TelemetryDelta::default(),
            None,
            dir2.path(),
        )
        .await;
        assert!(logs_out.contains(
            "6 entries, 2 unique; repeats merged at first occurrence, original order in the saved file"
        ));
        assert!(logs_out.contains("(x3) [error] alpha failed"));
        assert!(logs_out.contains("(x3) [error] beta failed"));
        let logs_path = logs_spilled.expect("merged logs must spill");
        assert_eq!(
            std::fs::read_to_string(&logs_path).unwrap(),
            "[error] alpha failed\n[error] beta failed\n[error] alpha failed\n[error] beta failed\n[error] alpha failed\n[error] beta failed"
        );
    }
}
