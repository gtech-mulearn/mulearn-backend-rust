//! The four engagement rules of Django's `api/push/engine.py`
//! (`_meeting_soon`, `_event_soon`, `_streak_rescue`, `_comeback`), each one
//! set-based query for the whole chunk, and `ROUTES`.
//!
//! Two changes from Django:
//! - EVENT_SOON skips events that are soft-deleted (`deleted_at`),
//!   cancelled or rejected: Django nudged people to attend them.
//! - MEETING_SOON keeps the earliest meeting of a circle in the window,
//!   where Django kept whichever its unordered query returned last.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, Timelike, Utc};
use platform::sql::{Arg, query_as_in};
use serde_json::{Value, json};

use super::super::int;
use super::facts::Facts;
use super::select::{Candidate, Found, Values, comeback_tier, streak_days};
use super::variants::{clock, first_message};

/// The app route of each rule (`ROUTES`); `{id}` is the meeting or event.
pub const ROUTES: [(&str, &str); 4] = [
    ("MEETING_SOON", "/meetings/{id}"),
    ("EVENT_SOON", "/events/{id}"),
    ("STREAK_RESCUE", "/tasks"),
    ("COMEBACK", "/tasks"),
];

/// `rule`'s route with `id` filled in.
pub fn route(rule: &str, id: &str) -> String {
    ROUTES.iter().find(|(r, _)| *r == rule).map_or("", |(_, path)| path).replace("{id}", id)
}

/// A candidate of `rule` with the default version's text; `None` when the
/// rule has no versions.
fn candidate(
    rule: &'static str,
    cfg: &Value,
    urgent: bool,
    values: Values,
    route: String,
    key: String,
) -> Option<Candidate> {
    let message = first_message(rule, cfg, &values, route)?;
    Some(Candidate { rule, weight: int(&cfg["weight"], 0), urgent, message, dedupe_key: key, values })
}

/// Adds `c` to `user`'s candidates.
fn push(out: &mut Found, user: String, c: Option<Candidate>) {
    if let Some(c) = c {
        out.entry(user).or_default().push(c);
    }
}

/// One row of [`meeting_soon`]'s query.
type MeetingRow = (String, String, String, String, NaiveDateTime, String);

/// `_meeting_soon`: members (accepted) of a circle meeting between
/// `lead_minutes_min` and `lead_minutes_max` from `now`.
///
/// # Errors
/// The query fails.
pub async fn meeting_soon(
    conn: &mut sqlx::MySqlConnection,
    users: &[String],
    now: DateTime<Utc>,
    cfg: &Value,
    facts: &Facts,
) -> sqlx::Result<Found> {
    let mut out = Found::new();
    if users.is_empty() {
        return Ok(out);
    }
    let lo = now + Duration::minutes(int(&cfg["lead_minutes_min"], 60));
    let hi = now + Duration::minutes(int(&cfg["lead_minutes_max"], 120));
    let rows: Vec<MeetingRow> = query_as_in(
        "SELECT l.user_id, m.id, m.circle_id, m.title, m.meet_time, c.title FROM circle_meeting_log m \
         JOIN learning_circle c ON c.id = m.circle_id JOIN user_circle_link l ON l.circle_id = m.circle_id \
         WHERE m.meet_time >= ? AND m.meet_time < ? AND l.accepted = 1 AND l.user_id IN ({ids}) \
         ORDER BY m.meet_time, m.id",
        &[Arg::Time(lo.naive_utc()), Arg::Time(hi.naive_utc())],
        users,
    )
    .fetch_all(conn)
    .await?;
    let mut first: HashMap<String, String> = HashMap::new();
    for (user, meeting, circle, title, at, circle_title) in rows {
        if *first.entry(circle).or_insert_with(|| meeting.clone()) != meeting {
            continue;
        }
        let local = at.and_utc().with_timezone(&facts.zone(&user));
        let values =
            Values::from([("circle", json!(circle_title)), ("meeting", json!(title)), ("time", json!(clock(&local)))]);
        let key = format!("MEETING_SOON:{meeting}");
        push(&mut out, user, candidate("MEETING_SOON", cfg, true, values, route("MEETING_SOON", &meeting), key));
    }
    Ok(out)
}

/// `_event_soon`: people interested in an event starting within
/// `lead_hours` of `now`.
///
/// # Errors
/// The query fails.
pub async fn event_soon(
    conn: &mut sqlx::MySqlConnection,
    users: &[String],
    now: DateTime<Utc>,
    cfg: &Value,
    facts: &Facts,
) -> sqlx::Result<Found> {
    let mut out = Found::new();
    if users.is_empty() {
        return Ok(out);
    }
    let hi = now + Duration::hours(int(&cfg["lead_hours"], 24));
    let rows: Vec<(String, String, String, NaiveDateTime)> = query_as_in(
        "SELECT i.user_id, e.id, e.title, e.start_datetime FROM events_interest i JOIN events e ON e.id = i.event_id \
         WHERE e.start_datetime >= ? AND e.start_datetime < ? AND e.deleted_at IS NULL \
         AND e.status NOT IN ('cancelled', 'rejected') AND i.user_id IN ({ids}) ORDER BY e.start_datetime, e.id",
        &[Arg::Time(now.naive_utc()), Arg::Time(hi.naive_utc())],
        users,
    )
    .fetch_all(conn)
    .await?;
    for (user, event, title, starts) in rows {
        let tz = facts.zone(&user);
        let local = starts.and_utc().with_timezone(&tz);
        let day = if local.date_naive() == now.with_timezone(&tz).date_naive() { "today" } else { "tomorrow" };
        let values = Values::from([("event", json!(title)), ("when", json!(format!("{day} at {}", clock(&local))))]);
        let key = format!("EVENT_SOON:{event}");
        push(&mut out, user, candidate("EVENT_SOON", cfg, true, values, route("EVENT_SOON", &event), key));
    }
    Ok(out)
}

/// The users whose local hour is in `[local_hour_start, local_hour_end)`,
/// STREAK_RESCUE's evening window.
pub fn in_window(users: &[String], now: DateTime<Utc>, cfg: &Value, facts: &Facts) -> Vec<String> {
    let (start, end) = (int(&cfg["local_hour_start"], 18), int(&cfg["local_hour_end"], 20));
    let hour = |u: &str| i64::from(now.with_timezone(&facts.zone(u)).hour());
    users.iter().filter(|u| (start..end).contains(&hour(u))).cloned().collect()
}

/// `_streak_rescue`: users in their evening window with a streak of at
/// least `min_streak_days` that ends yesterday and nothing done today.
///
/// # Errors
/// The query fails.
pub async fn streak_rescue(
    conn: &mut sqlx::MySqlConnection,
    users: &[String],
    now: DateTime<Utc>,
    cfg: &Value,
    facts: &Facts,
) -> sqlx::Result<Found> {
    let mut out = Found::new();
    let eligible = in_window(users, now, cfg, facts);
    if eligible.is_empty() {
        return Ok(out);
    }
    let min = int(&cfg["min_streak_days"], 2);
    let since = now - Duration::days(min + 8);
    let rows: Vec<(String, NaiveDateTime)> = query_as_in(
        "SELECT user_id, created_at FROM karma_activity_log WHERE created_at >= ? AND user_id IN ({ids})",
        &[Arg::Time(since.naive_utc())],
        &eligible,
    )
    .fetch_all(conn)
    .await?;
    let mut days: HashMap<String, HashSet<NaiveDate>> = HashMap::new();
    for (user, at) in rows {
        let day = at.and_utc().with_timezone(&facts.zone(&user)).date_naive();
        days.entry(user).or_default().insert(day);
    }
    let none = HashSet::new();
    for user in eligible {
        let today = now.with_timezone(&facts.zone(&user)).date_naive();
        let active = days.get(&user).unwrap_or(&none);
        if active.contains(&today) {
            continue;
        }
        let n = streak_days(active, today);
        if n >= min {
            let values = Values::from([("days", json!(n)), ("days_plus_one", json!(n + 1))]);
            let key = format!("STREAK_RESCUE:{today}");
            push(&mut out, user, candidate("STREAK_RESCUE", cfg, false, values, route("STREAK_RESCUE", ""), key));
        }
    }
    Ok(out)
}

/// Days from `seen` to `now`, with fractions (`total_seconds() / 86400`).
pub fn days_since(now: DateTime<Utc>, seen: DateTime<Utc>) -> f64 {
    (now - seen).num_microseconds().unwrap_or(i64::MAX) as f64 / 86_400e6
}

/// The users away long enough for a comeback tier: `(user, tier, seen)`.
/// A tier of 0 counts as none (Django's `if tier:`).
pub fn away(
    users: &[String],
    now: DateTime<Utc>,
    tiers: &[i64],
    last_seen: &BTreeMap<String, DateTime<Utc>>,
) -> Vec<(String, i64, DateTime<Utc>)> {
    users
        .iter()
        .filter_map(|u| {
            let seen = *last_seen.get(u)?;
            comeback_tier(days_since(now, seen), tiers).filter(|t| *t != 0).map(|t| (u.clone(), t, seen))
        })
        .collect()
}

/// `_comeback`: users away for a tier of `tiers_days`, with the number of
/// active tasks added to their interest groups since they were last seen
/// (one query: each user's own cut-off is a `CASE`).
///
/// # Errors
/// The query fails.
pub async fn comeback(
    conn: &mut sqlx::MySqlConnection,
    users: &[String],
    now: DateTime<Utc>,
    cfg: &Value,
    last_seen: &BTreeMap<String, DateTime<Utc>>,
) -> sqlx::Result<Found> {
    let mut out = Found::new();
    let tiers: Vec<i64> = cfg["tiers_days"].as_array().into_iter().flatten().map(|t| int(t, 0)).collect();
    let away = away(users, now, &tiers, last_seen);
    let Some(oldest) = away.iter().map(|(_, _, seen)| *seen).min() else { return Ok(out) };
    let ids: Vec<&str> = away.iter().map(|(u, _, _)| u.as_str()).collect();
    let cases = vec!["WHEN ? THEN CAST(? AS DATETIME(6))"; away.len()].join(" ");
    let sql = format!(
        "SELECT l.user_id, COUNT(DISTINCT t.id) FROM user_ig_link l JOIN task_list t ON t.ig_id = l.ig_id \
         WHERE t.active = 1 AND t.created_at > ? AND l.user_id IN ({{ids}}) \
         AND t.created_at > CASE l.user_id {cases} END GROUP BY l.user_id"
    );
    let q = query_as_in(&sql, &[Arg::Time(oldest.naive_utc())], &ids);
    let q = away.iter().fold(q, |q, (u, _, seen)| q.bind(u.clone()).bind(seen.naive_utc()));
    let rows: Vec<(String, i64)> = q.fetch_all(conn).await?;
    let counts: HashMap<String, i64> = rows.into_iter().collect();
    for (user, tier, seen) in away {
        let count = counts.get(&user).copied().unwrap_or(0);
        let days = days_since(now, seen).floor() as i64;
        let values = Values::from([("count", json!(count)), ("days", json!(days))]);
        let key = format!("COMEBACK:{tier}:{}", seen.format("%Y%m%d"));
        push(&mut out, user, candidate("COMEBACK", cfg, false, values, route("COMEBACK", ""), key));
    }
    Ok(out)
}

#[cfg(test)]
#[path = "rules_tests.rs"]
mod tests;
