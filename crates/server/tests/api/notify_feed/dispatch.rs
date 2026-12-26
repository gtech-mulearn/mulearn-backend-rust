//! Typed notifications ([`notify::dispatch`]): the rows, the dedupe key,
//! the rollback, the writer and the queued push.
//!
//! Recipients are throwaway accounts made for the test (no pick ever meets
//! them), removed at the end with everything written to them. Pushes are
//! read from the test broker (Redis 6390, database 4).

use notify::dispatch::{Audience, Dispatch, Kind, Outbox, Sent, TASK, template};
use platform::Core;
use serde_json::{Value, json};
use sqlx::MySqlPool;
use tokio::sync::RwLockReadGuard;

use crate::common::{Fixture, Pending, adding_accounts, bodies, drop_account, throwaway, wait_for_body};

/// The tag of this module's throwaway accounts.
const TAG: &str = "dsp";

/// Throwaway accounts: a writer (`SYSTEM_ADMIN_ID`) and recipients.
pub struct People {
    pub core: Core,
    pub pool: MySqlPool,
    pub writer: Fixture,
    pub users: Vec<Fixture>,
    _accounts: RwLockReadGuard<'static, ()>,
}

impl People {
    /// `n` recipients and a core with push set up, the writer as
    /// `SYSTEM_ADMIN_ID`.
    pub async fn start(n: usize) -> Option<Self> {
        let accounts = adding_accounts().await;
        let base = Pending::new(&[]).await?;
        forget_stale(&base.pool).await;
        let writer = throwaway(&base.pool, TAG).await;
        let mut users = Vec::new();
        for _ in 0..n {
            users.push(throwaway(&base.pool, TAG).await);
        }
        let mut people = Self { core: base.core().await, pool: base.pool, writer, users, _accounts: accounts };
        people.core = people.core_with(&[]).await;
        Some(people)
    }

    /// The `i`-th recipient's id.
    pub fn id(&self, i: usize) -> &str {
        &self.users[i].id
    }

    /// A core with push set up and the writer as `SYSTEM_ADMIN_ID`, then
    /// `overrides`.
    pub async fn core_with(&self, overrides: &[(&str, &str)]) -> Core {
        let mut vars =
            vec![("SYSTEM_ADMIN_ID", self.writer.id.as_str()), ("FIREBASE_CREDENTIALS", "/no-such-file.json")];
        vars.extend_from_slice(overrides);
        Pending::new(&vars).await.unwrap().core().await
    }

    /// Removes the accounts and what was written to or by them.
    pub async fn finish(self) {
        let mut all = self.users.clone();
        all.push(self.writer.clone());
        forget(&self.pool, &all).await;
    }
}

/// Removes `users` and every row this module writes for them.
pub async fn forget(pool: &MySqlPool, users: &[Fixture]) {
    let ids: Vec<&str> = users.iter().map(|u| u.id.as_str()).collect();
    for id in &ids {
        crate::common::drop_broadcasts(pool, "b.created_by = ?", &[id]).await;
    }
    for sql in [
        "DELETE FROM notification WHERE user_id IN ({ids}) OR created_by IN ({ids}) OR actor_id IN ({ids})",
        "DELETE FROM events_interest WHERE user_id IN ({ids})",
        "DELETE FROM events_interest WHERE event_id IN (SELECT id FROM events WHERE created_by IN ({ids}))",
        "DELETE FROM events WHERE created_by IN ({ids})",
        "DELETE FROM karma_activity_log WHERE user_id IN ({ids}) OR created_by IN ({ids})",
        "DELETE FROM wallet WHERE user_id IN ({ids}) OR created_by IN ({ids})",
    ] {
        let n = sql.matches("{ids}").count();
        let sql = sql.replace("{ids}", &platform::sql::expand_ids("{ids}", ids.len()));
        let q = (0..n).flat_map(|_| ids.iter()).fold(sqlx::query(sqlx::AssertSqlSafe(sql)), |q, id| q.bind(*id));
        q.execute(pool).await.unwrap();
    }
    for user in users {
        drop_account(pool, user).await;
    }
}

/// Removes throwaways of this module that a failed run left.
async fn forget_stale(pool: &MySqlPool) {
    let stale: Vec<(String, String)> =
        sqlx::query_as("SELECT id, muid FROM `user` WHERE muid LIKE ? AND created_at < ?")
            .bind(format!("rs-tmp-{TAG}-%"))
            .bind(crate::common::run_start())
            .fetch_all(pool)
            .await
            .unwrap();
    let users: Vec<Fixture> = stale.into_iter().map(|(id, muid)| Fixture { id, muid }).collect();
    if !users.is_empty() {
        forget(pool, &users).await;
    }
}

/// A fresh entity id.
pub fn entity() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// One `notification` row as the feed stores it.
#[derive(Debug, PartialEq, sqlx::FromRow)]
pub struct Row {
    pub r#type: String,
    pub category: String,
    pub title: String,
    pub description: String,
    pub context: Option<String>,
    pub entity_type: Option<String>,
    pub entity_id: Option<String>,
    pub actor_id: Option<String>,
    pub unread: bool,
    pub dedupe_key: Option<String>,
    pub redirect_url: Option<String>,
    pub created_by: String,
    pub plain: bool,
}

/// The rows of `user`, oldest first.
pub async fn rows<'c>(conn: impl sqlx::MySqlExecutor<'c>, user: &str) -> Vec<Row> {
    sqlx::query_as(
        "SELECT type, category, title, description, CAST(context AS CHAR) AS context, entity_type, entity_id, actor_id,
                is_read = 0 AND is_archived = 0 AS unread, dedupe_key, redirect_url, created_by,
                button IS NULL AND url IS NULL AND expires_at IS NULL AS plain
         FROM notification WHERE user_id = ? ORDER BY created_at, dedupe_key IS NULL, dedupe_key, id",
    )
    .bind(user)
    .fetch_all(conn)
    .await
    .unwrap()
}

fn json_of(text: Option<&str>) -> Value {
    serde_json::from_str(text.unwrap()).unwrap()
}

#[tokio::test]
async fn typed_rows_are_written_once_per_dedupe_key() {
    let Some(p) = People::start(4).await else { return };
    let (a, b, gone, actor) = (p.id(0), p.id(1), p.id(2), p.id(3));
    crate::common::suspended(&p.pool, gone, true).await;
    let circle = entity();
    let ctx = json!({"lc_name": "W4P Circle", "extra": 1});
    let d = Dispatch::new(Kind::LcInvite, Audience::Users(vec![a, b, gone, actor, a]), ctx.clone())
        .about(&circle)
        .by(actor)
        .redirect("/learning-circle/x");
    let mut tx = p.pool.begin().await.unwrap();
    let mut out = Outbox::new(&p.core);
    let sent = out.dispatch(&mut tx, &d).await.unwrap();
    assert_eq!(sent, Sent::Personal(vec![a.into(), b.into()]), "active, named once, not the actor");
    let again = out.dispatch_all(&mut tx, &[d.clone(), d.clone()]).await.unwrap();
    assert_eq!(again, [Sent::Personal(vec![]), Sent::Personal(vec![])], "a key already written writes nothing");
    out.commit(tx).await.unwrap();

    let got = rows(&p.pool, a).await;
    assert_eq!(got.len(), 1);
    let row = &got[0];
    assert_eq!(
        (row.r#type.as_str(), row.category.as_str(), row.title.as_str()),
        ("LC_INVITE", "LC", "Circle Invitation")
    );
    assert_eq!(row.description, "You have been invited to join W4P Circle.");
    assert_eq!(json_of(row.context.as_deref()), ctx);
    assert_eq!(
        (row.entity_type.as_deref(), row.entity_id.as_deref()),
        (Some("learning_circle"), Some(circle.as_str()))
    );
    assert_eq!((row.actor_id.as_deref(), row.unread, row.plain), (Some(actor), true, true));
    assert_eq!(row.dedupe_key, Some(format!("LC_INVITE:{circle}:1")));
    assert_eq!(
        (row.redirect_url.as_deref(), row.created_by.as_str()),
        (Some("/learning-circle/x"), p.writer.id.as_str())
    );
    assert_eq!(rows(&p.pool, b).await.len(), 1);
    assert!(rows(&p.pool, gone).await.is_empty() && rows(&p.pool, actor).await.is_empty());

    let mut tx = p.pool.begin().await.unwrap();
    let mut out = Outbox::new(&p.core);
    assert_eq!(out.dispatch(&mut tx, &d).await.unwrap(), Sent::Personal(vec![]), "nor after the commit");
    let next = d.clone().occurrence("2");
    assert_eq!(out.dispatch(&mut tx, &next).await.unwrap(), Sent::Personal(vec![a.into(), b.into()]));
    let pair = d.clone().occurrence("pair");
    let both = out.dispatch_all(&mut tx, &[pair.clone(), pair]).await.unwrap();
    assert_eq!(
        both,
        [Sent::Personal(vec![a.into(), b.into()]), Sent::Personal(vec![])],
        "one key, one row, in one batch"
    );
    let keyless = Dispatch::new(Kind::LcInvite, Audience::User(a), ctx.clone());
    let twice = out.dispatch_all(&mut tx, &[keyless.clone(), keyless]).await.unwrap();
    assert_eq!(twice, [Sent::Personal(vec![a.into()]), Sent::Personal(vec![a.into()])], "no entity, no key");
    out.commit(tx).await.unwrap();
    let keys: Vec<Option<String>> = rows(&p.pool, a).await.into_iter().map(|r| r.dedupe_key).collect();
    assert_eq!(
        keys,
        [
            Some(format!("LC_INVITE:{circle}:1")),
            Some(format!("LC_INVITE:{circle}:2")),
            Some(format!("LC_INVITE:{circle}:pair")),
            None,
            None
        ]
    );
    p.finish().await;
}

#[tokio::test]
async fn a_rollback_writes_nothing_and_queues_nothing() {
    let Some(p) = People::start(1).await else { return };
    let a = p.id(0);
    let circle = entity();
    let d = Dispatch::new(Kind::LcInvite, Audience::User(a), json!({"lc_name": "W4P"})).about(&circle);
    let mut tx = p.pool.begin().await.unwrap();
    let mut out = Outbox::new(&p.core);
    assert_eq!(out.dispatch(&mut tx, &d).await.unwrap(), Sent::Personal(vec![a.into()]));
    assert_eq!(rows(&mut *tx, a).await.len(), 1, "written in the producer's transaction");
    tx.rollback().await.unwrap();
    drop(out);
    assert_eq!(rows(&p.pool, a).await.len(), 0);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let key = format!("LC_INVITE:{circle}:1");
    assert!(bodies(TASK).await.iter().all(|b| b[0][6] != key.as_str()), "no push for a rolled back action");
    p.finish().await;
}

#[tokio::test]
async fn eligible_types_are_pushed_once_committed() {
    let _push = crate::notify_push::PUSH.lock().await;
    let Some(p) = People::start(2).await else { return };
    let (a, b) = (p.id(0), p.id(1));
    let about = entity();
    let badge = format!(":1:{}", notify::feed::badge::key(a));
    let mut redis = p.core.django_cache.connection().expect("the test cache is up");
    let _: () = redis::AsyncCommands::set(&mut redis, &badge, "41").await.unwrap();
    let ctx = json!({"lc_name": "W4P Push"});
    let all = [
        Dispatch::new(Kind::LcInvite, Audience::Users(vec![a, b]), ctx.clone()).about(&about),
        Dispatch::new(
            Kind::InternMonthlyReviewOpen,
            Audience::User(a),
            json!({"month_name": "May", "year": 2026, "closes_on": "x"}),
        )
        .about(&about),
        Dispatch::new(Kind::EventPublished, Audience::User(a), json!({"event_title": "W4P"})).about(&about),
    ];
    let mut tx = p.pool.begin().await.unwrap();
    let mut out = Outbox::new(&p.core);
    out.dispatch_all(&mut tx, &all).await.unwrap();
    let cached: Option<String> = redis::AsyncCommands::get(&mut redis, &badge).await.unwrap();
    assert_eq!(cached.as_deref(), Some("41"), "badges drop only after the commit");
    out.commit(tx).await.unwrap();

    let key = format!("LC_INVITE:{about}:1");
    let body = wait_for_body(TASK, |b| b[0][6] == key.as_str()).await;
    let variant = body[1]["variant"].as_str().unwrap().to_owned();
    let index = template::push_versions(Kind::LcInvite).iter().position(|v| variant == format!("LC_INVITE:{}", v.0));
    let text = template::push(Kind::LcInvite, &ctx, |_| index.expect("a known version")).unwrap();
    let data = json!({"type": "LC_INVITE", "entity_type": "learning_circle", "entity_id": about, "redirect_url": ""});
    assert_eq!(body[0], json!(["LC_INVITE", "LC", [a, b], text.title, text.body, null, key, data]));
    assert_eq!(body[1], json!({"variant": variant}));
    let cached: Option<String> = redis::AsyncCommands::get(&mut redis, &badge).await.unwrap();
    assert_eq!(cached, None, "the recipient's badge was dropped");
    let queued = bodies(TASK).await;
    for quiet in ["INTERN_MONTHLY_REVIEW_OPEN", "EVENT_PUBLISHED"] {
        let key = format!("{quiet}:{about}:1");
        assert!(queued.iter().all(|b| b[0][6] != key.as_str()), "{quiet}: not eligible, or off by default");
    }

    let unset = p.core_with(&[("FIREBASE_CREDENTIALS", "")]).await;
    let mut tx = p.pool.begin().await.unwrap();
    let mut out = Outbox::new(&unset);
    let d = Dispatch::new(Kind::LcInvite, Audience::User(a), ctx).about(&about).occurrence("unset");
    assert_eq!(out.dispatch(&mut tx, &d).await.unwrap(), Sent::Personal(vec![a.into()]));
    out.commit(tx).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let key = format!("LC_INVITE:{about}:unset");
    assert!(bodies(TASK).await.iter().all(|b| b[0][6] != key.as_str()), "no push without FCM");
    p.finish().await;
}

#[tokio::test]
async fn rows_are_written_by_the_system_admin_else_the_actor() {
    let Some(p) = People::start(2).await else { return };
    let (a, actor) = (p.id(0), p.id(1));
    let ctx = json!({"lc_name": "W4P"});
    for (overrides, by_actor, by_self) in [
        (vec![("SYSTEM_ADMIN_ID", "")], actor, a),
        (vec![("SYSTEM_ADMIN_ID", "no-such-user")], actor, a),
        (vec![], p.writer.id.as_str(), p.writer.id.as_str()),
    ] {
        let core = p.core_with(&overrides).await;
        let mut tx = p.pool.begin().await.unwrap();
        let mut out = Outbox::new(&core);
        let both = [
            Dispatch::new(Kind::LcInvite, Audience::User(a), ctx.clone()).about("w4p-1").by(actor),
            Dispatch::new(Kind::LcInvite, Audience::User(a), ctx.clone()).about("w4p-2"),
        ];
        out.dispatch_all(&mut tx, &both).await.unwrap();
        let writers: Vec<String> = rows(&mut *tx, a).await.into_iter().map(|r| r.created_by).collect();
        assert_eq!(writers, [by_actor, by_self], "{overrides:?}");
        tx.rollback().await.unwrap();
    }
    p.finish().await;
}

#[tokio::test]
async fn text_that_does_not_render_sends_nothing() {
    let Some(p) = People::start(1).await else { return };
    let a = p.id(0);
    let mut tx = p.pool.begin().await.unwrap();
    let mut out = Outbox::new(&p.core);
    let d = Dispatch::new(Kind::LcJoinRequest, Audience::User(a), json!({"lc_name": "no requester"})).about("w4p");
    assert_eq!(out.dispatch(&mut tx, &d).await.unwrap(), Sent::Nothing);
    let none = Dispatch::new(Kind::LcInvite, Audience::Users(vec![]), json!({"lc_name": "x"}));
    assert_eq!(out.dispatch(&mut tx, &none).await.unwrap(), Sent::Personal(vec![]));
    assert_eq!(rows(&mut *tx, a).await.len(), 0);
    tx.rollback().await.unwrap();
    p.finish().await;
}

/// An account erased while a dispatch runs is left out instead of failing
/// it: the erasing transaction holds the row while the dispatch reads its
/// audience, and commits while the dispatch waits to write.
#[tokio::test]
async fn an_account_erased_mid_dispatch_is_left_out() {
    let Some(p) = People::start(2).await else { return };
    let (a, gone) = (p.id(0), p.id(1));
    let mut eraser = p.pool.begin().await.unwrap();
    sqlx::query("DELETE FROM `user` WHERE id = ?").bind(gone).execute(&mut *eraser).await.unwrap();
    let circle = entity();
    let d =
        Dispatch::new(Kind::LcInvite, Audience::Users(vec![a, gone]), json!({"lc_name": "W4P Erased"})).about(&circle);
    let (sent, ()) = tokio::join!(
        async {
            let mut tx = p.pool.begin().await.unwrap();
            let mut out = Outbox::new(&p.core);
            let sent = out.dispatch(&mut tx, &d).await.map(|_| ());
            out.commit(tx).await.unwrap();
            sent
        },
        async move {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            eraser.commit().await.unwrap();
        },
    );
    sent.expect("the dispatch writes for the accounts that remain");
    assert_eq!(rows(&p.pool, a).await.len(), 1);
    assert_eq!(rows(&p.pool, gone).await.len(), 0);
    p.finish().await;
}
