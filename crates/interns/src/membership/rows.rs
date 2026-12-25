//! The row writes behind the membership steps: role links, history rows,
//! membership rows and the locks they run under.

use chrono::NaiveDate;
use platform::permission::role;
use serde_json::Value;
use sqlx::MySqlConnection;

use super::{By, Changed, Error, refused};
use crate::member::Link;
use crate::model::{ACTIVE, INACTIVE};

/// The member titles the user holds through a verified, active, unrevoked link.
pub(super) async fn held(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<Vec<&'static str>> {
    let titles: Vec<String> = sqlx::query_scalar(concat!(
        "SELECT r.title FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ? AND ",
        platform::held_link!("l"),
        " AND r.title IN ('Intern', 'Intern Lead')"
    ))
    .bind(user_id)
    .fetch_all(conn)
    .await?;
    Ok([role::INTERN, role::INTERN_LEAD].into_iter().filter(|t| titles.iter().any(|h| h == t)).collect())
}

/// The id of the role titled exactly `title`.
async fn role_id(conn: &mut MySqlConnection, title: &'static str) -> Result<String, Error> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT id, title FROM role WHERE title = ? ORDER BY id").bind(title).fetch_all(conn).await?;
    match rows.into_iter().find(|(_, t)| t == title) {
        Some((id, _)) => Ok(id),
        None => refused(format!("Role '{title}' does not exist in the system.")),
    }
}

/// `grant_roles`: each title the user does not hold yet, through a link
/// that is verified and active (an existing link is repaired).
pub(super) async fn grant(
    conn: &mut MySqlConnection,
    by: &By<'_>,
    user_id: &str,
    titles: &[&'static str],
    changed: &mut Changed,
) -> Result<(), Error> {
    let have = held(conn, user_id).await?;
    for &title in titles.iter().filter(|t| !have.contains(t)) {
        let role_id = role_id(conn, title).await?;
        let repaired = sqlx::query(
            "UPDATE user_role_link SET verified = 1, is_active = 1, revoked_at = NULL, revoked_by = NULL \
             WHERE user_id = ? AND role_id = ?",
        )
        .bind(user_id)
        .bind(&role_id)
        .execute(&mut *conn)
        .await?;
        if repaired.rows_affected() == 0 {
            sqlx::query(
                "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active, is_primary) \
                 VALUES (?, ?, ?, 1, ?, ?, 1, 0)",
            )
            .bind(uuid::Uuid::new_v4().to_string())
            .bind(user_id)
            .bind(&role_id)
            .bind(by.actor)
            .bind(by.now)
            .execute(&mut *conn)
            .await?;
        }
        changed.grant(title, user_id);
    }
    Ok(())
}

/// `revoke_roles`: deletes every link of `titles`, noting the titles that had one.
pub(super) async fn revoke(
    conn: &mut MySqlConnection,
    user_id: &str,
    titles: &[&'static str],
    changed: &mut Changed,
) -> sqlx::Result<()> {
    for &title in titles {
        let gone = sqlx::query(
            "DELETE l FROM user_role_link l JOIN role r ON r.id = l.role_id \
             WHERE l.user_id = ? AND r.title COLLATE utf8mb4_bin = ?",
        )
        .bind(user_id)
        .bind(title)
        .execute(&mut *conn)
        .await?;
        if gone.rows_affected() > 0 {
            changed.revoke(title, user_id);
        }
    }
    Ok(())
}

/// One history row's changes.
pub(super) struct Entry<'a> {
    /// `InternHistoryAction`.
    pub action: &'static str,
    /// `old_data`.
    pub old: Option<Value>,
    /// `new_data`.
    pub new: Option<Value>,
    /// `reason`.
    pub reason: Option<&'a str>,
}

/// `record_history`: one `intern_history` row about membership `link`.
pub(super) async fn history(conn: &mut MySqlConnection, by: &By<'_>, link: &Link, e: Entry<'_>) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO intern_history (id, entity_type, entity_id, action, user_id, team_id, from_team_id, old_data, \
         new_data, reason, action_by, action_by_role, created_at) \
         VALUES (?, 'MEMBERSHIP', ?, ?, ?, ?, NULL, CAST(? AS JSON), CAST(? AS JSON), ?, ?, ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(&link.id)
    .bind(e.action)
    .bind(&link.user_id)
    .bind(&link.team_id)
    .bind(e.old.map(|v| v.to_string()))
    .bind(e.new.map(|v| v.to_string()))
    .bind(e.reason)
    .bind(by.actor)
    .bind(by.role.as_str())
    .bind(by.now)
    .execute(conn)
    .await?;
    Ok(())
}

/// One history row, for [`record_many`].
pub(super) struct Record<'a> {
    /// `InternHistoryAction`.
    pub action: &'static str,
    /// The membership row (`entity_id`).
    pub link_id: &'a str,
    /// The intern.
    pub user_id: &'a str,
    /// The team the row is about.
    pub team_id: &'a str,
    /// The team left, on a reassign.
    pub from_team_id: Option<&'a str>,
    /// `old_data`.
    pub old: Option<Value>,
    /// `new_data`.
    pub new: Option<Value>,
    /// `reason`.
    pub reason: Option<&'a str>,
}

/// Every row of `records` in one insert.
pub(super) async fn record_many(conn: &mut MySqlConnection, by: &By<'_>, records: &[Record<'_>]) -> sqlx::Result<()> {
    if records.is_empty() {
        return Ok(());
    }
    let sql = format!(
        "INSERT INTO intern_history (id, entity_type, entity_id, action, user_id, team_id, from_team_id, old_data, \
         new_data, reason, action_by, action_by_role, created_at) VALUES {}",
        platform::sql::repeat_row(
            "(?, 'MEMBERSHIP', ?, ?, ?, ?, ?, CAST(? AS JSON), CAST(? AS JSON), ?, ?, ?, ?)",
            records.len()
        )
    );
    let q = records.iter().fold(sqlx::query(sqlx::AssertSqlSafe(sql)), |q, r| {
        q.bind(uuid::Uuid::new_v4().to_string())
            .bind(r.link_id)
            .bind(r.action)
            .bind(r.user_id)
            .bind(r.team_id)
            .bind(r.from_team_id)
            .bind(r.old.as_ref().map(Value::to_string))
            .bind(r.new.as_ref().map(Value::to_string))
            .bind(r.reason)
            .bind(by.actor)
            .bind(by.role.as_str())
            .bind(by.now)
    });
    q.execute(conn).await.map(drop)
}

/// `end_membership`: closes a current row as history (INACTIVE, not current,
/// `exit_reason`, the end date no later than today).
pub(super) async fn end(conn: &mut MySqlConnection, by: &By<'_>, link: &Link, exit_reason: &str) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE user_intern_team_link SET intern_status = ?, is_current = 0, exit_reason = ?, \
         end_date = LEAST(end_date, ?), updated_by = ?, updated_at = ? WHERE id = ?",
    )
    .bind(INACTIVE)
    .bind(exit_reason)
    .bind(by.today())
    .bind(by.actor)
    .bind(by.now)
    .bind(&link.id)
    .execute(conn)
    .await?;
    Ok(())
}

/// `_join_team`: a new current ACTIVE row in `team_id`.
pub(super) async fn join(
    conn: &mut MySqlConnection,
    by: &By<'_>,
    user_id: &str,
    team_id: &str,
    (join_date, end_date): (NaiveDate, NaiveDate),
) -> sqlx::Result<Link> {
    let link = Link {
        id: uuid::Uuid::new_v4().to_string(),
        user_id: user_id.to_owned(),
        team_id: team_id.to_owned(),
        intern_status: ACTIVE.to_owned(),
        previous_intern_status: None,
        status_reason: None,
        exit_reason: None,
        join_date,
        end_date,
    };
    sqlx::query(
        "INSERT INTO user_intern_team_link (id, user_id, team_id, intern_status, previous_intern_status, status_reason, \
         exit_reason, is_current, join_date, end_date, created_by, created_at, updated_by, updated_at) \
         VALUES (?, ?, ?, ?, NULL, NULL, NULL, 1, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&link.id)
    .bind(user_id)
    .bind(team_id)
    .bind(ACTIVE)
    .bind(join_date)
    .bind(end_date)
    .bind(by.actor)
    .bind(by.now)
    .bind(by.actor)
    .bind(by.now)
    .execute(conn)
    .await?;
    Ok(link)
}

/// `_lock_active_team`: locks the team's row and refuses it when inactive.
pub(super) async fn lock_active_team(conn: &mut MySqlConnection, team_id: &str) -> Result<(), Error> {
    let row: Option<(String, String, bool)> =
        sqlx::query_as("SELECT name, code, is_active FROM intern_teams WHERE id = ? FOR UPDATE")
            .bind(team_id)
            .fetch_optional(conn)
            .await?;
    match row {
        None => refused("Team not found."),
        Some((name, code, false)) => refused(format!("{name} ({code}) is inactive. Activate it first.")),
        Some((_, _, true)) => Ok(()),
    }
}

/// The name of a team, for a refusal.
pub(super) async fn team_name(conn: &mut MySqlConnection, team_id: &str) -> sqlx::Result<String> {
    sqlx::query_scalar("SELECT name FROM intern_teams WHERE id = ?").bind(team_id).fetch_one(conn).await
}

/// `user.full_name or user.muid`, for a refusal.
pub(super) async fn person_name(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<String> {
    let (name, muid): (Option<String>, String) =
        sqlx::query_as("SELECT full_name, muid FROM `user` WHERE id = ?").bind(user_id).fetch_one(conn).await?;
    Ok(name.filter(|n| !n.is_empty()).unwrap_or(muid))
}
