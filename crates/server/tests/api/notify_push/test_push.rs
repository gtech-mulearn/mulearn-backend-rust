//! `POST push/admin/test/`: a push to the sender's own devices, sent at
//! once through a fake FCM, with the delivery log, the token bookkeeping,
//! the per-minute budget and the audit entry.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{PUSH, fcm, forget, forget_tokens};
use crate::common::{FakeFcm, cache};
use crate::notify_team::Team;

const PATH: &str = "push/admin/test/";

/// A team whose app sends through `fake`.
async fn team(fake: &FakeFcm) -> Option<Team> {
    let overrides = fake.overrides();
    let pairs: Vec<(&str, &str)> = overrides.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    Team::start_with(16, &pairs).await
}

async fn device(team: &Team, token: &str, active: bool, failures: i32) {
    sqlx::query(
        "INSERT INTO user_push_device (id, user_id, token, platform, is_active, failure_count, last_seen_at, created_at,
         updated_at) VALUES (UUID(), ?, ?, 'android', ?, ?, UTC_TIMESTAMP(6), UTC_TIMESTAMP(6), UTC_TIMESTAMP(6))",
    )
    .bind(&team.holder.id)
    .bind(token)
    .bind(active)
    .bind(failures)
    .execute(&team.t.pool)
    .await
    .unwrap();
}

/// `(is_active, failure_count)` of the device with `token`.
async fn books(team: &Team, token: &str) -> (bool, i32) {
    sqlx::query_as("SELECT is_active, failure_count FROM user_push_device WHERE token = ?")
        .bind(token)
        .fetch_one(&team.t.pool)
        .await
        .unwrap()
}

/// The holder's delivery rows: key, status, title, body, route, devices.
type Row = (String, String, String, String, Option<String>, i16);
async fn rows(team: &Team) -> Vec<Row> {
    sqlx::query_as(
        "SELECT dedupe_key, status, title, body, route, device_count FROM push_delivery_log
         WHERE user_id = ? AND source = 'test' AND kind = 'TEST' ORDER BY created_at, id",
    )
    .bind(&team.holder.id)
    .fetch_all(&team.t.pool)
    .await
    .unwrap()
}

/// Drops the holder's test-push audit rows (two in one second would not
/// order).
async fn forget_logs(team: &Team) {
    sqlx::query("DELETE FROM system_action_log WHERE entity_id = ? AND action_type = 'PUSH_TEST_SEND'")
        .bind(&team.holder.id)
        .execute(&team.t.pool)
        .await
        .unwrap();
}

async fn clear(team: &Team) {
    forget(&team.t.pool, &[&team.holder]).await;
    forget_tokens(&team.t.pool).await;
    forget_logs(team).await;
    sqlx::query("DELETE FROM push_config").execute(&team.t.pool).await.unwrap();
}

/// A push that reached no phone: 400 with `text`, and the outcome plus its
/// `reason` (Django PR #3538).
#[track_caller]
fn nothing_sent(res: &crate::common::Res, text: &str, outcome: &Value, reason: &str) {
    res.assert_bad(text);
    let mut want = outcome.clone();
    want["reason"] = json!(reason);
    assert_eq!(res.response(), &want);
}

const NO_PHONE: &str = "This account has no phone set up for pushes. Sign in to the app on a phone and allow \
    notifications, then send the test again.";

#[tokio::test]
async fn a_test_push_reaches_each_active_device_and_keeps_the_books() {
    let _push = PUSH.lock().await;
    let fake = FakeFcm::start().await;
    let Some(team) = team(&fake).await else { return };
    clear(&team).await;
    assert_eq!(team.t.json("POST", PATH, Some(&team.plain_token), &json!({})).await.status, StatusCode::FORBIDDEN);
    team.holder("POST", PATH, &json!({"route": "events"}))
        .await
        .assert_bad("Link must be an app path like /events or /tasks.");
    team.holder("POST", PATH, &json!({"title": 7})).await.assert_bad("title must be text.");
    assert!(team.last_log(&team.holder.id, "PUSH_TEST_SEND").await.is_none(), "refused fields are not logged");

    let none = team.holder("POST", PATH, &json!({})).await;
    let outcome = json!({"sent": 0, "failed": 0, "skipped": {"no_device": 1}, "deferred": 0, "retry_after": 0});
    nothing_sent(&none, NO_PHONE, &outcome, "no_device");
    let skipped = rows(&team).await;
    assert_eq!(skipped.len(), 1);
    let (key, status, title, body, route, devices) = &skipped[0];
    assert!(key.starts_with("TEST:") && key.contains("~no_device:"), "{key}");
    assert_eq!(
        (status.as_str(), title.as_str(), body.as_str(), route, *devices),
        ("no_device", "Test push", "Push notifications work on this device.", &None, 0)
    );
    let (_, _, _, logged) = team.last_log(&team.holder.id, "PUSH_TEST_SEND").await.unwrap();
    assert_eq!(
        logged["outcome"],
        json!({"sent": 0, "failed": 0, "skipped": {"no_device": 1}, "deferred": 0, "retry_after": 0})
    );
    forget_logs(&team).await;

    let (ok, dead, soft, tired, off) = (fcm("tp-ok"), fcm("tp-dead"), fcm("tp1-soft"), fcm("tp9-soft"), fcm("tp-off"));
    device(&team, &ok, true, 0).await;
    device(&team, &dead, true, 0).await;
    device(&team, &soft, true, 0).await;
    device(&team, &tired, true, 9).await;
    device(&team, &off, false, 0).await;
    let body = json!({"title": "  Hello\n  there ", "body": "Body", "route": " /tasks "});
    let res = team.holder("POST", PATH, &body).await;
    assert_eq!(res.general(), Some("Test push sent to your devices."));
    let outcome = json!({"sent": 1, "failed": 0, "skipped": {}, "deferred": 0, "retry_after": 0});
    assert_eq!(res.ok(), &outcome);
    let mut sent_to = fake.sent_to();
    sent_to.sort();
    let mut active = vec![ok.clone(), dead.clone(), soft.clone(), tired.clone()];
    active.sort();
    assert_eq!(sent_to, active, "every active device, once");
    let sends = fake.sends.lock().unwrap().clone();
    let m = &sends[0]["message"];
    assert_eq!(m["notification"], json!({"title": "Hello there", "body": "Body"}));
    let key = m["data"]["dedupe_key"].as_str().unwrap().to_owned();
    assert_eq!(m["data"], json!({"route": "/tasks", "kind": "TEST", "source": "test", "dedupe_key": key}));
    assert_eq!(fake.token_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    let last = rows(&team).await.pop().unwrap();
    assert_eq!(last, (key, "sent".into(), "Hello there".into(), "Body".into(), Some("/tasks".into()), 4));
    assert_eq!(books(&team, &ok).await, (true, 0));
    assert_eq!(books(&team, &dead).await, (false, 0), "a dead token is retired");
    assert_eq!(books(&team, &soft).await, (true, 1), "another failure is counted");
    assert_eq!(books(&team, &tired).await, (false, 10), "the tenth failure retires it");
    assert_eq!(books(&team, &off).await, (false, 0));
    let (_, _, _, logged) = team.last_log(&team.holder.id, "PUSH_TEST_SEND").await.unwrap();
    assert_eq!(logged["outcome"], outcome);
    assert_eq!(
        (&logged["title"], &logged["body"], &logged["route"]),
        (&json!("Hello\n  there"), &json!("Body"), &json!("/tasks"))
    );
    clear(&team).await;
}

#[tokio::test]
async fn kill_switch_budget_and_a_failed_call_send_nothing() {
    let _push = PUSH.lock().await;
    let fake = FakeFcm::start().await;
    let Some(team) = team(&fake).await else { return };
    clear(&team).await;
    let ok = fcm("tp2-ok");
    device(&team, &ok, true, 0).await;

    // A test already delivered under this second's key is not sent again
    // (the next seconds too, so a slow request still meets one).
    let now = chrono::Utc::now().naive_utc();
    for s in 0..5 {
        let key = format!("TEST:{}", (now + chrono::Duration::seconds(s)).format("%Y%m%d%H%M%S"));
        sqlx::query(
            "INSERT INTO push_delivery_log (id, user_id, source, kind, dedupe_key, status, title, body, device_count,
             created_at) VALUES (UUID(), ?, 'test', 'TEST', ?, 'sent', 't', 'b', 1, UTC_TIMESTAMP(6))",
        )
        .bind(&team.holder.id)
        .bind(key)
        .execute(&team.t.pool)
        .await
        .unwrap();
    }
    let again = team.holder("POST", PATH, &json!({})).await;
    let none = json!({"sent": 0, "failed": 0, "skipped": {}, "deferred": 0, "retry_after": 0});
    nothing_sent(&again, "No push was sent. Try again in a minute.", &none, "unknown");
    assert_eq!(fake.sent_to(), Vec::<String>::new(), "nothing sent twice");
    sqlx::query("DELETE FROM push_delivery_log WHERE user_id = ?")
        .bind(&team.holder.id)
        .execute(&team.t.pool)
        .await
        .unwrap();

    sqlx::query("INSERT INTO push_config (`key`, value, updated_by, updated_at) VALUES ('global', CAST(? AS JSON), ?, UTC_TIMESTAMP(6))")
        .bind(json!({"kill_switch": true}).to_string())
        .bind(&team.holder.id)
        .execute(&team.t.pool)
        .await
        .unwrap();
    let off = team.holder("POST", PATH, &json!({})).await;
    let paused = json!({"sent": 0, "failed": 0, "skipped": {"skipped_disabled": 1}, "deferred": 0, "retry_after": 0});
    let text = "Pushes are paused for everyone. Turn them back on in Push settings, then send the test again.";
    nothing_sent(&off, text, &paused, "paused");
    assert!(rows(&team).await[0].0.contains("~skipped_disabled:"));
    sqlx::query("DELETE FROM push_config").execute(&team.t.pool).await.unwrap();

    // This minute's budget is spent (Django's cache, shared with its workers).
    let mut cache = redis::Client::open(cache()).unwrap().get_multiplexed_async_connection().await.unwrap();
    let minute = chrono::Utc::now().timestamp() / 60;
    let spent: Vec<String> = (minute..minute + 3).map(|m| format!(":1:push:rate:{m}")).collect();
    for k in &spent {
        let _: () = redis::cmd("SET").arg(k).arg(1_000_000).arg("EX").arg(240).query_async(&mut cache).await.unwrap();
    }
    let busy = team.holder("POST", PATH, &json!({})).await;
    let wait = busy.response()["retry_after"].as_i64().unwrap();
    assert!((1..=60).contains(&wait), "{}", busy.json);
    let throttled = json!({"sent": 0, "failed": 0, "skipped": {}, "deferred": 0, "retry_after": wait});
    let text = format!("This minute's sending limit is used up. Try again in {wait} seconds.");
    nothing_sent(&busy, &text, &throttled, "throttled");
    let left: Vec<i64> = redis::cmd("MGET").arg(&spent).query_async(&mut cache).await.unwrap();
    assert!(left.iter().all(|n| *n == 1_000_000), "the unsent share is given back");
    let _: () = redis::cmd("DEL").arg(&spent).query_async(&mut cache).await.unwrap();
    assert_eq!(fake.sent_to(), Vec::<String>::new());
    assert_eq!(rows(&team).await.len(), 1, "a throttled push is not logged");

    // The token endpoint refuses: every device failed, softly.
    fake.refuse_tokens();
    let failed = team.holder("POST", PATH, &json!({})).await;
    let refused = json!({"sent": 0, "failed": 1, "skipped": {}, "deferred": 0, "retry_after": 0});
    let text = "Firebase refused the push to your phone. Try again, or sign in to the app again on the phone to \
        refresh it.";
    nothing_sent(&failed, text, &refused, "failed");
    assert_eq!(rows(&team).await.pop().unwrap().1, "failed");
    assert_eq!(books(&team, &ok).await, (true, 1));
    clear(&team).await;
}

#[tokio::test]
async fn an_unconfigured_server_logs_the_try() {
    let _push = PUSH.lock().await;
    let Some(team) = Team::start_with(16, &[("PUSH_ENABLED", "False")]).await else { return };
    clear(&team).await;
    let res = team.holder("POST", PATH, &json!({"title": "T", "body": "B"})).await;
    res.assert_bad("Push is not configured on this server (FIREBASE_CREDENTIALS).");
    let (_, _, _, mut logged) = team.last_log(&team.holder.id, "PUSH_TEST_SEND").await.unwrap();
    logged.as_object_mut().unwrap().remove("_audit");
    assert_eq!(logged, json!({"title": "T", "body": "B", "route": null, "outcome": {"error": "not configured"}}));
    assert_eq!(team.t.get(PATH, Some(&team.holder_token)).await.status, StatusCode::METHOD_NOT_ALLOWED);
    clear(&team).await;
}
