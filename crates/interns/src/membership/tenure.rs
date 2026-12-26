//! Tenure ends, for the worker's nightly job: the reads and the write of
//! Django's `intern_tenure_end_cron` (mu_celery/intern_cron.py:58-138).
//!
//! A current row of a member (a held Intern or Intern Lead link, W4-INT-7)
//! whose end date has passed in India becomes INACTIVE with its earlier
//! status cleared and one TENURE_ENDED history row, once per (row, end date):
//! a row whose end date was extended ends again when the new date passes.
//! Django wrote the history's `action_by` as NULL into a NOT NULL column, so
//! the first ended row failed the whole run (W4-INT-5); the actor here is
//! the caller's, the system user with role SYSTEM. Django re-read the
//! handled pairs once per row; here one read covers them all.

use chrono::NaiveDate;
use platform::sql::{Arg, execute, fetch_in};
use serde_json::json;
use sqlx::MySqlConnection;

use super::By;
use super::rows::{Record, record_many};
use crate::member::{HOLDS_LEAD_ROLE, HOLDS_MEMBER_ROLE};
use crate::model::{INACTIVE, day};

/// `InternHistoryAction.TENURE_ENDED`.
pub const TENURE_ENDED: &str = "TENURE_ENDED";

/// Membership row `m` already has a TENURE_ENDED history row for its
/// current end date.
const HANDLED: &str = "(EXISTS (SELECT 1 FROM intern_history h WHERE h.entity_id = m.id \
     AND h.action = 'TENURE_ENDED' AND CAST(h.old_data->>'$.end_date' AS DATE) = m.end_date)) = 1";

/// A current row inside its tenure on day `?`, `?` whose person is a
/// working member (`working_members`): not INACTIVE, holding a member role.
///
/// ```
/// let w = interns::membership::tenure::working();
/// assert!(w.starts_with("m.is_current = 1 AND m.join_date <= ? AND m.end_date >= ?"));
/// assert!(w.contains("<> 'INACTIVE'") && w.contains("l.verified = 1"));
/// ```
pub fn working() -> String {
    format!(
        "m.is_current = 1 AND m.join_date <= ? AND m.end_date >= ? AND m.intern_status <> 'INACTIVE' \
         AND {HOLDS_MEMBER_ROLE}"
    )
}

/// One row whose tenure has ended, with what its notice names.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Ended {
    /// `user_intern_team_link.id`.
    pub id: String,
    /// The intern.
    pub user_id: String,
    /// Their team.
    pub team_id: String,
    /// The status before the end.
    pub intern_status: String,
    /// The end date that passed.
    pub end_date: NaiveDate,
    /// The intern's name.
    pub full_name: String,
    /// The intern's μID.
    pub muid: String,
    /// The team's name.
    pub team_name: String,
}

/// Why the row became INACTIVE (`status_reason`, the history's `reason`).
///
/// ```
/// let d = chrono::NaiveDate::from_ymd_opt(2026, 3, 5).unwrap();
/// assert_eq!(interns::membership::tenure::reason(d), "Tenure ended on 05 Mar 2026");
/// ```
pub fn reason(end: NaiveDate) -> String {
    format!("Tenure ended on {}", day(end))
}

/// The rows whose tenure ended before `today` and that are not yet handled
/// for their end date, in id order, read without locks.
///
/// # Errors
/// A failed query.
pub async fn ended(conn: &mut MySqlConnection, today: NaiveDate) -> sqlx::Result<Vec<Ended>> {
    let sql = format!(
        "SELECT m.id, m.user_id, m.team_id, m.intern_status, m.end_date, u.full_name, u.muid, t.name AS team_name \
         FROM user_intern_team_link m JOIN `user` u ON u.id = m.user_id JOIN intern_teams t ON t.id = m.team_id \
         WHERE m.is_current = 1 AND m.end_date < ? AND {HOLDS_MEMBER_ROLE} AND NOT {HANDLED} ORDER BY m.id"
    );
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(today).fetch_all(conn).await
}

/// Locks the rows of `candidates` (in id order) that are still current,
/// still past their end date and still unhandled, and returns those.
///
/// # Errors
/// A failed query.
pub async fn lock(conn: &mut MySqlConnection, candidates: Vec<Ended>, today: NaiveDate) -> sqlx::Result<Vec<Ended>> {
    let ids: Vec<&str> = candidates.iter().map(|e| e.id.as_str()).collect();
    let locked: Vec<(String,)> = fetch_in(
        &mut *conn,
        "SELECT id FROM user_intern_team_link WHERE is_current = 1 AND end_date < ? AND id IN ({ids}) \
         ORDER BY id FOR UPDATE",
        &[Arg::Date(today)],
        &ids,
    )
    .await?;
    let locked: Vec<&str> = locked.iter().map(|(id,)| id.as_str()).collect();
    let sql = format!("SELECT m.id FROM user_intern_team_link m WHERE m.id IN ({{ids}}) AND {HANDLED}");
    let done: Vec<(String,)> = fetch_in(&mut *conn, &sql, &[], &locked).await?;
    let keep: Vec<String> =
        locked.iter().filter(|id| !done.iter().any(|(d,)| d == *id)).map(|id| (*id).to_owned()).collect();
    Ok(candidates.into_iter().filter(|e| keep.contains(&e.id)).collect())
}

/// Ends every row of `rows` (locked by [`lock`]): INACTIVE, earlier status
/// cleared, the reason, `updated_at`; then one TENURE_ENDED history row
/// each, by `by`. Two statements whatever the number of rows.
///
/// # Errors
/// A failed write.
pub async fn end(conn: &mut MySqlConnection, by: &By<'_>, rows: &[Ended]) -> sqlx::Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let reasons: Vec<String> = rows.iter().map(|e| reason(e.end_date)).collect();
    let mut args = Vec::with_capacity(rows.len() * 3 + 2);
    args.push(Arg::Str(INACTIVE.to_owned()));
    for (e, why) in rows.iter().zip(&reasons) {
        args.extend([Arg::Str(e.id.clone()), Arg::Str(why.clone())]);
    }
    args.push(Arg::Time(by.now));
    args.extend(rows.iter().map(|e| Arg::Str(e.id.clone())));
    let sql = format!(
        "UPDATE user_intern_team_link SET intern_status = ?, previous_intern_status = NULL, \
         status_reason = CASE id {} END, updated_at = ? WHERE id IN ({})",
        vec!["WHEN ? THEN ?"; rows.len()].join(" "),
        platform::sql::marks(rows.len())
    );
    execute(conn, sql, args).await?;
    let records: Vec<Record<'_>> = rows
        .iter()
        .zip(&reasons)
        .map(|(e, why)| Record {
            action: TENURE_ENDED,
            link_id: &e.id,
            user_id: &e.user_id,
            team_id: &e.team_id,
            from_team_id: None,
            old: Some(json!({"status": e.intern_status, "end_date": e.end_date.to_string()})),
            new: Some(json!({"status": INACTIVE})),
            reason: Some(why),
        })
        .collect();
    record_many(conn, by, &records).await
}

/// The working Intern Leads of the teams in `team_ids` on `today`, as
/// `(team id, lead id)` pairs.
///
/// # Errors
/// A failed query.
pub async fn leads(
    conn: &mut MySqlConnection,
    team_ids: &[&str],
    today: NaiveDate,
) -> sqlx::Result<Vec<(String, String)>> {
    let sql = format!(
        "SELECT DISTINCT m.team_id, m.user_id FROM user_intern_team_link m WHERE {} AND {HOLDS_LEAD_ROLE} \
         AND m.team_id IN ({{ids}}) ORDER BY m.team_id, m.user_id",
        working()
    );
    fetch_in(conn, &sql, &[Arg::Date(today), Arg::Date(today)], team_ids).await
}
