//! The CLI's chat search, shared by the Sessions picker and `/resume`
//! completion. It is a subset of the desktop navigator's grammar
//! (`src/lib/features/inbox/query.ts`): no `host:` (the CLI only lists this
//! machine) and no `is:needs` / `is:working` (it does not track active work).
//! One addition: double quotes keep spaces inside a token (`path:"my repo"`).
//! `session_query.examples.json` holds examples both test suites run.

use axome_protocol::session::ChatRow;
use chrono::{DateTime, Duration, Local, NaiveDate, TimeZone};

/// Parsed session filter.
///
/// Operators:
/// - `is:pinned`, `is:done`
/// - `path:NAME` (substring of the folder path, which includes its basename)
/// - `model:NAME` (exact match against the model's display name, as the
///   desktop shows it, lowercased and without whitespace)
/// - `when:today|week|month` (local calendar boundaries: today, -6d, -29d)
///
/// Same-kind operators OR together; cross-kind filters AND together.
/// An empty query hides Done chats; any typed query searches them too.
/// Free text uses case-insensitive substring matching across title, last
/// message, session ID, model, and folder.
#[derive(Debug, Default)]
pub struct SessionQuery {
    statuses: Vec<SessionStatusFilter>,
    paths: Vec<String>,
    models: Vec<String>,
    /// Inclusive local-midnight cutoff (ms) of the earliest `when:` operator:
    /// OR-ed date windows all end now, so the widest one decides.
    since_ms: Option<i64>,
    texts: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionStatusFilter {
    Pinned,
    Done,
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
                Some(("is", "done")) => q.statuses.push(SessionStatusFilter::Done),
                Some(("path", v)) if !v.is_empty() => q.paths.push(v.to_owned()),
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

    pub fn matches(&self, session: &ChatRow) -> bool {
        if session.done && self.is_empty() {
            return false;
        }
        if !self.statuses.is_empty()
            && !self.statuses.iter().any(|st| match st {
                SessionStatusFilter::Pinned => session.pinned,
                SessionStatusFilter::Done => session.done,
            })
        {
            return false;
        }
        if !self.paths.is_empty() {
            let lower = session.folder_path.to_lowercase();
            if !self.paths.iter().any(|needle| lower.contains(needle)) {
                return false;
            }
        }
        if !self.models.is_empty() {
            let Some(model) = session.model.as_deref() else {
                return false;
            };
            let key = normalize_model_key(model);
            if !self.models.contains(&key) {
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
            session.folder_path
        )
        .to_lowercase();
        self.texts.iter().all(|needle| hay.contains(needle))
    }

    fn is_empty(&self) -> bool {
        self.statuses.is_empty()
            && self.paths.is_empty()
            && self.models.is_empty()
            && self.since_ms.is_none()
            && self.texts.is_empty()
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

    fn row(id: &str, folder: &str, done: bool, updated_at: Option<String>) -> ChatRow {
        ChatRow {
            folder_path: folder.into(),
            unseen_run_id: None,
            last_run: None,
            session_id: id.into(),
            title: None,
            icon: None,
            last_message: None,
            message_count: None,
            updated_at,
            model: None,
            done,
            pinned: false,
        }
    }

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Example {
        id: String,
        title: String,
        last_message: Option<String>,
        model: Option<String>,
        folder: String,
        days_ago: i64,
        pinned: bool,
        done: bool,
    }

    #[derive(serde::Deserialize)]
    struct Case {
        query: String,
        ids: Vec<String>,
    }

    #[derive(serde::Deserialize)]
    struct Examples {
        rows: Vec<Example>,
        queries: Vec<Case>,
    }

    #[test]
    fn matches_the_examples_shared_with_the_desktop() {
        let examples: Examples =
            serde_json::from_str(include_str!("session_query.examples.json")).unwrap();
        let local = |date: NaiveDate, hour| {
            Local
                .from_local_datetime(&date.and_hms_opt(hour, 0, 0).unwrap())
                .earliest()
                .unwrap()
        };
        let now = local(NaiveDate::from_ymd_opt(2026, 11, 27).unwrap(), 18);
        let rows: Vec<ChatRow> = examples
            .rows
            .into_iter()
            .map(|ex| ChatRow {
                title: Some(ex.title),
                last_message: ex.last_message.map(|text| LastMessage {
                    role: MessageRole::User,
                    text,
                }),
                model: ex.model,
                pinned: ex.pinned,
                ..row(
                    &ex.id,
                    &ex.folder,
                    ex.done,
                    Some(local(now.date_naive() - Duration::days(ex.days_ago), 12).to_rfc3339()),
                )
            })
            .collect();
        for case in examples.queries {
            let query = SessionQuery::parse_at(&case.query, now);
            let ids: Vec<_> = rows
                .iter()
                .filter(|row| query.matches(row))
                .map(|row| row.session_id.as_str())
                .collect();
            assert_eq!(ids, case.ids, "query {:?}", case.query);
        }
    }

    #[test]
    fn empty_query_hides_done_and_quotes_keep_spaces() {
        let done = row("done", "/home/my repo", true, None);
        let open = row("open", "/home/my repo", false, None);
        let empty = SessionQuery::parse("");
        assert!(!empty.matches(&done) && empty.matches(&open));
        let quoted = SessionQuery::parse("path:\"my repo\"");
        assert!(quoted.matches(&done) && quoted.matches(&open));
    }

    #[test]
    fn when_cutoffs_are_inclusive_local_midnights() {
        let now = Local
            .with_ymd_and_hms(2026, 3, 20, 15, 0, 0)
            .earliest()
            .unwrap();
        let session = |updated_at| row("s", "/repo/rust/Axome", false, updated_at);
        let at = |y, m, d, h, min| {
            let local = Local
                .with_ymd_and_hms(y, m, d, h, min, 0)
                .earliest()
                .unwrap();
            session(Some(local.to_rfc3339()))
        };
        let today = SessionQuery::parse_at("when:today", now);
        assert!(today.matches(&at(2026, 3, 20, 0, 0)));
        assert!(!today.matches(&at(2026, 3, 19, 23, 59)));
        let week = SessionQuery::parse_at("when:week", now);
        assert!(week.matches(&at(2026, 3, 14, 0, 0)));
        assert!(!week.matches(&at(2026, 3, 13, 23, 59)));
        let month = SessionQuery::parse_at("when:today when:month", now);
        assert!(month.matches(&at(2026, 2, 19, 0, 0)));
        assert!(!month.matches(&at(2026, 2, 18, 23, 59)));
        // No timestamp never matches a date filter.
        assert!(!month.matches(&session(None)));
    }
}
