//! Giving and taking achievements, each in one transaction that first
//! locks the user's row, so two writes for one user never both pass the
//! "already held" check (`user_achievements_log` has no unique key, and
//! Django's check-then-insert could issue twice).
//!
//! An issue writes the holding and an `issued` audit row
//! (`_issue_achievement`); a grant lets a user claim an achievement no rule
//! covers (`grant_achievement_eligibility`); a revoke deletes the holding
//! with a `revoked` audit row and marks the user's grant revoked, so a
//! revoked achievement can be granted again (W2-IGA-8, -34).

use platform::time::now_micros;
use serde_json::json;
use sqlx::MySqlConnection;

/// Whether `user` holds `achievement`.
///
/// # Errors
/// A failed query.
pub async fn holds(conn: &mut MySqlConnection, user: &str, achievement: &str) -> sqlx::Result<bool> {
    let n: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM user_achievements_log WHERE user_id = ? AND achievement_id = ?")
            .bind(user)
            .bind(achievement)
            .fetch_one(conn)
            .await?;
    Ok(n > 0)
}

/// The name and `has_vc` of `achievement`.
///
/// # Errors
/// A failed query.
pub async fn named(conn: &mut MySqlConnection, achievement: &str) -> sqlx::Result<Option<(String, bool)>> {
    sqlx::query_as("SELECT name, has_vc FROM achievement WHERE id = ?").bind(achievement).fetch_optional(conn).await
}

/// Who issues: the user claiming, or an admin.
#[derive(Debug, Clone, Copy)]
pub struct Issue<'a> {
    /// The receiver.
    pub user: &'a str,
    /// The achievement.
    pub achievement: &'a str,
    /// The rule version that decided (0 for none).
    pub rule_version: i32,
    /// `user_claim`, `manual_grant_claim` or `admin_manual`.
    pub source: &'a str,
    /// The admin, when an admin issues.
    pub by: Option<&'a str>,
}

/// Writes the holding and its audit row. The caller holds [`platform::db::lock_user`]
/// and has checked [`holds`].
///
/// # Errors
/// A failed query.
pub async fn issue(conn: &mut MySqlConnection, i: Issue<'_>) -> sqlx::Result<()> {
    let now = now_micros();
    let writer = i.by.unwrap_or(i.user);
    sqlx::query(
        "INSERT INTO user_achievements_log (id, user_id, achievement_id, rule_version, is_issued, vc_url, created_by,
                                            updated_by, created_at, updated_at)
         VALUES (?, ?, ?, ?, 1, '', ?, ?, ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(i.user)
    .bind(i.achievement)
    .bind(i.rule_version)
    .bind(writer)
    .bind(writer)
    .bind(now)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    audit(conn, i.user, i.achievement, "issued", Some(i.rule_version), &json!({"source": i.source}), i.by).await
}

/// One `achievement_audit_log` row.
///
/// # Errors
/// A failed query.
pub async fn audit(
    conn: &mut MySqlConnection,
    user: &str,
    achievement: &str,
    action: &str,
    rule_version: Option<i32>,
    metadata: &serde_json::Value,
    by: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO achievement_audit_log (id, user_id, achievement_id, action, rule_version, metadata, performed_by,
                                           created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(user)
    .bind(achievement)
    .bind(action)
    .bind(rule_version)
    .bind(platform::json_text::JsonText(metadata.clone()))
    .bind(by)
    .bind(now_micros())
    .execute(conn)
    .await
    .map(|_| ())
}

/// The status of `user`'s grant for `achievement`, locked.
///
/// # Errors
/// A failed query.
pub async fn grant_status(conn: &mut MySqlConnection, user: &str, achievement: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(
        "SELECT status FROM achievement_eligibility_grant WHERE user_id = ? AND achievement_id = ? FOR UPDATE",
    )
    .bind(user)
    .bind(achievement)
    .fetch_optional(conn)
    .await
}

/// Sets the status of `user`'s grant for `achievement`.
///
/// # Errors
/// A failed query.
pub async fn set_grant(conn: &mut MySqlConnection, user: &str, achievement: &str, status: &str) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE achievement_eligibility_grant SET status = ?, updated_at = ? WHERE user_id = ? AND achievement_id = ?",
    )
    .bind(status)
    .bind(now_micros())
    .bind(user)
    .bind(achievement)
    .execute(conn)
    .await
    .map(|_| ())
}

/// What a grant did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Granted {
    /// A new or renewed grant.
    Granted,
    /// The user holds the achievement.
    Held,
    /// A grant is already pending.
    Pending,
}

/// Lets `user` claim `achievement`: a new pending grant, or a revoked or
/// used one made pending again, recording `source` (`bulk_issue`,
/// `admin_manual`). The caller holds [`platform::db::lock_user`].
///
/// # Errors
/// A failed query.
pub async fn grant(
    conn: &mut MySqlConnection,
    user: &str,
    achievement: &str,
    by: &str,
    source: &str,
) -> sqlx::Result<Granted> {
    if holds(&mut *conn, user, achievement).await? {
        return Ok(Granted::Held);
    }
    match grant_status(&mut *conn, user, achievement).await?.as_deref() {
        Some("pending") => Ok(Granted::Pending),
        status => {
            put_grant(conn, Grant { user, achievement, by, source }, status.is_some()).await?;
            Ok(Granted::Granted)
        }
    }
}

/// A grant to write.
#[derive(Debug, Clone, Copy)]
pub struct Grant<'a> {
    /// The user who may claim.
    pub user: &'a str,
    /// The achievement.
    pub achievement: &'a str,
    /// The admin.
    pub by: &'a str,
    /// `bulk_issue` or `admin_manual`.
    pub source: &'a str,
}

/// Writes a pending grant: renews the user's grant row when `renew`
/// (one per user and achievement), else inserts it.
///
/// # Errors
/// A failed query.
pub async fn put_grant(conn: &mut MySqlConnection, g: Grant<'_>, renew: bool) -> sqlx::Result<()> {
    let now = now_micros();
    if renew {
        sqlx::query(
            "UPDATE achievement_eligibility_grant SET status = 'pending', granted_by = ?, source = ?, updated_at = ?
             WHERE user_id = ? AND achievement_id = ?",
        )
        .bind(g.by)
        .bind(g.source)
        .bind(now)
        .bind(g.user)
        .bind(g.achievement)
        .execute(conn)
        .await?;
    } else {
        sqlx::query(
            "INSERT INTO achievement_eligibility_grant (id, user_id, achievement_id, status, granted_by, source,
                                                       created_at, updated_at)
             VALUES (?, ?, ?, 'pending', ?, ?, ?, ?)",
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(g.user)
        .bind(g.achievement)
        .bind(g.by)
        .bind(g.source)
        .bind(now)
        .bind(now)
        .execute(conn)
        .await?;
    }
    Ok(())
}

/// What a revoke took away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revoked {
    /// The holding (and any grant behind it).
    Holding,
    /// A pending grant.
    Grant,
    /// Nothing: the user neither holds nor may claim it.
    Nothing,
}

/// Takes `achievement` from `user`. The caller holds [`platform::db::lock_user`].
///
/// # Errors
/// A failed query.
pub async fn revoke(
    conn: &mut MySqlConnection,
    user: &str,
    achievement: &str,
    by: &str,
    reason: &serde_json::Value,
) -> sqlx::Result<Revoked> {
    let status = grant_status(&mut *conn, user, achievement).await?;
    let gone = sqlx::query("DELETE FROM user_achievements_log WHERE user_id = ? AND achievement_id = ?")
        .bind(user)
        .bind(achievement)
        .execute(&mut *conn)
        .await?
        .rows_affected();
    if gone == 0 {
        if status.as_deref() != Some("pending") {
            return Ok(Revoked::Nothing);
        }
        set_grant(conn, user, achievement, "revoked").await?;
        return Ok(Revoked::Grant);
    }
    if status.is_some() {
        set_grant(&mut *conn, user, achievement, "revoked").await?;
    }
    audit(conn, user, achievement, "revoked", None, &json!({"reason": reason}), Some(by)).await?;
    Ok(Revoked::Holding)
}
