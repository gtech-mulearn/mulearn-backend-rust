//! Who is an intern now, and in which team (Django `utils/intern_permissions.py`
//! `current_membership`, `tenure_state`, `working_membership_error`,
//! `covering_membership`, `inactive_by_choice`, `timesheet_gate`,
//! `caller_team_id`).
//!
//! A membership row (`user_intern_team_link`) is one stint in a team; the
//! current one has `is_current = 1`. Only verified, active, unrevoked Intern
//! and Intern Lead links count (F-Q3, W4-INT-7). Tenure dates compare with
//! the date in India.

use chrono::NaiveDate;
use sqlx::MySqlConnection;

use crate::model::{self, INACTIVE, NOT_ACTIVE};

/// `user_role_link` alias `l` joined to `role` alias `r` grants the Intern
/// or Intern Lead role (exact titles; the collation folds case).
pub const HOLDS_MEMBER_ROLE: &str = concat!(
    "EXISTS (SELECT 1 FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = m.user_id AND ",
    platform::held_link!("l"),
    " AND r.title COLLATE utf8mb4_bin IN ('Intern', 'Intern Lead'))"
);

/// [`HOLDS_MEMBER_ROLE`] for Intern Lead alone.
pub const HOLDS_LEAD_ROLE: &str = concat!(
    "EXISTS (SELECT 1 FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = m.user_id AND ",
    platform::held_link!("l"),
    " AND r.title COLLATE utf8mb4_bin = 'Intern Lead')"
);

/// The membership columns [`Link`] reads, through alias `m`.
pub const LINK_COLUMNS: &str = "m.id, m.user_id, m.team_id, m.intern_status, m.previous_intern_status, m.status_reason, m.exit_reason, \
     m.join_date, m.end_date";

/// One membership row.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Link {
    /// `user_intern_team_link.id`.
    pub id: String,
    /// The intern.
    pub user_id: String,
    /// The team of the stint.
    pub team_id: String,
    /// `ACTIVE`, `AT_RISK`, `ON_LEAVE` or `INACTIVE`.
    pub intern_status: String,
    /// The status to restore when approved leave ends.
    pub previous_intern_status: Option<String>,
    /// Why the status was set.
    pub status_reason: Option<String>,
    /// Why the stint ended.
    pub exit_reason: Option<String>,
    /// First day.
    pub join_date: NaiveDate,
    /// Planned (current row) or actual (ended row) last day.
    pub end_date: NaiveDate,
}

/// Where today falls in a tenure (`tenure_state`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tenure {
    /// Before the join date.
    Upcoming,
    /// Inside the tenure.
    Active,
    /// After the end date.
    Ended,
}

impl Link {
    /// `tenure_state(link, today)`.
    ///
    /// ```
    /// use interns::member::{Link, Tenure};
    /// let d = |n| chrono::NaiveDate::from_ymd_opt(2026, 3, n).unwrap();
    /// let link = Link { id: "l".into(), user_id: "u".into(), team_id: "t".into(), intern_status: "ACTIVE".into(),
    ///     previous_intern_status: None, status_reason: None, exit_reason: None, join_date: d(5), end_date: d(9) };
    /// assert_eq!(link.tenure(d(4)), Tenure::Upcoming);
    /// assert_eq!(link.tenure(d(5)), Tenure::Active);
    /// assert_eq!(link.tenure(d(9)), Tenure::Active);
    /// assert_eq!(link.tenure(d(10)), Tenure::Ended);
    /// ```
    pub fn tenure(&self, today: NaiveDate) -> Tenure {
        if self.join_date > today {
            Tenure::Upcoming
        } else if self.end_date < today {
            Tenure::Ended
        } else {
            Tenure::Active
        }
    }
}

/// `working_membership_error`: why the holder of current row `link` may not
/// submit timesheets, leave or reviews today, or `None`.
pub fn working_error(link: Option<&Link>, today: NaiveDate) -> Option<String> {
    let Some(link) = link else { return Some(NOT_ACTIVE.to_owned()) };
    match link.tenure(today) {
        Tenure::Upcoming => Some(format!("Your internship starts on {}.", model::day(link.join_date))),
        Tenure::Ended => Some(format!("Your internship ended on {}.", model::day(link.end_date))),
        Tenure::Active if link.intern_status == INACTIVE => Some(NOT_ACTIVE.to_owned()),
        Tenure::Active => None,
    }
}

/// The user's current row (`current_membership(user_id)`), the first by id.
///
/// # Errors
/// A failed query.
pub async fn current(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<Option<Link>> {
    let sql = format!(
        "SELECT {LINK_COLUMNS} FROM user_intern_team_link m WHERE m.user_id = ? AND m.is_current = 1 ORDER BY m.id LIMIT 1"
    );
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(user_id).fetch_optional(conn).await
}

/// The user's current row, every membership row of theirs locked
/// (`current_membership(lock=True)` after `lock_users`). The caller holds
/// the user's row lock.
///
/// # Errors
/// A failed query.
pub async fn current_locked(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<Option<Link>> {
    sqlx::query("SELECT id FROM user_intern_team_link WHERE user_id = ? ORDER BY id FOR UPDATE")
        .bind(user_id)
        .fetch_all(&mut *conn)
        .await?;
    current(conn, user_id).await
}

/// The stint whose tenure covers `day` (`covering_membership`): the latest
/// if two do, as on a reassign day. Returns its team.
///
/// # Errors
/// A failed query.
pub async fn covering_team(conn: &mut MySqlConnection, user_id: &str, day: NaiveDate) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(
        "SELECT team_id FROM user_intern_team_link WHERE user_id = ? AND join_date <= ? AND end_date >= ? \
         ORDER BY join_date DESC, is_current DESC, created_at DESC, id LIMIT 1",
    )
    .bind(user_id)
    .bind(day)
    .bind(day)
    .fetch_optional(conn)
    .await
}

/// `inactive_by_choice`: a current INACTIVE row a Lead or Admin marked so (or
/// that was INACTIVE when its tenure ended), not one the tenure end made so.
///
/// # Errors
/// A failed query.
pub async fn inactive_by_choice(conn: &mut MySqlConnection, link: &Link, today: NaiveDate) -> sqlx::Result<bool> {
    if link.intern_status != INACTIVE {
        return Ok(false);
    }
    if link.tenure(today) != Tenure::Ended {
        return Ok(true);
    }
    let olds: Vec<(Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT JSON_UNQUOTE(JSON_EXTRACT(old_data, '$.end_date')), JSON_UNQUOTE(JSON_EXTRACT(old_data, '$.status')) \
         FROM intern_history WHERE entity_id = ? AND action = 'TENURE_ENDED' ORDER BY created_at, id",
    )
    .bind(&link.id)
    .fetch_all(conn)
    .await?;
    let end = link.end_date.to_string();
    Ok(olds
        .into_iter()
        .find(|(e, _)| e.as_deref() == Some(end.as_str()))
        .is_none_or(|(_, s)| s.as_deref() == Some(INACTIVE)))
}

/// `timesheet_gate`: the team a timesheet for `day` belongs to, or why the
/// holder of current row `link` may not write it.
///
/// # Errors
/// A failed query.
pub async fn timesheet_gate(
    conn: &mut MySqlConnection,
    link: Option<&Link>,
    day: NaiveDate,
    today: NaiveDate,
) -> sqlx::Result<Result<String, String>> {
    let Some(link) = link else { return Ok(Err(NOT_ACTIVE.to_owned())) };
    if link.tenure(today) == Tenure::Upcoming {
        return Ok(Err(format!("Your internship starts on {}.", model::day(link.join_date))));
    }
    if inactive_by_choice(conn, link, today).await? {
        return Ok(Err(NOT_ACTIVE.to_owned()));
    }
    Ok(match covering_team(conn, &link.user_id, day).await? {
        Some(team) => Ok(team),
        None if day < link.join_date => Err("You weren't in the program on that date.".to_owned()),
        None => Err(format!("Your internship ended on {}.", model::day(link.end_date))),
    })
}

/// The caller's working membership: a current row inside its tenure, not
/// INACTIVE, held through a member role link. Returns its team.
///
/// # Errors
/// A failed query.
pub async fn working_team(conn: &mut MySqlConnection, user_id: &str, today: NaiveDate) -> sqlx::Result<Option<String>> {
    team_where(conn, user_id, today, HOLDS_MEMBER_ROLE).await
}

/// `caller_team_id`: the team a Lead manages, while their current row is
/// inside its tenure, not INACTIVE, and they hold Intern Lead (computed once
/// per request, W4-INT-25).
///
/// # Errors
/// A failed query.
pub async fn lead_team(conn: &mut MySqlConnection, user_id: &str, today: NaiveDate) -> sqlx::Result<Option<String>> {
    team_where(conn, user_id, today, HOLDS_LEAD_ROLE).await
}

async fn team_where(
    conn: &mut MySqlConnection,
    user_id: &str,
    today: NaiveDate,
    holds: &str,
) -> sqlx::Result<Option<String>> {
    let sql = format!(
        "SELECT m.team_id FROM user_intern_team_link m WHERE m.user_id = ? AND m.is_current = 1 \
         AND m.join_date <= ? AND m.end_date >= ? AND m.intern_status <> 'INACTIVE' AND {holds} ORDER BY m.id LIMIT 1"
    );
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(user_id).bind(today).bind(today).fetch_optional(conn).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(status: &str) -> Link {
        let d = |n| NaiveDate::from_ymd_opt(2026, 3, n).unwrap();
        Link {
            id: "l".into(),
            user_id: "u".into(),
            team_id: "t".into(),
            intern_status: status.into(),
            previous_intern_status: None,
            status_reason: None,
            exit_reason: None,
            join_date: d(5),
            end_date: d(9),
        }
    }

    #[test]
    fn working_errors_follow_django() {
        let d = |n| NaiveDate::from_ymd_opt(2026, 3, n).unwrap();
        assert_eq!(working_error(None, d(6)).unwrap(), "Not an active intern.");
        assert_eq!(working_error(Some(&link("ACTIVE")), d(4)).unwrap(), "Your internship starts on 05 Mar 2026.");
        assert_eq!(working_error(Some(&link("ACTIVE")), d(10)).unwrap(), "Your internship ended on 09 Mar 2026.");
        assert_eq!(working_error(Some(&link("INACTIVE")), d(6)).unwrap(), "Not an active intern.");
        assert_eq!(working_error(Some(&link("ON_LEAVE")), d(6)), None);
        assert_eq!(working_error(Some(&link("AT_RISK")), d(9)), None);
    }

    #[test]
    fn role_predicates_compare_titles_exactly() {
        assert!(HOLDS_MEMBER_ROLE.contains("COLLATE utf8mb4_bin IN ('Intern', 'Intern Lead')"));
        assert!(HOLDS_LEAD_ROLE.contains("= 'Intern Lead'") && HOLDS_LEAD_ROLE.contains("l.verified = 1"));
    }
}
