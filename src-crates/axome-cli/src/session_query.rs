//! Session search DSL mirroring desktop Axome's `query.ts`, shared by the
//! Sessions picker and `/resume` completion.

use axome_protocol::session::IndexedSession;
use chrono::{DateTime, Duration, Local, NaiveDate, TimeZone};

/// Parsed session filter.
///
/// Operators:
/// - `is:pinned`, `is:archived`
/// - `project:NAME` (substring of the folder path, which includes its basename)
/// - `model:NAME` (substring/exact match against normalized model name)
/// - `when:today|week|month` (local calendar boundaries: today, -6d, -29d)
///
/// Same-kind operators OR together; cross-kind filters AND together.
/// Archived sessions stay hidden unless `is:archived` is explicitly present.
/// Free text uses case-insensitive substring matching across title, last
/// message, session ID, model, and folder.
#[derive(Debug, Default)]
pub struct SessionQuery {
    statuses: Vec<SessionStatusFilter>,
    projects: Vec<String>,
    models: Vec<String>,
    /// Inclusive local-midnight cutoff (ms) of the earliest `when:` operator:
    /// OR-ed date windows all end now, so the widest one decides.
    since_ms: Option<i64>,
    texts: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionStatusFilter {
    Pinned,
    Archived,
}

impl SessionQuery {
    pub fn parse(raw: &str) -> Self {
        Self::parse_at(raw, Local::now())
    }

    /// Parses with `now` fixing the local calendar for `when:` cutoffs.
    fn parse_at(raw: &str, now: DateTime<Local>) -> Self {
        let mut q = Self::default();
        let mut days_back = None::<i64>;
        for tok in split_query_tokens(&raw.to_lowercase()) {
            match tok.split_once(':') {
                Some(("is", "pinned")) => q.statuses.push(SessionStatusFilter::Pinned),
                Some(("is", "archived")) => q.statuses.push(SessionStatusFilter::Archived),
                Some(("project", v)) if !v.is_empty() => q.projects.push(v.to_owned()),
                Some(("model", v)) if !v.is_empty() => q.models.push(v.to_owned()),
                Some(("when", v @ ("today" | "week" | "month"))) => {
                    let days = match v {
                        "today" => 0,
                        "week" => 6,
                        _ => 29,
                    };
                    days_back = Some(days_back.map_or(days, |d| d.max(days)));
                }
                _ => q.texts.push(tok),
            }
        }
        q.since_ms =
            days_back.map(|days| local_midnight_ms(now, now.date_naive() - Duration::days(days)));
        q
    }

    pub fn matches(&self, folder: &str, session: &IndexedSession) -> bool {
        let include_archived = self.statuses.contains(&SessionStatusFilter::Archived);
        if session.archived && !include_archived {
            return false;
        }
        if !self.statuses.is_empty()
            && !self.statuses.iter().any(|st| match st {
                SessionStatusFilter::Pinned => session.pinned,
                SessionStatusFilter::Archived => session.archived,
            })
        {
            return false;
        }
        if !self.projects.is_empty() {
            let lower = folder.to_lowercase();
            if !self.projects.iter().any(|needle| lower.contains(needle)) {
                return false;
            }
        }
        if !self.models.is_empty() {
            let Some(model) = session.model.as_deref() else {
                return false;
            };
            let key = normalize_model_key(model);
            if !self.models.iter().any(|needle| key.contains(needle)) {
                return false;
            }
        }
        if let Some(since_ms) = self.since_ms {
            let updated_ms = session
                .updated_at
                .as_deref()
                .and_then(|iso| DateTime::parse_from_rfc3339(iso).ok())
                .map(|dt| dt.timestamp_millis());
            if !updated_ms.is_some_and(|ms| ms >= since_ms) {
                return false;
            }
        }
        if self.texts.is_empty() {
            return true;
        }
        let hay = format!(
            "{}\n{}\n{}\n{}\n{}",
            session.title.as_deref().unwrap_or(""),
            session
                .last_message
                .as_ref()
                .map(|m| m.text.as_str())
                .unwrap_or(""),
            session.session_id,
            session.model.as_deref().unwrap_or(""),
            folder
        )
        .to_lowercase();
        self.texts.iter().all(|needle| hay.contains(needle))
    }
}

fn split_query_tokens(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in raw.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            c if c.is_whitespace() && !in_quotes => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn normalize_model_key(model: &str) -> String {
    let short = model.rsplit('/').next().unwrap_or(model);
    // Strip trailing `-YYYYMMDD` date suffix (mirrors desktop `modelName`).
    let stripped = match short.rsplit_once('-') {
        Some((head, tail)) if tail.len() == 8 && tail.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => short,
    };
    stripped
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_lowercase()
}

/// Start of `date` in `now`'s zone; a skipped midnight admits everything.
fn local_midnight_ms(now: DateTime<Local>, date: NaiveDate) -> i64 {
    let naive = date.and_hms_opt(0, 0, 0).expect("midnight");
    now.timezone()
        .from_local_datetime(&naive)
        .earliest()
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axome_protocol::session::{LastMessage, MessageRole};

    #[test]
    fn session_search_uses_substring_matching_hides_archived_and_supports_desktop_operators() {
        let now = Local::now();
        let make = |id: &str,
                    title: &str,
                    last: &str,
                    model: Option<&str>,
                    archived: bool,
                    pinned: bool,
                    days_ago: i64| IndexedSession {
            session_id: id.into(),
            title: Some(title.into()),
            icon: None,
            last_message: Some(LastMessage {
                role: MessageRole::User,
                text: last.into(),
            }),
            message_count: Some(4),
            updated_at: Some((now - Duration::days(days_ago)).to_rfc3339()),
            model: model.map(Into::into),
            archived,
            pinned,
        };

        let s_exact = make(
            "s-shake",
            "Fix /shake command",
            "tested elide mode",
            Some("anthropic/claude-opus-4-20250514"),
            false,
            true,
            0,
        );
        // Scattered letters s-h-a-k-e appear across text, but "shake" is NOT a substring.
        let s_scattered = make(
            "s-noise",
            "Setup home audio",
            "check keys everywhere",
            Some("zebes/qwen4-35b"),
            false,
            false,
            10,
        );
        let s_archived = make(
            "s-arch",
            "Old shake attempt",
            "archived experiment",
            Some("anthropic/claude-opus-4-20250514"),
            true,
            false,
            2,
        );
        let parse = |raw: &str| SessionQuery::parse_at(raw, now);

        let q = parse("shake");
        assert!(q.matches("/repo/rust/Axome", &s_exact));
        assert!(!q.matches("/repo/rust/Axome", &s_scattered));
        // Archived stays hidden unless `is:archived` is explicit.
        assert!(!q.matches("/repo/rust/Axome", &s_archived));

        let q_arch = parse("is:archived shake");
        assert!(q_arch.matches("/repo/rust/Axome", &s_archived));
        assert!(!q_arch.matches("/repo/rust/Axome", &s_exact));

        let q_ops = parse("model:claude-opus-4 project:axome when:today");
        assert!(q_ops.matches("/repo/rust/Axome", &s_exact));
        assert!(!q_ops.matches("/repo/rust/Axome", &s_scattered));
        assert!(!q_ops.matches("/repo/other", &s_exact));

        assert!(parse("when:month").matches("/repo/rust/Axome", &s_scattered));
        assert!(!parse("when:week").matches("/repo/rust/Axome", &s_scattered));
        // OR-ed dates admit the widest window, in either order.
        assert!(parse("when:week when:month").matches("/repo/rust/Axome", &s_scattered));
        assert!(parse("when:month when:today").matches("/repo/rust/Axome", &s_scattered));
        // Quoted projects keep spaces; unknown operators are free text.
        assert!(parse("project:\"my repo\"").matches("/home/my repo", &s_exact));
        assert!(!parse("when:year").matches("/repo/rust/Axome", &s_exact));
        assert!(parse("is:pinned is:archived").matches("/repo", &s_archived));
    }

    #[test]
    fn when_cutoffs_are_inclusive_local_midnights() {
        let now = Local
            .with_ymd_and_hms(2026, 3, 20, 15, 0, 0)
            .earliest()
            .unwrap();
        let session = |updated_at| IndexedSession {
            session_id: "s".into(),
            title: None,
            icon: None,
            last_message: None,
            message_count: None,
            updated_at,
            model: None,
            archived: false,
            pinned: false,
        };
        let at = |y, m, d, h, min| {
            let local = Local
                .with_ymd_and_hms(y, m, d, h, min, 0)
                .earliest()
                .unwrap();
            session(Some(local.to_rfc3339()))
        };
        let today = SessionQuery::parse_at("when:today", now);
        assert!(today.matches("", &at(2026, 3, 20, 0, 0)));
        assert!(!today.matches("", &at(2026, 3, 19, 23, 59)));
        let week = SessionQuery::parse_at("when:week", now);
        assert!(week.matches("", &at(2026, 3, 14, 0, 0)));
        assert!(!week.matches("", &at(2026, 3, 13, 23, 59)));
        let month = SessionQuery::parse_at("when:today when:month", now);
        assert!(month.matches("", &at(2026, 2, 19, 0, 0)));
        assert!(!month.matches("", &at(2026, 2, 18, 23, 59)));
        // No timestamp never matches a date filter.
        assert!(!month.matches("", &session(None)));
    }
}
