//! Karma awards and their removal, for every producer (Django
//! `utils/karma.py:62-169`, `add_karma` and `remove_karma`).
//!
//! An award writes a `karma_activity_log` row for the task named by its
//! hashtag (approved by peer and appraiser) and adds the karma to each
//! user's wallet; a removal deletes the rows it gave and takes their karma
//! back. Both notify each user (`KARMA_AWARDED`, `KARMA_REMOVED`) through
//! [`notify::dispatch`] when given an outbox.
//!
//! What Django did and this does not (W4-LC-10; see also W4-LC-16):
//! - an award is made once per user, task and entity: the entity (a meeting,
//!   a circle) is kept in `task_message_id`, and an award already made is
//!   skipped;
//! - a removal takes back the rows of that entity only, and exactly their
//!   karma, never the user's newest log of the task nor karma never given;
//! - wallets change by `karma = karma ± n` in the action's transaction,
//!   after the users' rows are locked in id order, and a missing wallet is
//!   created first.
//!
//! As in Django, nothing is written when the task is missing (an award
//! also needs it live), when a user or the approver is not an active
//! account, and the actor hears of an award only when it is someone else's.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use notify::dispatch::{Audience, Dispatch, Kind, Outbox};
use platform::active_user;
use platform::sql::{Arg, expand_ids, fetch_in, repeat_row};
use platform::time::now_micros;
use serde_json::json;
use sqlx::{AssertSqlSafe, MySql, Transaction};

/// One award or removal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grant<'a> {
    hashtag: &'a str,
    karma: Option<i64>,
    entity: Option<&'a str>,
    by: &'a str,
}

impl<'a> Grant<'a> {
    /// The karma of the task `hashtag`, approved (or removed) by `by`.
    pub fn new(hashtag: &'a str, by: &'a str) -> Self {
        Self { hashtag, karma: None, entity: None, by }
    }

    /// `karma` per user instead of the task's (0 keeps the task's, as
    /// Django's `if not karma`).
    #[must_use]
    pub fn karma(mut self, karma: i64) -> Self {
        self.karma = Some(karma);
        self
    }

    /// For the entity `id` (at most 36 characters): one award per user,
    /// task and entity. Without one, one award per user and task.
    #[must_use]
    pub fn about(mut self, id: &'a str) -> Self {
        self.entity = Some(id);
        self
    }
}

/// A log row written or removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logged {
    /// Whose it is.
    pub user_id: String,
    /// The `karma_activity_log` id.
    pub log_id: String,
    /// Its karma.
    pub karma: i64,
}

struct Task {
    id: String,
    title: String,
    karma: Option<i64>,
}

async fn task(tx: &mut Transaction<'_, MySql>, hashtag: &str, live: bool) -> sqlx::Result<Option<Task>> {
    let live = if live { " AND is_deleted = 0" } else { "" };
    let sql = format!("SELECT id, title, karma FROM task_list WHERE hashtag = ?{live} ORDER BY id LIMIT 1");
    let row: Option<(String, String, Option<i64>)> =
        sqlx::query_as(AssertSqlSafe(sql)).bind(hashtag).fetch_optional(&mut **tx).await?;
    Ok(row.map(|(id, title, karma)| Task { id, title, karma }))
}

/// The distinct `users`, locked in id order, when every one of them and
/// `by` is an active account.
async fn lock(tx: &mut Transaction<'_, MySql>, users: &[&str], by: &str) -> sqlx::Result<Option<Vec<String>>> {
    let users: Vec<&str> = users.iter().copied().collect::<BTreeSet<_>>().into_iter().collect();
    if users.is_empty() {
        return Ok(None);
    }
    platform::db::lock_users(tx, &users).await?;
    let sql = concat!("SELECT u.id FROM `user` u WHERE u.id IN ({ids}) AND ", active_user!());
    let active: Vec<(String,)> = fetch_in(&mut **tx, sql, &[], &users).await?;
    if active.len() != users.len() || !platform::db::is_active(&mut **tx, by).await? {
        return Ok(None);
    }
    Ok(Some(users.into_iter().map(str::to_owned).collect()))
}

/// The logs of `task` and `entity` held by `users`: `(id, user, karma)`.
async fn logs(
    tx: &mut Transaction<'_, MySql>,
    task: &str,
    entity: Option<&str>,
    users: &[String],
) -> sqlx::Result<Vec<(String, String, i64)>> {
    let before = [Arg::Str(task.to_owned()), Arg::MaybeStr(entity.map(str::to_owned))];
    let sql = "SELECT id, user_id, CAST(karma AS SIGNED) FROM karma_activity_log \
               WHERE task_id = ? AND task_message_id <=> ? AND user_id IN ({ids}) ORDER BY created_at DESC, id";
    fetch_in(&mut **tx, sql, &before, users).await
}

/// Adds `karma` to each user's wallet, creating the missing ones.
async fn wallets(tx: &mut Transaction<'_, MySql>, users: &[&str], karma: i64, by: &str) -> sqlx::Result<()> {
    if users.is_empty() {
        return Ok(());
    }
    let now = now_micros();
    let sql = format!(
        "INSERT INTO wallet (id, user_id, karma, coin, created_by, updated_by, created_at, updated_at) VALUES {} \
         ON DUPLICATE KEY UPDATE user_id = user_id",
        repeat_row("(?, ?, 0, 0, ?, ?, ?, ?)", users.len())
    );
    let q = users.iter().fold(sqlx::query(AssertSqlSafe(sql)), |q, u| {
        q.bind(uuid::Uuid::new_v4().to_string()).bind(*u).bind(by).bind(by).bind(now).bind(now)
    });
    q.execute(&mut **tx).await?;
    let sql = expand_ids(
        "UPDATE wallet SET karma = karma + ?, karma_last_updated_at = ?, updated_at = ? WHERE user_id IN ({ids})",
        users.len(),
    );
    let q = sqlx::query(AssertSqlSafe(sql)).bind(karma).bind(now).bind(now);
    users.iter().fold(q, |q, u| q.bind(*u)).execute(&mut **tx).await.map(drop)
}

/// The notification of each log row.
fn notices<'a>(kind: Kind, logs: &'a [Logged], reason: &str, by: &'a str) -> Vec<Dispatch<'a>> {
    logs.iter()
        .map(|l| {
            let d = Dispatch::new(kind, Audience::User(&l.user_id), json!({"karma": l.karma, "reason": reason}))
                .about(&l.log_id);
            if by == l.user_id { d } else { d.by(by) }
        })
        .collect()
}

/// Awards the grant to each of `users` who does not hold it yet; returns
/// the rows written.
///
/// # Errors
/// A query or write fails.
pub async fn award(
    tx: &mut Transaction<'_, MySql>,
    out: Option<&mut Outbox>,
    grant: &Grant<'_>,
    users: &[&str],
) -> sqlx::Result<Vec<Logged>> {
    let Some(task) = task(tx, grant.hashtag, true).await? else { return Ok(Vec::new()) };
    let Some(users) = lock(tx, users, grant.by).await? else { return Ok(Vec::new()) };
    let karma = grant.karma.filter(|k| *k != 0).or(task.karma).unwrap_or(0);
    let held: HashSet<String> =
        logs(tx, &task.id, grant.entity, &users).await?.into_iter().map(|(_, u, _)| u).collect();
    let new: Vec<Logged> = users
        .into_iter()
        .filter(|u| !held.contains(u))
        .map(|user_id| Logged { user_id, log_id: uuid::Uuid::new_v4().to_string(), karma })
        .collect();
    if new.is_empty() {
        return Ok(new);
    }
    let now = now_micros();
    let sql = format!(
        "INSERT INTO karma_activity_log (id, user_id, karma, task_id, task_message_id, peer_approved, peer_approved_by, \
         appraiser_approved, appraiser_approved_by, updated_by, created_by, mentor_review_status, updated_at, created_at) \
         VALUES {}",
        repeat_row("(?, ?, ?, ?, ?, 1, ?, 1, ?, ?, ?, 'PENDING', ?, ?)", new.len())
    );
    let q = new.iter().fold(sqlx::query(AssertSqlSafe(sql)), |q, l| {
        q.bind(&l.log_id)
            .bind(&l.user_id)
            .bind(karma)
            .bind(&task.id)
            .bind(grant.entity)
            .bind(grant.by)
            .bind(grant.by)
            .bind(&l.user_id)
            .bind(&l.user_id)
            .bind(now)
            .bind(now)
    });
    q.execute(&mut **tx).await?;
    let ids: Vec<&str> = new.iter().map(|l| l.user_id.as_str()).collect();
    wallets(tx, &ids, karma, grant.by).await?;
    if let Some(out) = out {
        out.dispatch_all(tx, &notices(Kind::KarmaAwarded, &new, &task.title, grant.by)).await?;
    }
    Ok(new)
}

/// Takes the grant back from each of `users`: deletes the rows it wrote
/// and subtracts exactly their karma; returns the rows removed.
///
/// # Errors
/// A query or write fails.
pub async fn remove(
    tx: &mut Transaction<'_, MySql>,
    out: Option<&mut Outbox>,
    grant: &Grant<'_>,
    users: &[&str],
) -> sqlx::Result<Vec<Logged>> {
    let Some(task) = task(tx, grant.hashtag, false).await? else { return Ok(Vec::new()) };
    let Some(users) = lock(tx, users, grant.by).await? else { return Ok(Vec::new()) };
    let gone: Vec<Logged> = logs(tx, &task.id, grant.entity, &users)
        .await?
        .into_iter()
        .map(|(log_id, user_id, karma)| Logged { user_id, log_id, karma })
        .collect();
    if gone.is_empty() {
        return Ok(gone);
    }
    let ids: Vec<&str> = gone.iter().map(|l| l.log_id.as_str()).collect();
    platform::sql::query_in("DELETE FROM karma_activity_log WHERE id IN ({ids})", &[], &ids).execute(&mut **tx).await?;
    let mut taken: BTreeMap<&str, i64> = BTreeMap::new();
    for l in &gone {
        *taken.entry(l.user_id.as_str()).or_default() += l.karma;
    }
    let mut by_amount: BTreeMap<i64, Vec<&str>> = BTreeMap::new();
    for (user, karma) in taken {
        by_amount.entry(karma).or_default().push(user);
    }
    let now = now_micros();
    for (karma, users) in by_amount {
        let sql =
            "UPDATE wallet SET karma = karma - ?, karma_last_updated_at = ?, updated_at = ? WHERE user_id IN ({ids})";
        let before = [Arg::Int(karma), Arg::Time(now), Arg::Time(now)];
        platform::sql::query_in(sql, &before, &users).execute(&mut **tx).await?;
    }
    if let Some(out) = out {
        out.dispatch_all(tx, &notices(Kind::KarmaRemoved, &gone, &task.title, grant.by)).await?;
    }
    Ok(gone)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grant_defaults_to_the_tasks_karma_once_per_task() {
        let g = Grant::new("#t", "me");
        assert_eq!((g.hashtag, g.karma, g.entity, g.by), ("#t", None, None, "me"));
        let g = g.karma(5).about("m1");
        assert_eq!((g.karma, g.entity), (Some(5), Some("m1")));
    }

    #[test]
    fn notices_name_the_actor_only_for_someone_elses_award() {
        let logs = [
            Logged { user_id: "me".into(), log_id: "l1".into(), karma: 2 },
            Logged { user_id: "you".into(), log_id: "l2".into(), karma: 3 },
        ];
        let ds = notices(Kind::KarmaAwarded, &logs, "Joining", "me");
        let own = Dispatch::new(Kind::KarmaAwarded, Audience::User("me"), json!({"karma": 2, "reason": "Joining"}))
            .about("l1");
        assert_eq!(ds[0], own, "a self-award must still reach its only recipient");
        let other = Dispatch::new(Kind::KarmaAwarded, Audience::User("you"), json!({"karma": 3, "reason": "Joining"}))
            .about("l2")
            .by("me");
        assert_eq!(ds[1], other);
        assert_eq!(ds[1].dedupe_key().as_deref(), Some("KARMA_AWARDED:l2:1"));
    }
}
