//! Who did not submit (Django `manage/reviews/missing.py`): daily
//! timesheets and monthly reviews. The routes are [`routes`].
//!
//! Every membership row, current or ended, counts for its tenure; each
//! check is per person, under the row that started last. Leave hides
//! nobody: each entry says whether approved leave covers the day, or how
//! many approved leave days fall in the month. Working from home is not
//! leave (F-Q7, W4-INT-20). The rows, submissions and leave are read in one
//! query each, whatever the range.

pub mod routes;

use std::collections::{HashMap, HashSet};
use std::hash::BuildHasher;

use chrono::NaiveDate;
use platform::sql::{Arg, fetch_in};
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::Scope;
use crate::reviews::window::{Window, overlap_days};

/// One membership row with its person and team.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Stint {
    /// The person.
    pub user_id: String,
    /// Their name.
    pub full_name: Option<String>,
    /// Their μID.
    pub muid: String,
    /// The team.
    pub team_id: String,
    /// Its name.
    pub team_name: String,
    /// Its code.
    pub team_code: String,
    /// `intern_status`.
    pub intern_status: String,
    /// The tenure's first day.
    pub join_date: NaiveDate,
    /// Its last day.
    pub end_date: NaiveDate,
    /// `is_current`.
    pub is_current: bool,
}

impl Stint {
    /// `person(row)`.
    pub fn person(&self) -> Value {
        json!({
            "user": self.user_id,
            "full_name": self.full_name,
            "muid": self.muid,
            "team": {"id": self.team_id, "name": self.team_name, "code": self.team_code},
            "status": self.intern_status,
        })
    }

    /// The name key the lists sort on (`(full_name or '').lower()`).
    pub fn name_key(&self) -> String {
        self.full_name.as_deref().unwrap_or("").to_lowercase()
    }
}

/// The rows a report reads and the team it is limited to.
#[derive(Debug, Clone, Default)]
pub struct Scoped {
    /// Every row of each person who has a row in scope over the range.
    pub rows: Vec<Stint>,
    /// The team results are limited to (`None`: every team).
    pub team: Option<String>,
}

const STINTS: &str = "SELECT m.user_id, u.full_name, u.muid, m.team_id, tm.name AS team_name, tm.code AS team_code, \
     m.intern_status, m.join_date, m.end_date, COALESCE(m.is_current, 0) = 1 AS is_current \
     FROM user_intern_team_link m JOIN `user` u ON u.id = m.user_id JOIN intern_teams tm ON tm.id = m.team_id \
     WHERE m.join_date <= ? AND m.end_date >= ?";

/// `scoped_rows`: an Admin's `team_id` (or every team), a Lead's own team
/// (nothing when they lead none).
///
/// # Errors
/// A failed query.
pub async fn scoped(
    pool: &MySqlPool,
    scope: &Scope,
    team: Option<String>,
    (start, end): (NaiveDate, NaiveDate),
) -> sqlx::Result<Scoped> {
    let team = if scope.admin { team.filter(|t| !t.is_empty()) } else { scope.team.clone() };
    if !scope.admin && team.is_none() {
        return Ok(Scoped::default());
    }
    let mut sql = STINTS.to_owned();
    let mut args = vec![Arg::Date(end), Arg::Date(start)];
    if let Some(t) = &team {
        sql.push_str(
            " AND m.user_id IN (SELECT s.user_id FROM user_intern_team_link s WHERE s.team_id = ? AND s.join_date <= ? \
             AND s.end_date >= ?)",
        );
        args.extend([Arg::Str(t.clone()), Arg::Date(end), Arg::Date(start)]);
    }
    sql.push_str(" ORDER BY m.id");
    let rows =
        platform::bind_args!(sqlx::query_as::<_, Stint>(sqlx::AssertSqlSafe(sql)), &args).fetch_all(pool).await?;
    Ok(Scoped { rows, team })
}

/// `_row_for`: per person, in first-seen order, the row overlapping
/// `from..to` that started last (a current row wins a tie).
///
/// ```
/// use interns::manage::missing::{Stint, row_for};
/// let d = |n| chrono::NaiveDate::from_ymd_opt(2026, 1, n).unwrap();
/// let s = |team: &str, join, end, current| Stint {
///     user_id: "u".into(), full_name: None, muid: "m".into(), team_id: team.into(), team_name: team.into(),
///     team_code: team.into(), intern_status: "ACTIVE".into(), join_date: d(join), end_date: d(end), is_current: current,
/// };
/// let rows = [s("old", 1, 10, false), s("new", 10, 31, true)];
/// assert_eq!(row_for(&rows, d(10), d(10))[0].team_id, "new");
/// assert_eq!(row_for(&rows, d(5), d(5))[0].team_id, "old");
/// assert!(row_for(&rows[..1], d(11), d(12)).is_empty());
/// ```
pub fn row_for(rows: &[Stint], from: NaiveDate, to: NaiveDate) -> Vec<&Stint> {
    let mut order: Vec<&str> = Vec::new();
    let mut best: HashMap<&str, &Stint> = HashMap::new();
    for row in rows.iter().filter(|r| r.join_date <= to && r.end_date >= from) {
        match best.get(row.user_id.as_str()) {
            None => {
                order.push(&row.user_id);
                best.insert(&row.user_id, row);
            }
            Some(cur) if (row.join_date, row.is_current) > (cur.join_date, cur.is_current) => {
                best.insert(&row.user_id, row);
            }
            Some(_) => {}
        }
    }
    order.into_iter().filter_map(|u| best.get(u).copied()).collect()
}

/// Approved leave by person: `(start, end, leave_type)`, working from home
/// left out.
pub type Leave = HashMap<String, Vec<(NaiveDate, NaiveDate, String)>>;

async fn leave(pool: &MySqlPool, users: &[&str], (start, end): (NaiveDate, NaiveDate)) -> sqlx::Result<Leave> {
    let sql = "SELECT user_id, start_date, end_date, leave_type FROM intern_leave_request WHERE status = 'APPROVED' \
               AND leave_type <> 'WFH' AND start_date <= ? AND end_date >= ? AND user_id IN ({ids})";
    let rows: Vec<(String, NaiveDate, NaiveDate, String)> =
        fetch_in(pool, sql, &[Arg::Date(end), Arg::Date(start)], users).await?;
    let mut out = Leave::new();
    for (u, s, e, k) in rows {
        out.entry(u).or_default().push((s, e, k));
    }
    Ok(out)
}

fn users(rows: &[Stint]) -> Vec<&str> {
    let set: HashSet<&str> = rows.iter().map(|r| r.user_id.as_str()).collect();
    let mut v: Vec<&str> = set.into_iter().collect();
    v.sort_unstable();
    v
}

/// One missing day: the day, the row it is filed under, the leave type
/// covering it.
pub type Day<'a> = (NaiveDate, &'a Stint, Option<String>);

/// `daily_missing` over the read rows (pure).
///
/// ```
/// use interns::manage::missing::{Stint, Leave, missing_days};
/// let d = |n| chrono::NaiveDate::from_ymd_opt(2026, 1, n).unwrap();
/// let row = Stint { user_id: "u".into(), full_name: None, muid: "m".into(), team_id: "t".into(), team_name: "T".into(),
///     team_code: "T".into(), intern_status: "ACTIVE".into(), join_date: d(1), end_date: d(31), is_current: true };
/// let rows = [row];
/// let done: std::collections::HashSet<_> = [("u".to_owned(), d(2))].into_iter().collect();
/// let leave: Leave = [("u".to_owned(), vec![(d(3), d(3), "SICK".to_owned())])].into_iter().collect();
/// let out = missing_days(&rows, None, &done, &leave, (d(1), d(3)));
/// let got: Vec<_> = out.iter().map(|(day, _, kind)| (*day, kind.clone())).collect();
/// assert_eq!(got, [(d(1), None), (d(3), Some("SICK".into()))]);
/// assert!(missing_days(&rows, Some("other"), &done, &leave, (d(1), d(3))).is_empty());
/// ```
pub fn missing_days<'a, S: BuildHasher>(
    rows: &'a [Stint],
    team: Option<&str>,
    submitted: &HashSet<(String, NaiveDate), S>,
    leave: &Leave,
    (start, end): (NaiveDate, NaiveDate),
) -> Vec<Day<'a>> {
    let mut out = Vec::new();
    for day in start.iter_days().take_while(|d| *d <= end) {
        for row in row_for(rows, day, day) {
            if submitted.contains(&(row.user_id.clone(), day)) || team.is_some_and(|t| row.team_id != t) {
                continue;
            }
            let kind = leave
                .get(&row.user_id)
                .and_then(|l| l.iter().find(|(s, e, _)| *s <= day && day <= *e))
                .map(|l| l.2.clone());
            out.push((day, row, kind));
        }
    }
    out
}

/// `daily_missing`.
///
/// # Errors
/// A failed query.
pub async fn daily(
    pool: &MySqlPool,
    s: &Scoped,
    range: (NaiveDate, NaiveDate),
) -> sqlx::Result<(HashSet<(String, NaiveDate)>, Leave)> {
    let ids = users(&s.rows);
    let sql = "SELECT user_id, entry_date FROM intern_daily_timesheet WHERE entry_date >= ? AND entry_date <= ? AND user_id IN ({ids})";
    let done: Vec<(String, NaiveDate)> = fetch_in(pool, sql, &[Arg::Date(range.0), Arg::Date(range.1)], &ids).await?;
    Ok((done.into_iter().collect(), leave(pool, &ids, range).await?))
}

/// One missing month: the window, the row, the leave days in the month.
pub type Month<'a> = (Window, &'a Stint, i64);

/// `monthly_missing` over the read rows (pure): someone whose every row
/// ends before the window closes is left out.
pub fn missing_months<'a, S: BuildHasher>(
    rows: &'a [Stint],
    team: Option<&str>,
    submitted: &HashSet<(String, i64, i64), S>,
    leave: &Leave,
    windows: &[Window],
) -> Vec<Month<'a>> {
    let mut out = Vec::new();
    for w in windows {
        for row in row_for(rows, w.period_start, w.period_end) {
            if submitted.contains(&(row.user_id.clone(), i64::from(w.year), i64::from(w.month))) {
                continue;
            }
            let on = rows
                .iter()
                .any(|r| r.user_id == row.user_id && r.join_date <= w.closes_on && w.closes_on <= r.end_date);
            if !on || team.is_some_and(|t| row.team_id != t) {
                continue;
            }
            let days = leave
                .get(&row.user_id)
                .map_or(0, |l| l.iter().map(|(s, e, _)| overlap_days((*s, *e), (w.period_start, w.period_end))).sum());
            out.push((*w, row, days));
        }
    }
    out
}

/// `monthly_missing`'s reads: the submitted reviews and the leave.
///
/// # Errors
/// A failed query.
pub async fn monthly(
    pool: &MySqlPool,
    s: &Scoped,
    range: (NaiveDate, NaiveDate),
) -> sqlx::Result<(HashSet<(String, i64, i64)>, Leave)> {
    let ids = users(&s.rows);
    let sql = "SELECT user_id, CAST(year AS SIGNED), CAST(month AS SIGNED) FROM intern_monthly_review \
               WHERE status IN ('PENDING', 'APPROVED') AND period_start >= ? AND period_end <= ? AND user_id IN ({ids})";
    let done: Vec<(String, i64, i64)> = fetch_in(pool, sql, &[Arg::Date(range.0), Arg::Date(range.1)], &ids).await?;
    Ok((done.into_iter().collect(), leave(pool, &ids, range).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reviews::window::for_month;

    fn d(m: u32, n: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, m, n).unwrap()
    }

    fn stint(user: &str, team: &str, (join, end): (NaiveDate, NaiveDate)) -> Stint {
        Stint {
            user_id: user.into(),
            full_name: Some(user.to_uppercase()),
            muid: user.into(),
            team_id: team.into(),
            team_name: team.into(),
            team_code: team.into(),
            intern_status: "ACTIVE".into(),
            join_date: join,
            end_date: end,
            is_current: true,
        }
    }

    #[test]
    fn a_month_is_owed_while_any_row_covers_its_close() {
        let w = for_month(2026, 3);
        let leaver = stint("a", "t", (d(1, 1), d(3, 20)));
        let mover_old = Stint { is_current: false, ..stint("b", "t", (d(1, 1), d(3, 31))) };
        let mover_new = stint("b", "u", (d(4, 1), d(6, 30)));
        let rows = [leaver, mover_old, mover_new];
        let leave: Leave = [("b".to_owned(), vec![(d(3, 30), d(4, 2), "SICK".to_owned())])].into_iter().collect();
        let out = missing_months(&rows, None, &HashSet::new(), &leave, &[w]);
        let got: Vec<_> = out.iter().map(|(_, r, days)| (r.user_id.as_str(), r.team_id.as_str(), *days)).collect();
        assert_eq!(got, [("b", "t", 2)]);
        let done: HashSet<_> = [("b".to_owned(), 2026, 3)].into_iter().collect();
        assert_eq!(missing_months(&rows, None, &done, &leave, &[w]).len(), 0);
        assert_eq!(missing_months(&rows, Some("u"), &HashSet::new(), &leave, &[w]).len(), 0);
        assert_eq!(rows[0].person()["team"], json!({"id": "t", "name": "t", "code": "t"}));
        assert_eq!(rows[0].name_key(), "a");
    }
}
