//! Rows in `intern_karma_activity_log`, the intern's Quest Log (Django
//! `utils/intern_karma.py`): [`log`] writes one, [`award`] also credits the
//! wallet and notifies, and [`revoke_task`] takes a verified task's karma
//! back. A row is written even for 0 karma, so the event shows in the feed;
//! the wallet and the notification are touched only when karma is above 0.

use chrono::NaiveDateTime;
use notify::dispatch::{Audience, Dispatch, Kind, Outbox};
use platform::time::now_micros;
use serde_json::json;
use sqlx::MySqlConnection;

/// The notification entity of an intern karma row.
pub const ENTITY: &str = "intern_karma_activity_log";
/// `InternKarmaSource.TASK_VERIFIED`.
pub const TASK_VERIFIED: &str = "TASK_VERIFIED";
/// `InternHashtag.TASK_VERIFIED_HASHTAG`: tasks from before hashtags.
pub const TASK_VERIFIED_HASHTAG: &str = "#intern-task-verified";

/// One Quest Log row.
#[derive(Debug, Clone, Copy)]
pub struct Activity<'a> {
    /// The intern.
    pub user_id: &'a str,
    /// The karma.
    pub karma: i64,
    /// `InternKarmaSource`.
    pub source: &'a str,
    /// The hashtag shown in the feed.
    pub hashtag: &'a str,
    /// Who gave it (`awarded_by`, `created_by`, `updated_by`).
    pub actor: &'a str,
    /// The team the event belongs to.
    pub team_id: Option<&'a str>,
    /// The verified task, if any.
    pub task_id: Option<&'a str>,
    /// When.
    pub at: NaiveDateTime,
}

/// Writes `a` in the caller's transaction; returns the row's id.
///
/// # Errors
/// A failed insert.
pub async fn log(conn: &mut MySqlConnection, a: Activity<'_>) -> sqlx::Result<String> {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO intern_karma_activity_log (id, user_id, karma, task_id, hashtag, source, team_id, awarded_by, \
         created_by, created_at, updated_by, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(a.user_id)
    .bind(a.karma)
    .bind(a.task_id)
    .bind(a.hashtag)
    .bind(a.source)
    .bind(a.team_id)
    .bind(a.actor)
    .bind(a.actor)
    .bind(a.at)
    .bind(a.actor)
    .bind(a.at)
    .execute(conn)
    .await?;
    Ok(id)
}

/// `change_wallet_karma`: adds `karma` (negative takes it off) to the
/// user's wallet, creating a missing one.
async fn wallet(conn: &mut MySqlConnection, user_id: &str, karma: i64, actor: &str) -> sqlx::Result<()> {
    let now = now_micros();
    sqlx::query(
        "INSERT INTO wallet (id, user_id, karma, coin, created_by, updated_by, created_at, updated_at) \
         VALUES (?, ?, 0, 0, ?, ?, ?, ?) ON DUPLICATE KEY UPDATE user_id = user_id",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(user_id)
    .bind(actor)
    .bind(actor)
    .bind(now)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    sqlx::query("UPDATE wallet SET karma = karma + ?, karma_last_updated_at = ?, updated_at = ? WHERE user_id = ?")
        .bind(karma)
        .bind(now)
        .bind(now)
        .bind(user_id)
        .execute(conn)
        .await
        .map(drop)
}

/// `notify_karma_change`: the actor is named only when it is someone else.
fn notice<'a>(kind: Kind, user: &'a str, actor: &'a str, reason: &str, karma: i64, entity: &'a str) -> Dispatch<'a> {
    let d = Dispatch::new(kind, Audience::User(user), json!({"karma": karma, "reason": reason})).about(entity);
    if actor == user { d } else { d.by(actor) }
}

/// `award_intern_karma`: logs `a` and, above 0, credits the wallet and
/// sends `KARMA_AWARDED` with `reason`. Returns the row's id.
///
/// # Errors
/// A failed write.
pub async fn award(
    conn: &mut MySqlConnection,
    out: &mut Outbox,
    a: Activity<'_>,
    reason: &str,
) -> sqlx::Result<String> {
    let id = log(conn, a).await?;
    if a.karma > 0 {
        wallet(conn, a.user_id, a.karma, a.actor).await?;
        let d = notice(Kind::KarmaAwarded, a.user_id, a.actor, reason, a.karma, &id).entity_type(ENTITY);
        out.dispatch(conn, &d).await?;
    }
    Ok(id)
}

/// The verified task whose karma is taken back.
#[derive(Debug, Clone, Copy)]
pub struct VerifiedTask<'a> {
    /// `intern_task.id`.
    pub id: &'a str,
    /// The title (the notification's reason).
    pub title: &'a str,
    /// The assignee now.
    pub assigned_to: &'a str,
    /// `karma_awarded`.
    pub karma_awarded: i64,
}

/// `revoke_intern_task_karma`: deletes the task's `TASK_VERIFIED` rows and
/// takes each row's karma off its own user's wallet, with a
/// `KARMA_REMOVED` each. A task verified before the intern log keeps its
/// row in `karma_activity_log`: that row goes, and `karma_awarded` comes
/// off the assignee's wallet, as Django does. Returns the karma taken.
///
/// # Errors
/// A failed query or write.
pub async fn revoke_task(
    conn: &mut MySqlConnection,
    out: &mut Outbox,
    task: VerifiedTask<'_>,
    actor: &str,
) -> sqlx::Result<i64> {
    let rows: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT id, user_id, CAST(karma AS SIGNED) FROM intern_karma_activity_log WHERE task_id = ? AND source = ? \
         ORDER BY created_at, id",
    )
    .bind(task.id)
    .bind(TASK_VERIFIED)
    .fetch_all(&mut *conn)
    .await?;
    if rows.is_empty() {
        return revoke_legacy(conn, out, task, actor).await;
    }
    let ids: Vec<&str> = rows.iter().map(|(id, _, _)| id.as_str()).collect();
    platform::sql::query_in("DELETE FROM intern_karma_activity_log WHERE id IN ({ids})", &[], &ids)
        .execute(&mut *conn)
        .await?;
    let mut total = 0;
    for (id, user, karma) in rows.iter().filter(|(_, _, k)| *k > 0) {
        wallet(conn, user, -karma, actor).await?;
        let d = notice(Kind::KarmaRemoved, user, actor, task.title, *karma, id).entity_type(ENTITY);
        out.dispatch(conn, &d).await?;
        total += karma;
    }
    Ok(total)
}

/// `_revoke_legacy_log` and its wallet change.
async fn revoke_legacy(
    conn: &mut MySqlConnection,
    out: &mut Outbox,
    task: VerifiedTask<'_>,
    actor: &str,
) -> sqlx::Result<i64> {
    if task.karma_awarded <= 0 {
        return Ok(0);
    }
    let list: Option<String> = sqlx::query_scalar("SELECT id FROM task_list WHERE hashtag = ? ORDER BY id LIMIT 1")
        .bind(TASK_VERIFIED_HASHTAG)
        .fetch_optional(&mut *conn)
        .await?;
    let mut old: Option<String> = None;
    if let Some(list) = &list {
        old = sqlx::query_scalar(
            "SELECT id FROM karma_activity_log WHERE user_id = ? AND task_id = ? AND task_message_id = ? ORDER BY id LIMIT 1",
        )
        .bind(task.assigned_to)
        .bind(list)
        .bind(task.id)
        .fetch_optional(&mut *conn)
        .await?;
        if old.is_none() {
            old = sqlx::query_scalar(
                "SELECT id FROM karma_activity_log WHERE user_id = ? AND task_id = ? AND karma = ? \
                 ORDER BY created_at DESC, id LIMIT 1",
            )
            .bind(task.assigned_to)
            .bind(list)
            .bind(task.karma_awarded)
            .fetch_optional(&mut *conn)
            .await?;
        }
    }
    if let Some(id) = &old {
        sqlx::query("DELETE FROM karma_activity_log WHERE id = ?").bind(id).execute(&mut *conn).await?;
    }
    wallet(conn, task.assigned_to, -task.karma_awarded, actor).await?;
    let entity: &str = old.as_deref().unwrap_or(task.id);
    let d = notice(Kind::KarmaRemoved, task.assigned_to, actor, task.title, task.karma_awarded, entity);
    out.dispatch(conn, &d).await?;
    Ok(task.karma_awarded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notice_names_the_actor_only_when_someone_else_acts() {
        let ctx = json!({"karma": 5, "reason": "r"});
        let own = Dispatch::new(Kind::KarmaAwarded, Audience::User("u"), ctx.clone()).about("k");
        assert_eq!(notice(Kind::KarmaAwarded, "u", "u", "r", 5, "k"), own);
        let other = Dispatch::new(Kind::KarmaRemoved, Audience::User("u"), ctx).about("k").by("a");
        assert_eq!(notice(Kind::KarmaRemoved, "u", "a", "r", 5, "k"), other);
    }
}
