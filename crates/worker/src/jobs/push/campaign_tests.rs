use serde_json::json;

use super::*;
use crate::jobs::push::fake_fcm::Fake;
use crate::jobs::push::test_rows::{device, logged, prefs, push_ctx, queued, token};
use crate::jobs::test_ctx::{drop_user, new_user};
use crate::testing::Env;

fn ids(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("u{i}")).collect()
}

#[test]
fn what_follows_a_chunk() {
    assert_eq!(next(&ids(3), 3, 0), Next::Chunk("u2"));
    assert_eq!(next(&ids(2), 3, 0), Next::Done);
    assert_eq!(next(&[], 3, 0), Next::Done);
    assert_eq!(next(&ids(3), 3, 9), Next::Wait(9));
    let t = chunk("c1", Some("u2"));
    assert_eq!((t.name, t.args), (step::CHUNK_TASK, vec![json!("c1"), json!("u2")]));
    assert_eq!(chunk("c1", None).args[1], Value::Null);
}

/// A campaign to the muids of `users`, in `status`, its heartbeat
/// `idle_minutes` old.
async fn campaign(env: &Env, users: &[String], status: &str, idle_minutes: i64) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let muids = muids(env, users).await;
    sqlx::query(
        "INSERT INTO push_campaign (id, title, body, route, audience, status, scheduled_at, respect_quiet_hours, \
         updated_at) VALUES (?, 'Lane Y', 'Campaign body', '/c', CAST(? AS JSON), ?, \
         UTC_TIMESTAMP(6) - INTERVAL 1 MINUTE, 1, UTC_TIMESTAMP(6) - INTERVAL ? MINUTE)",
    )
    .bind(&id)
    .bind(json!({"type": "muids", "ids": muids}).to_string())
    .bind(status)
    .bind(idle_minutes)
    .execute(&env.core.pool)
    .await
    .unwrap();
    id
}

/// Gives campaign `id` a creator and an audience size. A `ghost` creator
/// names no account, written with the foreign key unchecked on a connection
/// then closed: the start's log row then fails its own foreign key. Its
/// campaign falls due an hour earlier, first in the dispatcher's order, so
/// the campaigns after it show the run goes on.
async fn owned(env: &Env, id: &str, creator: &str, ghost: bool) {
    let mut conn = env.core.pool.acquire().await.unwrap();
    if ghost {
        sqlx::query("SET SESSION foreign_key_checks = 0").execute(&mut *conn).await.unwrap();
    }
    sqlx::query(
        "UPDATE push_campaign SET created_by = ?, target_count = 42, scheduled_at = scheduled_at - INTERVAL ? MINUTE \
         WHERE id = ?",
    )
    .bind(creator)
    .bind(if ghost { 60 } else { 0 })
    .bind(id)
    .execute(&mut *conn)
    .await
    .unwrap();
    drop(conn.detach());
}

/// The `PUSH_CAMPAIGN_SEND` rows about campaign `id`: actor, entity, new
/// data and remarks.
async fn sends(env: &Env, id: &str) -> Vec<(String, String, String, Option<String>)> {
    sqlx::query_as(
        "SELECT actor_user_id, entity_name, CAST(new_data AS CHAR), remarks FROM system_action_log \
         WHERE entity_id = ? AND action_type = 'PUSH_CAMPAIGN_SEND'",
    )
    .bind(id)
    .fetch_all(&env.core.pool)
    .await
    .unwrap()
}

async fn muids(env: &Env, users: &[String]) -> Vec<String> {
    let sql = format!("SELECT muid FROM `user` WHERE id IN ({})", platform::sql::marks(users.len()));
    users
        .iter()
        .fold(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)), sqlx::query::QueryScalar::bind)
        .fetch_all(&env.core.pool)
        .await
        .unwrap()
}

async fn state(env: &Env, id: &str) -> (String, i32, i32, i32) {
    sqlx::query_as("SELECT status, sent_count, failed_count, skipped_count FROM push_campaign WHERE id = ?")
        .bind(id)
        .fetch_one(&env.core.pool)
        .await
        .unwrap()
}

async fn forget(env: &Env, campaigns: &[&str], users: &[String]) {
    for c in campaigns {
        sqlx::query("DELETE FROM push_campaign WHERE id = ?").bind(c).execute(&env.core.pool).await.unwrap();
    }
    for u in users {
        drop_user(env, u).await;
    }
    env.cleanup().await;
}

/// Three people with a device each (the last one's dead) and no quiet
/// hours, sorted by id.
async fn people(env: &Env, tag: &str) -> Vec<String> {
    let mut users = Vec::new();
    for i in 0..3 {
        users.push(new_user(env, &format!("{tag}{i}")).await);
    }
    users.sort();
    for (i, u) in users.iter().enumerate() {
        prefs(env, u, 0, 0, "Asia/Kolkata", "[]").await;
        device(env, u, &token(if i == 2 { "dead" } else { "ok" }), None).await;
    }
    users
}

#[tokio::test]
async fn a_chunk_sends_counts_and_finishes() {
    let Some(env) = Env::new().await else { return };
    let fake = Fake::start().await;
    let ctx = push_ctx(&env, &fake);
    let users = people(&env, "pc-send").await;
    let id = campaign(&env, &users, "sending", 0).await;
    let job = SendCampaignChunk { fcm: SharedFcm::default() };
    job.run(&ctx, ChunkArgs { campaign_id: id.clone(), after: Some(users[0].clone()) }).await.unwrap();
    assert_eq!(state(&env, &id).await, ("sent".into(), 1, 1, 0), "after the cursor only; the dead token failed");
    assert!(logged(&env, &users[0]).await.is_empty(), "the cursor's own user is behind it");
    assert_eq!(logged(&env, &users[1]).await, [(format!("CAMPAIGN:{id}"), "sent".into(), "campaign".into())]);
    assert_eq!(fake.got()[0].1["data"]["kind"], json!("CAMPAIGN"));
    job.run(&ctx, ChunkArgs { campaign_id: id.clone(), after: None }).await.unwrap();
    assert_eq!(fake.got().len(), 1, "a finished campaign sends nothing");

    let cancelled = campaign(&env, &users, "cancelled", 0).await;
    job.run(&ctx, ChunkArgs { campaign_id: cancelled.clone(), after: None }).await.unwrap();
    assert_eq!(state(&env, &cancelled).await.0, "cancelled");
    assert_eq!(fake.got().len(), 1);
    forget(&env, &[&id, &cancelled], &users).await;
}

#[tokio::test]
async fn the_dispatcher_starts_due_campaigns_and_resumes_stalled_ones() {
    let Some(env) = Env::new().await else { return };
    let others: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM push_campaign WHERE (status = 'scheduled' AND scheduled_at <= UTC_TIMESTAMP(6)) \
         OR (status = 'sending' AND updated_at < UTC_TIMESTAMP(6) - INTERVAL 10 MINUTE)",
    )
    .fetch_one(&env.core.pool)
    .await
    .unwrap();
    if others > 0 {
        eprintln!("skipped: mu_test has {others} due or stalled campaigns this test must not start");
        return;
    }
    let fake = Fake::start().await;
    let ctx = push_ctx(&env, &fake);
    let users = people(&env, "pc-disp").await;
    let due = campaign(&env, &users, "scheduled", 0).await;
    owned(&env, &due, &users[0], false).await;
    let unowned = campaign(&env, &users, "scheduled", 0).await;
    let ghost = campaign(&env, &users, "scheduled", 0).await;
    owned(&env, &ghost, &uuid::Uuid::new_v4().to_string(), true).await;
    let stalled = campaign(&env, &users, "sending", 30).await;
    let fresh = campaign(&env, &users, "sending", 1).await;
    sqlx::query(
        "INSERT INTO push_delivery_log (id, user_id, source, kind, campaign_id, dedupe_key, status, title, body, \
         device_count, created_at) VALUES (?, ?, 'campaign', 'CAMPAIGN', ?, ?, 'sent', 't', 'b', 1, UTC_TIMESTAMP(6))",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(&users[1])
    .bind(&stalled)
    .bind(format!("CAMPAIGN:{stalled}"))
    .execute(&env.core.pool)
    .await
    .unwrap();
    assert_eq!(cursor(&env.core.pool, &stalled).await.unwrap().as_deref(), Some(users[1].as_str()));
    assert_eq!(cursor(&env.core.pool, &fresh).await.unwrap(), None);

    DispatchDueCampaigns.run(&ctx, NoArgs {}).await.unwrap();
    assert_eq!(state(&env, &due).await.0, "sending");
    assert_eq!(state(&env, &unowned).await.0, "sending", "a campaign without a creator still goes out");
    assert_eq!(state(&env, &ghost).await.0, "scheduled", "its log row failed: the start is rolled back");
    let logged = sends(&env, &due).await;
    let [(actor, entity, data, remarks)] = &logged[..] else { panic!("one log row: {logged:?}") };
    assert_eq!((actor, entity.as_str(), remarks.as_deref()), (&users[0], "push_campaign", Some("42 people")));
    let want = json!({"scheduled": true,
                      "_audit": {"roles": [], "audience_size": 42, "audience_label": null, "title": "Lane Y"}});
    assert_eq!(serde_json::from_str::<Value>(data).unwrap(), want);
    assert!(sends(&env, &unowned).await.is_empty() && sends(&env, &ghost).await.is_empty());
    let mut chunks: Vec<(String, Value)> = queued(&env, step::CHUNK_TASK)
        .await
        .into_iter()
        .map(|m| (m.args[0].as_str().unwrap().to_owned(), m.args[1].clone()))
        .collect();
    chunks.sort_by(|a, b| a.0.cmp(&b.0));
    let mut want = vec![(due.clone(), Value::Null), (unowned.clone(), Value::Null), (stalled.clone(), json!(users[1]))];
    want.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        chunks, want,
        "the due campaigns from the start, the stalled one after its cursor, the live one left alone"
    );
    DispatchDueCampaigns.run(&ctx, NoArgs {}).await.unwrap();
    assert_eq!(queued(&env, step::CHUNK_TASK).await.len(), 3, "each is started or resumed once");
    assert_eq!(sends(&env, &due).await.len(), 1, "and logged once");
    assert_eq!(state(&env, &ghost).await.0, "scheduled", "tried again, rolled back again");
    forget(&env, &[&due, &unowned, &ghost, &stalled, &fresh], &users).await;
}

#[tokio::test]
async fn audience_pages_walk_the_count_once() {
    let Some(env) = Env::new().await else { return };
    let mut users = people(&env, "pc-page").await;
    device(&env, &users[0], &token("ok"), None).await;
    users.push(new_user(&env, "pc-page-bare").await);
    let audience = audience::validate(&json!({"type": "muids", "ids": muids(&env, &users).await})).unwrap();
    let mut conn = env.core.pool.acquire().await.unwrap();
    assert_eq!(audience::count(&mut conn, &audience).await.unwrap(), 3, "two devices count once; no device, none");
    let first = audience::next_chunk(&mut conn, &audience, None, 2).await.unwrap();
    assert_eq!(first, users[..2]);
    let rest = audience::next_chunk(&mut conn, &audience, Some(&users[1]), 2).await.unwrap();
    assert_eq!(rest, users[2..3]);
    let after_last = audience::next_chunk(&mut conn, &audience, Some(&users[2]), 2).await.unwrap();
    assert_eq!(after_last, Vec::<String>::new(), "nobody after the last");
    drop(conn);
    forget(&env, &[], &users).await;
}
