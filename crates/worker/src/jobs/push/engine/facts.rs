//! Django's `candidates_for` (`api/push/engine.py`): the facts of one chunk
//! (each user's time zone and last visit), every enabled rule, and the
//! engagement history of the users some rule matched. A fixed number of
//! queries whatever the chunk's size.
//!
//! A user's time zone is their active devices' (the most recently seen
//! device's wins, where Django took whichever its unordered query returned
//! first; a device without one counts as `global.default_timezone`), then
//! their preference's when it is set.

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, NaiveDateTime, Timelike, Utc};
use chrono_tz::Tz;
use platform::py::truthy;
use platform::sql::{Arg, query_as_in};
use serde_json::Value;

use super::super::{int, policy};
use super::rules;
use super::select::{Found, History, unopened_streak};

/// What the engine knows about each user of a chunk.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    /// Each user's time zone name, when known.
    pub tz_of: BTreeMap<String, Option<String>>,
    /// Each user's latest `last_seen_at` over their active devices.
    pub last_seen: BTreeMap<String, DateTime<Utc>>,
}

/// One row of the facts query: `(user_id, timezone, seen, src)`, `src` 0
/// for a device group (`seen` its latest visit), 1 for a preference.
pub type FactRow = (String, Option<String>, Option<NaiveDateTime>, i64);

impl Facts {
    /// `user`'s time zone (`policy.zone`: Asia/Kolkata when unknown).
    pub fn zone(&self, user: &str) -> Tz {
        policy::zone(self.tz_of.get(user).and_then(Option::as_deref))
    }

    /// The facts from `rows`, device groups first (most recent first per
    /// user), then preferences; `default_tz` for a device without one.
    pub fn from_rows(rows: Vec<FactRow>, default_tz: Option<&str>) -> Self {
        let mut f = Self::default();
        let set = |tz: Option<String>| tz.filter(|t| !t.is_empty());
        for (user, tz, seen, src) in rows {
            if src == 0 {
                if let Some(seen) = seen.map(|s| s.and_utc()) {
                    let latest = f.last_seen.entry(user.clone()).or_insert(seen);
                    *latest = (*latest).max(seen);
                }
                f.tz_of.entry(user).or_insert_with(|| set(tz).or_else(|| default_tz.map(str::to_owned)));
            } else {
                let tz = set(tz).or_else(|| f.tz_of.get(&user).cloned().flatten());
                f.tz_of.insert(user, tz);
            }
        }
        f
    }

    /// Their facts, in one query.
    ///
    /// # Errors
    /// The query fails.
    pub async fn load(conn: &mut sqlx::MySqlConnection, users: &[String], global: &Value) -> sqlx::Result<Self> {
        if users.is_empty() {
            return Ok(Self::default());
        }
        let ids = platform::sql::marks(users.len());
        let sql = format!(
            "SELECT user_id, timezone, MAX(last_seen_at) AS seen, CAST(0 AS SIGNED) AS src FROM user_push_device \
             WHERE user_id IN ({ids}) AND is_active = 1 GROUP BY user_id, timezone \
             UNION ALL SELECT user_id, timezone, NULL, CAST(1 AS SIGNED) FROM user_push_preference \
             WHERE user_id IN ({ids}) ORDER BY src, user_id, seen DESC, timezone"
        );
        let q = users.iter().chain(users).fold(sqlx::query_as(sqlx::AssertSqlSafe(sql)), |q, u| q.bind(u.clone()));
        let rows: Vec<FactRow> = q.fetch_all(conn).await?;
        Ok(Self::from_rows(rows, global["default_timezone"].as_str()))
    }
}

/// The users whose stable nudge hour ([`policy::nudge_hour`]) is their local
/// hour now: the only ones non-urgent rules (COMEBACK) consider.
pub fn in_slot(users: &[String], now: DateTime<Utc>, global: &Value, facts: &Facts) -> Vec<String> {
    let (start, end) = (int(&global["nudge_window_start"], 10), int(&global["nudge_window_end"], 20));
    users
        .iter()
        .filter(|u| policy::nudge_hour(u, start, end) == i64::from(now.with_timezone(&facts.zone(u)).hour()))
        .cloned()
        .collect()
}

/// The engagement history of `users` over `lookback_days` before `now`.
///
/// # Errors
/// The query fails.
pub async fn history(
    conn: &mut sqlx::MySqlConnection,
    users: &[String],
    now: DateTime<Utc>,
    lookback_days: i64,
) -> sqlx::Result<BTreeMap<String, History>> {
    if users.is_empty() {
        return Ok(BTreeMap::new());
    }
    let since = (now - Duration::days(lookback_days)).naive_utc();
    let rows: Vec<(String, NaiveDateTime, Option<NaiveDateTime>)> = query_as_in(
        "SELECT user_id, created_at, opened_at FROM push_delivery_log WHERE source = 'engagement' \
         AND status = 'sent' AND created_at >= ? AND user_id IN ({ids}) ORDER BY user_id, created_at DESC",
        &[Arg::Time(since)],
        users,
    )
    .fetch_all(conn)
    .await?;
    let mut sent: BTreeMap<String, Vec<(NaiveDateTime, Option<NaiveDateTime>)>> = BTreeMap::new();
    for (user, created, opened) in rows {
        sent.entry(user).or_default().push((created, opened));
    }
    Ok(sent
        .into_iter()
        .map(|(user, rows)| {
            let opened: Vec<Option<NaiveDateTime>> = rows.iter().map(|(_, o)| *o).collect();
            let h = History {
                last_sent_at: rows.first().map(|(c, _)| c.and_utc()),
                unopened_in_a_row: unopened_streak(&opened),
            };
            (user, h)
        })
        .collect())
}

/// Adds `more` to `found`, keeping each user's candidates in rule order.
fn add(found: &mut Found, more: Found) {
    for (user, cands) in more {
        found.entry(user).or_default().extend(cands);
    }
}

/// `candidates_for`: every enabled rule over one chunk, and the history of
/// the users any rule matched.
///
/// # Errors
/// A query fails.
pub async fn candidates_for(
    conn: &mut sqlx::MySqlConnection,
    users: &[String],
    now: DateTime<Utc>,
    config: &Value,
) -> sqlx::Result<(Found, BTreeMap<String, History>)> {
    let (global, rules) = (&config["global"], &config["rules"]);
    let facts = Facts::load(conn, users, global).await?;
    let slot = in_slot(users, now, global, &facts);
    let on = |rule: &str| truthy(&rules[rule]["enabled"]);
    let mut found = Found::new();
    if on("MEETING_SOON") {
        add(&mut found, rules::meeting_soon(conn, users, now, &rules["MEETING_SOON"], &facts).await?);
    }
    if on("EVENT_SOON") {
        add(&mut found, rules::event_soon(conn, users, now, &rules["EVENT_SOON"], &facts).await?);
    }
    if on("STREAK_RESCUE") {
        // Its own evening window instead of the slot.
        add(&mut found, rules::streak_rescue(conn, users, now, &rules["STREAK_RESCUE"], &facts).await?);
    }
    if on("COMEBACK") && !slot.is_empty() {
        add(&mut found, rules::comeback(conn, &slot, now, &rules["COMEBACK"], &facts.last_seen).await?);
    }
    let matched: Vec<String> = found.keys().cloned().collect();
    let history = history(conn, &matched, now, int(&global["fatigue_lookback_days"], 14)).await?;
    Ok((found, history))
}

#[cfg(test)]
#[path = "facts_tests.rs"]
mod tests;
