//! The shared karma helper ([`tasks::karma`]): awards once per user, task
//! and entity, removals of exactly what was given, wallet totals, the
//! notifications and the rollback.
//!
//! The task is this test's own (`active = 0`, so no list shows it) and the
//! users are throwaways ([`People`]); both are removed at the end with the
//! logs, wallets and notifications written for them.

use notify::dispatch::Outbox;
use serde_json::json;
use sqlx::MySqlPool;
use tasks::karma::{self, Grant, Logged};
use tokio::sync::MutexGuard;

use crate::notify_feed::dispatch::{People, rows};

/// The hashtag prefix of this module's tasks.
const MARK: &str = "#w4pk_";

/// A task worth 7 karma and the people to award.
struct Karma {
    p: People,
    hashtag: String,
    title: String,
    _serial: MutexGuard<'static, ()>,
}

impl Karma {
    async fn start(n: usize) -> Option<Self> {
        let serial = super::TASKS.lock().await;
        let mut p = People::start(n).await?;
        p.core = p.core_with(&[("FIREBASE_CREDENTIALS", "")]).await;
        super::cleanup(&p.pool, MARK).await;
        let hashtag = format!("{MARK}{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let title = "W4P Karma Task".to_owned();
        sqlx::query(
            "INSERT INTO task_list (id, hashtag, title, karma, type_id, active, variable_karma, updated_by,
                                    updated_at, created_by, created_at, is_deleted)
             SELECT ?, ?, ?, 7, (SELECT id FROM task_type ORDER BY id LIMIT 1), 0, 0, ?, UTC_TIMESTAMP(), ?,
                    UTC_TIMESTAMP(), 0",
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(&hashtag)
        .bind(&title)
        .bind(&p.writer.id)
        .bind(&p.writer.id)
        .execute(&p.pool)
        .await
        .unwrap();
        Some(Self { p, hashtag, title, _serial: serial })
    }

    fn grant<'a>(&'a self, by: &'a str) -> Grant<'a> {
        Grant::new(&self.hashtag, by)
    }

    /// Awards in one committed transaction.
    async fn award(&self, grant: &Grant<'_>, users: &[&str]) -> Vec<Logged> {
        let mut tx = self.p.pool.begin().await.unwrap();
        let mut out = Outbox::new(&self.p.core);
        let got = karma::award(&mut tx, Some(&mut out), grant, users).await.unwrap();
        out.commit(tx).await.unwrap();
        got
    }

    /// Removes in one committed transaction.
    async fn remove(&self, grant: &Grant<'_>, users: &[&str]) -> Vec<Logged> {
        let mut tx = self.p.pool.begin().await.unwrap();
        let mut out = Outbox::new(&self.p.core);
        let got = karma::remove(&mut tx, Some(&mut out), grant, users).await.unwrap();
        out.commit(tx).await.unwrap();
        got
    }

    async fn finish(self) {
        super::cleanup(&self.p.pool, MARK).await;
        self.p.finish().await;
    }
}

/// `user`'s log rows of `hashtag`: `(karma, entity, peer approver, created by)`.
async fn logs(pool: &MySqlPool, hashtag: &str, user: &str) -> Vec<(i64, Option<String>, Option<String>, String)> {
    sqlx::query_as(
        "SELECT CAST(k.karma AS SIGNED), k.task_message_id, k.peer_approved_by, k.created_by
         FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id
         WHERE t.hashtag = ? AND k.user_id = ? AND k.peer_approved = 1 AND k.appraiser_approved = 1
           AND k.appraiser_approved_by <=> k.peer_approved_by AND k.mentor_review_status = 'PENDING'
         ORDER BY k.task_message_id IS NULL DESC, k.task_message_id",
    )
    .bind(hashtag)
    .bind(user)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// `user`'s wallet: `(karma, created by)`, when there is one.
async fn wallet(pool: &MySqlPool, user: &str) -> Option<(i64, String)> {
    sqlx::query_as("SELECT CAST(karma AS SIGNED), created_by FROM wallet WHERE user_id = ?")
        .bind(user)
        .fetch_optional(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn an_award_is_made_once_and_taken_back_exactly() {
    let Some(k) = Karma::start(3).await else { return };
    let (pool, by) = (&k.p.pool, k.p.writer.id.as_str());
    let (a, b) = (k.p.id(0), k.p.id(1));
    sqlx::query(
        "INSERT INTO wallet (id, user_id, karma, coin, created_by, updated_by, created_at, updated_at)
         VALUES (UUID(), ?, 100, 0, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(a)
    .bind(a)
    .bind(a)
    .execute(pool)
    .await
    .unwrap();

    let given = k.award(&k.grant(by), &[b, a, a]).await;
    let mut who: Vec<(&str, i64)> = given.iter().map(|l| (l.user_id.as_str(), l.karma)).collect();
    who.sort_unstable();
    let mut want = vec![(a, 7), (b, 7)];
    want.sort_unstable();
    assert_eq!(who, want, "each user once, the task's karma");
    assert_eq!(logs(pool, &k.hashtag, a).await, [(7, None, Some(by.to_owned()), a.to_owned())]);
    assert_eq!(wallet(pool, a).await, Some((107, a.to_owned())), "added to the wallet held");
    assert_eq!(wallet(pool, b).await, Some((7, by.to_owned())), "a missing wallet is created");

    assert!(k.award(&k.grant(by), &[a, b]).await.is_empty(), "an award held is not made again");
    assert_eq!(logs(pool, &k.hashtag, a).await.len(), 1);
    assert_eq!((wallet(pool, a).await.unwrap().0, wallet(pool, b).await.unwrap().0), (107, 7));

    let meeting = "w4p-meeting-1";
    let other = k.award(&k.grant(by).karma(3).about(meeting), &[a]).await;
    assert_eq!(other.len(), 1, "another entity is another award");
    assert_eq!(logs(pool, &k.hashtag, a).await[1], (3, Some(meeting.to_owned()), Some(by.to_owned()), a.to_owned()));
    assert_eq!(k.award(&k.grant(by).karma(0).about("w4p-meeting-2"), &[a]).await[0].karma, 7, "0 keeps the task's");
    assert_eq!(wallet(pool, a).await.unwrap().0, 117);

    let taken = k.remove(&k.grant(by), &[a]).await;
    assert_eq!(taken.iter().map(|l| l.karma).collect::<Vec<_>>(), [7], "only the rows of that entity");
    assert_eq!(wallet(pool, a).await.unwrap().0, 110);
    assert_eq!(logs(pool, &k.hashtag, a).await.len(), 2);
    assert!(k.remove(&k.grant(by), &[a]).await.is_empty(), "nothing given, nothing taken");
    assert_eq!(k.remove(&k.grant(by).about(meeting), &[b]).await.len(), 0);
    assert_eq!((wallet(pool, a).await.unwrap().0, wallet(pool, b).await.unwrap().0), (110, 7));
    assert_eq!(k.remove(&k.grant(by).about(meeting), &[a, b]).await.len(), 1);
    assert_eq!(wallet(pool, a).await.unwrap().0, 107);

    let feed = rows(pool, a).await;
    let first = given.iter().find(|l| l.user_id == a).unwrap();
    let mut kinds: Vec<(&str, &str, Option<&str>)> =
        feed.iter().map(|r| (r.r#type.as_str(), r.description.as_str(), r.actor_id.as_deref())).collect();
    kinds.sort_unstable();
    let awarded = format!("You earned 7 karma for {}.", k.title);
    let removed = format!("7 karma was removed for {}.", k.title);
    let want = [
        ("KARMA_AWARDED", awarded.as_str(), Some(by)),
        ("KARMA_AWARDED", awarded.as_str(), Some(by)),
        ("KARMA_AWARDED", &*format!("You earned 3 karma for {}.", k.title), Some(by)),
        ("KARMA_REMOVED", &*format!("3 karma was removed for {}.", k.title), Some(by)),
        ("KARMA_REMOVED", removed.as_str(), Some(by)),
    ];
    let mut want = want.to_vec();
    want.sort_unstable();
    assert_eq!(kinds, want);
    let row = feed.iter().find(|r| r.dedupe_key.as_deref() == Some(&*format!("KARMA_AWARDED:{}:1", first.log_id)));
    let row = row.expect("the award is keyed by its log row");
    assert_eq!(
        (row.entity_type.as_deref(), row.entity_id.as_deref()),
        (Some("karma_activity_log"), Some(&*first.log_id))
    );
    assert_eq!(
        row.context.as_deref().map(|c| serde_json::from_str::<serde_json::Value>(c).unwrap()),
        Some(json!({"karma": 7, "reason": k.title}))
    );
    assert_eq!(rows(pool, b).await.len(), 1);
    assert_eq!(rows(pool, k.p.id(2)).await.len(), 0);
    k.finish().await;
}

#[tokio::test]
async fn a_self_award_names_no_actor_and_a_rollback_keeps_nothing() {
    let Some(k) = Karma::start(1).await else { return };
    let (pool, a) = (&k.p.pool, k.p.id(0));
    let mine = k.award(&k.grant(a), &[a]).await;
    assert_eq!(mine.len(), 1);
    let feed = rows(pool, a).await;
    assert_eq!(feed.len(), 1);
    assert_eq!((feed[0].actor_id.as_deref(), feed[0].created_by.as_str()), (None, k.p.writer.id.as_str()));
    assert_eq!(logs(pool, &k.hashtag, a).await, [(7, None, Some(a.to_owned()), a.to_owned())]);

    let mut tx = pool.begin().await.unwrap();
    let mut out = Outbox::new(&k.p.core);
    let grant = k.grant(a).about("w4p-rolled-back");
    assert_eq!(karma::award(&mut tx, Some(&mut out), &grant, &[a]).await.unwrap().len(), 1);
    assert_eq!(karma::remove(&mut tx, Some(&mut out), &k.grant(a), &[a]).await.unwrap().len(), 1);
    tx.rollback().await.unwrap();
    drop(out);
    assert_eq!(logs(pool, &k.hashtag, a).await.len(), 1, "the rolled back award and removal left nothing");
    assert_eq!(wallet(pool, a).await.unwrap().0, 7);
    assert_eq!(rows(pool, a).await.len(), 1);

    let mut tx = pool.begin().await.unwrap();
    assert_eq!(karma::award(&mut tx, None, &grant, &[a]).await.unwrap().len(), 1, "no outbox, no notification");
    tx.commit().await.unwrap();
    assert_eq!((wallet(pool, a).await.unwrap().0, rows(pool, a).await.len()), (14, 1));
    k.finish().await;
}

#[tokio::test]
async fn inactive_accounts_and_missing_tasks_change_nothing() {
    let Some(k) = Karma::start(3).await else { return };
    let (pool, by) = (&k.p.pool, k.p.writer.id.as_str());
    let (a, gone, approver) = (k.p.id(0), k.p.id(1), k.p.id(2));
    crate::common::suspended(pool, gone, true).await;
    assert!(k.award(&k.grant(by), &[a, gone]).await.is_empty(), "one inactive user stops the whole award");
    assert!(k.award(&k.grant(gone), &[a]).await.is_empty(), "so does an inactive approver");
    assert_eq!(k.award(&k.grant(by), &[]).await.len(), 0);
    assert_eq!(k.award(&Grant::new("#w4pk_no_such_task", by), &[a]).await.len(), 0);
    assert_eq!((wallet(pool, a).await, rows(pool, a).await.len()), (None, 0));

    assert_eq!(k.award(&k.grant(approver), &[a]).await.len(), 1);
    sqlx::query("UPDATE task_list SET is_deleted = 1 WHERE hashtag = ?").bind(&k.hashtag).execute(pool).await.unwrap();
    assert!(k.award(&k.grant(approver).about("w4p-after"), &[a]).await.is_empty(), "a deleted task awards nothing");
    crate::common::suspended(pool, approver, true).await;
    assert!(k.remove(&k.grant(approver), &[a]).await.is_empty(), "an inactive approver removes nothing");
    sqlx::query("DELETE FROM wallet WHERE user_id = ?").bind(a).execute(pool).await.unwrap();
    assert_eq!(k.remove(&k.grant(by), &[a]).await.len(), 1, "a deleted task's karma can still be taken back");
    assert_eq!(
        (wallet(pool, a).await, logs(pool, &k.hashtag, a).await.len()),
        (None, 0),
        "a removal creates no wallet"
    );
    k.finish().await;
}
