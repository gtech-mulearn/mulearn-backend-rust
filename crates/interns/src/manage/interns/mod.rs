//! `manage-interns/interns/` and `status/` (Django
//! `manage/interns_views.py`, `manage/serializers.py`): the interns a
//! caller manages, onboarding, edits, deactivation, reassigning, the export
//! and the Excel import.

pub mod import;
pub mod list;
pub mod reassign;
pub mod write;

use chrono::{NaiveDate, NaiveDateTime};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::member::{HOLDS_LEAD_ROLE, Link};

/// `user_role_link` alias `l` joined to `role` alias `r` grants Intern.
pub const HOLDS_INTERN_ROLE: &str = concat!(
    "EXISTS (SELECT 1 FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = m.user_id AND ",
    platform::held_link!("l"),
    " AND r.title COLLATE utf8mb4_bin = 'Intern')"
);

/// The joins every intern row reads.
pub const FROM: &str =
    "FROM user_intern_team_link m JOIN `user` u ON u.id = m.user_id JOIN intern_teams t ON t.id = m.team_id";

/// The `SELECT` of [`Row`].
pub fn select() -> String {
    format!(
        "SELECT m.user_id, u.full_name, u.muid, m.team_id, t.name AS team_name, t.code AS team_code, \
         m.intern_status, m.status_reason, m.join_date, m.end_date, m.is_current, m.exit_reason, m.created_at, \
         ({HOLDS_INTERN_ROLE}) AS has_intern, ({HOLDS_LEAD_ROLE}) AS has_lead {FROM}"
    )
}

/// One membership row as `ManageInternSerializer` shows it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Row {
    /// The intern.
    pub user_id: String,
    full_name: Option<String>,
    /// The intern's μID.
    pub muid: String,
    team_id: String,
    /// The team's name.
    pub team_name: String,
    team_code: String,
    intern_status: String,
    status_reason: Option<String>,
    join_date: NaiveDate,
    end_date: NaiveDate,
    is_current: bool,
    exit_reason: Option<String>,
    created_at: NaiveDateTime,
    has_intern: bool,
    /// Holds Intern Lead through a verified link.
    pub has_lead: bool,
}

/// The intern titles held, Intern first (`intern_roles`).
///
/// ```
/// assert_eq!(interns::manage::interns::roles(true, true), ["Intern", "Intern Lead"]);
/// assert_eq!(interns::manage::interns::roles(false, true), ["Intern Lead"]);
/// assert!(interns::manage::interns::roles(false, false).is_empty());
/// ```
pub fn roles(intern: bool, lead: bool) -> Vec<&'static str> {
    [(intern, "Intern"), (lead, "Intern Lead")].into_iter().filter(|(h, _)| *h).map(|(_, t)| t).collect()
}

/// `tenure_state` of a stint from `join` to `end` on `today`.
///
/// ```
/// use interns::manage::interns::tenure_state;
/// let d = |n| chrono::NaiveDate::from_ymd_opt(2026, 3, n).unwrap();
/// assert_eq!(tenure_state(d(5), d(9), d(4)), "UPCOMING");
/// assert_eq!(tenure_state(d(5), d(9), d(5)), "ACTIVE");
/// assert_eq!(tenure_state(d(5), d(9), d(9)), "ACTIVE");
/// assert_eq!(tenure_state(d(5), d(9), d(10)), "ENDED");
/// ```
pub fn tenure_state(join: NaiveDate, end: NaiveDate, today: NaiveDate) -> &'static str {
    if join > today {
        "UPCOMING"
    } else if end < today {
        "ENDED"
    } else {
        "ACTIVE"
    }
}

/// `{id, name, code}` of a team.
pub fn team(id: &str, name: &str, code: &str) -> Value {
    json!({"id": id, "name": name, "code": code})
}

/// `days_left`: days until the end, never below 0.
///
/// ```
/// let d = |n| chrono::NaiveDate::from_ymd_opt(2026, 3, n).unwrap();
/// assert_eq!(interns::manage::interns::days_left(d(9), d(5)), 4);
/// assert_eq!(interns::manage::interns::days_left(d(5), d(9)), 0);
/// ```
pub fn days_left(end: NaiveDate, today: NaiveDate) -> i64 {
    (end - today).num_days().max(0)
}

impl Row {
    /// The row as JSON on `today` (in India).
    pub fn json(&self, today: NaiveDate) -> Value {
        let tenure = tenure_state(self.join_date, self.end_date, today);
        json!({
            "user": self.user_id,
            "full_name": self.full_name,
            "muid": self.muid,
            "team": team(&self.team_id, &self.team_name, &self.team_code),
            "status": self.intern_status,
            "status_reason": self.status_reason,
            "join_date": self.join_date.to_string(),
            "end_date": self.end_date.to_string(),
            "tenure_state": tenure,
            "days_left": days_left(self.end_date, today),
            "is_current": self.is_current,
            "exit_reason": self.exit_reason,
            "is_lead": self.has_lead,
            "roles": roles(self.has_intern, self.has_lead),
            "created_at": drf_datetime(self.created_at),
        })
    }

    /// The CSV cells of `ManageInternExportAPI`.
    pub fn cells(&self) -> Vec<String> {
        vec![
            self.full_name.clone().unwrap_or_default(),
            self.muid.clone(),
            self.team_name.clone(),
            self.team_code.clone(),
            if self.has_lead { "Yes" } else { "No" }.to_owned(),
            self.intern_status.clone(),
            self.join_date.to_string(),
            self.end_date.to_string(),
            self.created_at.format("%Y-%m-%d %H:%M:%S").to_string(),
        ]
    }
}

/// The current row of `user_id` as JSON (`_serialize(link.id)`), read on
/// `conn` after a write.
///
/// # Errors
/// A failed query.
pub async fn current_json(conn: &mut MySqlConnection, user_id: &str, today: NaiveDate) -> sqlx::Result<Value> {
    let sql = format!("{} WHERE m.user_id = ? AND m.is_current = 1 ORDER BY m.id LIMIT 1", select());
    let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(user_id).fetch_optional(conn).await?;
    Ok(row.map_or(Value::Null, |r| r.json(today)))
}

/// The person's current row, locked with their user row, when the caller
/// manages it (`locked_current_in_scope`); `None` otherwise, and for a
/// suspended or erased account.
///
/// # Errors
/// A failed query.
pub async fn locked_in_scope(
    tx: &mut sqlx::Transaction<'_, sqlx::MySql>,
    scope: &super::Scope,
    user_id: &str,
) -> sqlx::Result<Option<Link>> {
    if !platform::db::lock_user(tx, user_id).await?.is_active() {
        return Ok(None);
    }
    let link = crate::member::current_locked(tx, user_id).await?;
    Ok(link.filter(|l| scope.covers(&l.team_id)))
}

/// `lead_restriction`: a Lead acts on neither another Lead nor themself.
///
/// # Errors
/// A failed query.
pub async fn lead_restriction(
    conn: &mut MySqlConnection,
    scope: &super::Scope,
    link: &Link,
) -> sqlx::Result<Option<&'static str>> {
    if scope.admin {
        return Ok(None);
    }
    let sql = format!("SELECT ({HOLDS_LEAD_ROLE}) FROM user_intern_team_link m WHERE m.id = ?");
    let lead: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(&link.id).fetch_one(conn).await?;
    Ok((link.user_id == scope.actor || lead).then_some("Leads can't change another Lead or themselves."))
}

/// Whether the person has any membership row.
///
/// # Errors
/// A failed query.
pub async fn has_rows(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM user_intern_team_link WHERE user_id = ?)")
        .bind(user_id)
        .fetch_one(conn)
        .await
}
