//! Giving and taking achievements, each in one transaction that first
//! locks the user's row, so two writes for one user never both pass the
//! "already held" check (Django's check-then-insert could issue twice).
//! `latest.sql` puts a unique key on `user_achievements_log (user_id,
//! achievement_id)`, but dev's table has none, so the lock is what holds.
//!
//! Many holdings, audit rows and grants are written in multi-row statements
//! ([`issue_many`], [`insert_grants`], [`renew_grants`]), all stamped with
//! one time: the columns keep whole seconds, so Django's one-by-one writes
//! tied within a second too.
//!
//! An issue writes the holding and an `issued` audit row
//! (`_issue_achievement`); a grant lets a user claim an achievement no rule
//! covers (`grant_achievement_eligibility`); a revoke deletes the holding
//! with a `revoked` audit row and marks the user's grant revoked, so a
//! revoked achievement can be granted again (W2-IGA-8, -34).

use chrono::NaiveDateTime;
use platform::sql::{Arg, execute, repeat_row, rows};
use platform::time::now_micros;
use serde_json::json;
use sqlx::MySqlConnection;

/// The most rows one multi-row statement writes.
const CHUNK: usize = 500;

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
    issue_many(conn, &[i]).await
}

/// [`issue`] for many holdings, in two statements per [`CHUNK`]. The caller
/// holds the users' rows and has checked that none holds its achievement.
///
/// # Errors
/// A failed query.
pub async fn issue_many(conn: &mut MySqlConnection, issues: &[Issue<'_>]) -> sqlx::Result<()> {
    let at = now_micros();
    for chunk in issues.chunks(CHUNK) {
        let mut args = Vec::with_capacity(chunk.len() * 8);
        for i in chunk {
            let writer = i.by.unwrap_or(i.user);
            args.extend([uuid::Uuid::new_v4().to_string(), i.user.to_owned(), i.achievement.to_owned()].map(Arg::Str));
            args.push(Arg::Int(i64::from(i.rule_version)));
            args.extend([Arg::Str(writer.to_owned()), Arg::Str(writer.to_owned()), Arg::Time(at), Arg::Time(at)]);
        }
        let sql = format!(
            "INSERT INTO user_achievements_log (id, user_id, achievement_id, rule_version, is_issued, vc_url,
                                                created_by, updated_by, created_at, updated_at)
             VALUES {}",
            repeat_row("(?, ?, ?, ?, 1, '', ?, ?, ?, ?)", chunk.len())
        );
        execute(conn, sql, args).await?;
    }
    let audits: Vec<Audit> = issues
        .iter()
        .map(|i| Audit {
            user: i.user,
            achievement: i.achievement,
            action: "issued",
            rule_version: Some(i.rule_version),
            metadata: json!({"source": i.source}),
            by: i.by,
        })
        .collect();
    audit_many(conn, &audits, at).await
}

/// One `achievement_audit_log` row to write.
#[derive(Debug, Clone)]
pub struct Audit<'a> {
    /// The user.
    pub user: &'a str,
    /// The achievement.
    pub achievement: &'a str,
    /// `issued`, `revoked`, …
    pub action: &'a str,
    /// The rule version, if any.
    pub rule_version: Option<i32>,
    /// The row's metadata.
    pub metadata: serde_json::Value,
    /// Who did it, when an admin did.
    pub by: Option<&'a str>,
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
    let row = Audit { user, achievement, action, rule_version, metadata: metadata.clone(), by };
    audit_many(conn, &[row], now_micros()).await
}

/// Audit rows stamped `at`, in one statement per [`CHUNK`].
///
/// # Errors
/// A failed query.
pub async fn audit_many(conn: &mut MySqlConnection, audits: &[Audit<'_>], at: NaiveDateTime) -> sqlx::Result<()> {
    for chunk in audits.chunks(CHUNK) {
        let mut args = Vec::with_capacity(chunk.len() * 8);
        for a in chunk {
            args.extend([uuid::Uuid::new_v4().to_string(), a.user.to_owned(), a.achievement.to_owned()].map(Arg::Str));
            args.push(Arg::Str(a.action.to_owned()));
            args.push(a.rule_version.map_or(Arg::MaybeStr(None), |v| Arg::Int(i64::from(v))));
            args.push(Arg::Str(a.metadata.to_string()));
            args.push(Arg::MaybeStr(a.by.map(str::to_owned)));
            args.push(Arg::Time(at));
        }
        let sql = format!(
            "INSERT INTO achievement_audit_log (id, user_id, achievement_id, action, rule_version, metadata,
                                               performed_by, created_at)
             VALUES {}",
            rows(chunk.len(), 8)
        );
        execute(conn, sql, args).await?;
    }
    Ok(())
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
    if renew {
        renew_grants(conn, g.by, g.source, &[(g.user, g.achievement)]).await
    } else {
        insert_grants(conn, &[g]).await
    }
}

/// New pending grants, for users with no grant row for the achievement, in
/// one statement per [`CHUNK`].
///
/// # Errors
/// A failed query.
pub async fn insert_grants(conn: &mut MySqlConnection, grants: &[Grant<'_>]) -> sqlx::Result<()> {
    let at = now_micros();
    for chunk in grants.chunks(CHUNK) {
        let mut args = Vec::with_capacity(chunk.len() * 7);
        for g in chunk {
            args.extend([uuid::Uuid::new_v4().to_string(), g.user.to_owned(), g.achievement.to_owned()].map(Arg::Str));
            args.extend([Arg::Str(g.by.to_owned()), Arg::Str(g.source.to_owned()), Arg::Time(at), Arg::Time(at)]);
        }
        let sql = format!(
            "INSERT INTO achievement_eligibility_grant (id, user_id, achievement_id, status, granted_by, source,
                                                       created_at, updated_at)
             VALUES {}",
            repeat_row("(?, ?, ?, 'pending', ?, ?, ?, ?)", chunk.len())
        );
        execute(conn, sql, args).await?;
    }
    Ok(())
}

/// Makes the grants of `pairs` (user, achievement) pending again, given by
/// `by` through `source`, in one statement per [`CHUNK`].
///
/// # Errors
/// A failed query.
pub async fn renew_grants(
    conn: &mut MySqlConnection,
    by: &str,
    source: &str,
    pairs: &[(&str, &str)],
) -> sqlx::Result<()> {
    let now = now_micros();
    for chunk in pairs.chunks(CHUNK) {
        let mut args = vec![Arg::Str(by.to_owned()), Arg::Str(source.to_owned()), Arg::Time(now)];
        args.extend(chunk.iter().flat_map(|(u, a)| [Arg::Str((*u).to_owned()), Arg::Str((*a).to_owned())]));
        let sql = format!(
            "UPDATE achievement_eligibility_grant SET status = 'pending', granted_by = ?, source = ?, updated_at = ?
             WHERE (user_id, achievement_id) IN ({})",
            repeat_row("(?, ?)", chunk.len())
        );
        execute(conn, sql, args).await?;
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
