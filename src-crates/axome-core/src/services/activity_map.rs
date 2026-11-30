//! Project activity read directly from the session cache, independent of refresh jobs.

use axome_protocol::activity_map::{ActivityMapSnapshot, ProjectActivity};
use chrono::{DateTime, FixedOffset, Local, TimeZone};
use rusqlite::Connection;
use std::{collections::BTreeMap, path::Path};

const MAX_RESULTS: usize = 50;
const WINDOW_DAYS: usize = 7;

struct Tally {
    last: DateTime<FixedOffset>,
    daily: [u32; WINDOW_DAYS],
}

pub(crate) fn read(conn: &Connection) -> rusqlite::Result<ActivityMapSnapshot> {
    aggregate(conn, Local::now())
}

fn aggregate<Tz: TimeZone>(
    conn: &Connection,
    now: DateTime<Tz>,
) -> rusqlite::Result<ActivityMapSnapshot> {
    let timezone = now.timezone();
    let today = now.date_naive();
    let mut projects = BTreeMap::new();
    let mut statement = conn.prepare(
        "SELECT folder_path, updated_at FROM indexed_sessions WHERE updated_at IS NOT NULL",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let path = row.get_ref(0)?;
        let stamp = row.get_ref(1)?;
        let (Ok(path), Ok(stamp)) = (path.as_str(), stamp.as_str()) else {
            continue;
        };
        let Ok(time) = DateTime::parse_from_rfc3339(stamp) else {
            continue;
        };
        if !Path::new(path).is_absolute() {
            continue;
        }
        let tally = projects.entry(path.to_owned()).or_insert(Tally {
            last: time,
            daily: [0; WINDOW_DAYS],
        });
        tally.last = tally.last.max(time);
        // Date differences, not elapsed hours: daylight-saving transitions can shorten a day.
        let days_ago = (today - time.with_timezone(&timezone).date_naive()).num_days();
        if (0..WINDOW_DAYS as i64).contains(&days_ago) {
            let day = WINDOW_DAYS - 1 - days_ago as usize;
            tally.daily[day] = tally.daily[day].saturating_add(1);
        }
    }
    let mut projects: Vec<_> = projects.into_iter().collect();
    // Stable sort preserves path order when projects share a last-active time.
    projects.sort_by(|(_, a), (_, b)| b.last.cmp(&a.last));
    Ok(projects
        .into_iter()
        .take(MAX_RESULTS)
        .map(|(path, tally)| ProjectActivity {
            path,
            last_active: tally
                .last
                .to_utc()
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            daily_counts: tally.daily,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::{
        axo::history::HistoryRow, db::DatabaseService, session_index::commit_listing,
    };

    #[test]
    fn uses_local_calendar_days_and_a_stable_top_fifty() {
        let dir = tempfile::tempdir().unwrap();
        let db = DatabaseService::new(dir.path().join("test.db")).unwrap();
        let writer = db.write();
        let make_row = |id: &str, stamp: &str| HistoryRow {
            id: id.into(),
            updated_at: Some(stamp.into()),
            ..Default::default()
        };
        commit_listing(
            writer.conn(),
            "/recent",
            "t1",
            &[
                make_row("old", "2026-11-23T22:59:59Z"),
                make_row("first-day", "2026-11-23T23:00:00Z"),
                make_row("yesterday", "2026-11-29T22:59:59Z"),
                make_row("today", "2026-11-29T23:00:00Z"),
            ],
            None,
        )
        .unwrap();
        commit_listing(
            writer.conn(),
            "/invalid",
            "t1",
            &[make_row("invalid", "not a timestamp")],
            None,
        )
        .unwrap();
        for index in 0..51 {
            commit_listing(
                writer.conn(),
                &format!("/older-{index:02}"),
                "t1",
                &[make_row("same-id", "2026-11-10T10:00:00Z")],
                None,
            )
            .unwrap();
        }
        let now = DateTime::parse_from_rfc3339("2026-11-30T14:30:00+01:00").unwrap();
        let projects = aggregate(db.read().conn(), now).unwrap();
        assert_eq!(projects.len(), 50);
        assert_eq!(projects[0].path, "/recent");
        assert_eq!(projects[0].daily_counts, [1, 0, 0, 0, 0, 1, 1]);
        assert_eq!(projects[0].last_active, "2026-11-29T23:00:00.000Z");
        assert_eq!(projects[1].path, "/older-00");
        assert_eq!(projects[49].path, "/older-48");
        assert_eq!(projects[49].daily_counts, [0; 7]);
    }
}
