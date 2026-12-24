//! What taking an intern role away does to the intern's team membership,
//! as Django's `utils/intern_permissions.py` does it from the role
//! endpoints: losing Intern ends the current membership (and Intern Lead
//! with it); losing only Intern Lead is recorded as a demotion. Each change
//! writes an `intern_history` row in the caller's transaction, which holds
//! the user row locked.

use platform::time::{ist_date, now_micros};
use serde_json::json;
use sqlx::MySqlConnection;

/// `RoleType.INTERN`.
pub const INTERN: &str = "Intern";
/// `RoleType.INTERN_LEAD`.
pub const INTERN_LEAD: &str = "Intern Lead";
/// The exit reason of a membership ended this way.
pub const EXIT_REASON: &str = "Intern role removed";

/// The cleanup for the intern titles in `removed` (titles of links just
/// removed) that the user no longer holds through another link: Intern
/// wins over Intern Lead, as in Django.
///
/// # Errors
/// A failed query.
pub async fn on_roles_lost(conn: &mut MySqlConnection, user: &str, actor: &str, removed: &[&str]) -> sqlx::Result<()> {
    let held: Vec<String> = sqlx::query_scalar(
        "SELECT r.title FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ? AND r.title IN (?, ?)",
    )
    .bind(user)
    .bind(INTERN)
    .bind(INTERN_LEAD)
    .fetch_all(&mut *conn)
    .await?;
    let lost: Vec<&str> = removed.iter().copied().filter(|t| !held.iter().any(|h| h == t)).collect();
    if lost.contains(&INTERN) {
        deactivate(conn, user, actor).await
    } else if lost.contains(&INTERN_LEAD) {
        lead_removed(conn, user, actor).await
    } else {
        Ok(())
    }
}

/// `(id, team_id, intern_status)` of the user's current memberships.
async fn current(conn: &mut MySqlConnection, user: &str) -> sqlx::Result<Vec<(String, String, String)>> {
    sqlx::query_as(
        "SELECT id, team_id, intern_status FROM user_intern_team_link WHERE user_id = ? AND is_current = 1 ORDER BY id",
    )
    .bind(user)
    .fetch_all(conn)
    .await
}

/// One `intern_history` row about membership `link`.
#[allow(clippy::too_many_arguments)]
async fn history(
    conn: &mut MySqlConnection,
    action: &str,
    (link, team): (&str, &str),
    user: &str,
    actor: &str,
    old: serde_json::Value,
    new: serde_json::Value,
    reason: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO intern_history (id, entity_type, entity_id, action, user_id, team_id, from_team_id, old_data,
                                     new_data, reason, action_by, action_by_role, created_at)
         VALUES (?, 'MEMBERSHIP', ?, ?, ?, ?, NULL, CAST(? AS JSON), CAST(? AS JSON), ?, ?, 'ADMIN', ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(link)
    .bind(action)
    .bind(user)
    .bind(team)
    .bind(old.to_string())
    .bind(new.to_string())
    .bind(reason)
    .bind(actor)
    .bind(now_micros())
    .execute(conn)
    .await?;
    Ok(())
}

/// `deactivate_members`: ends every current membership (status INACTIVE,
/// end date no later than today in India) and removes Intern Lead.
async fn deactivate(conn: &mut MySqlConnection, user: &str, actor: &str) -> sqlx::Result<()> {
    let now = now_micros();
    for (link, team, status) in current(conn, user).await? {
        let old = json!({"status": status, "is_current": true});
        let new = json!({"status": "INACTIVE", "is_current": false});
        history(conn, "DEACTIVATED", (&link, &team), user, actor, old, new, Some(EXIT_REASON)).await?;
        sqlx::query(
            "UPDATE user_intern_team_link SET intern_status = 'INACTIVE', is_current = 0, exit_reason = ?,
                    end_date = LEAST(end_date, ?), updated_by = ?, updated_at = ? WHERE id = ?",
        )
        .bind(EXIT_REASON)
        .bind(ist_date(now))
        .bind(actor)
        .bind(now)
        .bind(&link)
        .execute(&mut *conn)
        .await?;
    }
    sqlx::query("DELETE l FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ? AND r.title = ?")
        .bind(user)
        .bind(INTERN_LEAD)
        .execute(conn)
        .await?;
    Ok(())
}

/// `record_lead_removed`: one LEAD_REMOVED row per current membership.
async fn lead_removed(conn: &mut MySqlConnection, user: &str, actor: &str) -> sqlx::Result<()> {
    for (link, team, _) in current(conn, user).await? {
        let (old, new) = (json!({"is_lead": true}), json!({"is_lead": false}));
        history(conn, "LEAD_REMOVED", (&link, &team), user, actor, old, new, None).await?;
    }
    Ok(())
}
