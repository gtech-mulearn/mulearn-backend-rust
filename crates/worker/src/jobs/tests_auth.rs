//! The authserver jobs against a local fake authserver, and the bulk
//! achievement check on committed rows it removes, its message pushed onto
//! the test's own queue (Redis 6390/14).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use platform::Core;
use platform::config::Secret;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::achievements::{BulkArgs, check, iso_date};
use super::authserver::{ClearTokens, MAX_ROUNDS, Remote, Revocations, truthy};
use super::fixtures::{db, id, number, user, wipe_user};

/// What the fake authserver saw: path, body and key.
type Seen = Arc<Mutex<Vec<(String, Value, String)>>>;

#[derive(Clone, Default)]
struct Fake {
    seen: Seen,
    replies: Arc<Mutex<VecDeque<(u16, String)>>>,
}

async fn answer(
    State(f): State<Fake>,
    Path(path): Path<String>,
    headers: HeaderMap,
    body: axum::Json<Value>,
) -> (StatusCode, String) {
    let key = headers.get("protectionKey").and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
    f.seen.lock().unwrap().push((path, body.0, key));
    let (status, text) = f.replies.lock().unwrap().pop_front().unwrap_or((500, "{}".into()));
    (StatusCode::from_u16(status).unwrap(), text)
}

/// A fake authserver answering `replies` in order, and `core` pointed at it.
async fn fake(core: &Core, replies: &[(u16, &str)]) -> (Fake, Core) {
    let f = Fake::default();
    f.replies.lock().unwrap().extend(replies.iter().map(|(s, t)| (*s, (*t).to_owned())));
    let app = Router::new().route("/api/v1/internal/{*path}", post(answer)).with_state(f.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut settings = (*core.settings).clone();
    settings.auth_domain = format!("http://{addr}/");
    settings.protected_api_key = Some(Secret::new("wjx-key"));
    let mut core = core.clone();
    core.settings = Arc::new(settings);
    (f, core)
}

#[tokio::test]
async fn token_cleanup_calls_while_authserver_has_more_and_stops_on_a_refusal() {
    let Some(t) = db().await else { return };
    let more = r#"{"deleted": {"accesstoken": 3, "refreshtoken": 2}, "more": true}"#;
    let (f, core) = fake(&t.env.core, &[(200, more), (200, r#"{"deleted": {"grant": 1}, "more": 0}"#)]).await;
    let counts = ClearTokens.sweep(&core).await.unwrap();
    assert_eq!(counts.to_string(), "calls=2 deleted=6");
    let seen = f.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0], ("maintenance/cleartokens/".to_owned(), json!({"limit": 1000}), "wjx-key".to_owned()));

    let all_more: Vec<(u16, &str)> = vec![(200, more); MAX_ROUNDS + 2];
    let (_, core) = fake(&t.env.core, &all_more).await;
    assert_eq!(ClearTokens.sweep(&core).await.unwrap().to_string(), "calls=10 deleted=50");
    for (reply, want) in [
        ((403, r#"{"detail": "no"}"#), "refused=1 deleted=0"),
        ((503, r#"{"detail": "busy"}"#), "refused=1 deleted=0"),
        ((500, r#"{"detail": "boom"}"#), "unavailable=1 deleted=0"),
        ((200, "not json"), "unavailable=1 deleted=0"),
        ((200, "[1]"), "unavailable=1 deleted=0"),
    ] {
        let (_, core) = fake(&t.env.core, &[reply]).await;
        assert_eq!(ClearTokens.sweep(&core).await.unwrap().to_string(), want, "{reply:?}");
    }
}

#[tokio::test]
async fn the_authserver_jobs_refuse_to_run_unconfigured() {
    let Some(t) = db().await else { return };
    let (_, core) = fake(&t.env.core, &[]).await;
    let mut no_key = (*core.settings).clone();
    no_key.protected_api_key = None;
    let mut no_domain = (*core.settings).clone();
    no_domain.auth_domain = "  ".into();
    for settings in [no_key, no_domain] {
        let mut broken = core.clone();
        broken.settings = Arc::new(settings);
        let err = ClearTokens.sweep(&broken).await.unwrap_err().to_string();
        assert!(err.contains("AUTH_DOMAIN and PROTECTED_API_KEY must be set"), "{err}");
        assert!(Revocations::default().sweep(&broken).await.is_err());
    }
    assert!(truthy(Some(&json!(1))) && !truthy(Some(&json!(0.0))) && !truthy(Some(&json!([]))));
    let rehearsal = ClearTokens.rehearse(&core).await.unwrap_err().to_string();
    assert!(rehearsal.contains("has no dry run"), "{rehearsal}");
}

#[tokio::test]
async fn pending_revocations_are_retried_in_order_and_stop_when_authserver_is_down() {
    let Some(t) = db().await else { return };
    let keys = Revocations { queue: format!("{}:queue", t.env.prefix), since: format!("{}:since", t.env.prefix) };
    let mut redis = t.env.redis.clone();
    let started = chrono::Utc::now().timestamp();
    for (score, user) in [(1, "u1"), (2, "u2"), (3, "u3"), (4, "u4"), (5, "u5"), (6, "u6")] {
        redis::cmd("ZADD").arg(&keys.queue).arg(score).arg(user).query_async::<i64>(&mut redis).await.unwrap();
        redis::cmd("HSET").arg(&keys.since).arg(user).arg(started - 7200).query_async::<i64>(&mut redis).await.unwrap();
    }
    let replies = [
        (200, r#"{"sessions_revoked": 2}"#),
        (404, r#"{"detail": "no such user"}"#),
        (200, r#"{"sessions_revoked": 0}"#),
        (400, r#"{"detail": "bad"}"#),
        (502, r#"{"detail": "down"}"#),
    ];
    let (f, core) = fake(&t.env.core, &replies).await;
    let counts = keys.sweep(&core).await.unwrap();
    let left: Vec<(String, i64)> =
        redis::cmd("ZRANGE").arg(&keys.queue).arg(0).arg(-1).arg("WITHSCORES").query_async(&mut redis).await.unwrap();
    let mut since: Vec<String> = redis::cmd("HKEYS").arg(&keys.since).query_async(&mut redis).await.unwrap();
    redis::cmd("DEL").arg(&keys.queue).arg(&keys.since).query_async::<i64>(&mut redis).await.unwrap();
    assert_eq!(counts.to_string(), "revoked=2 failed=2 unavailable=1 pending=4");
    let users: Vec<&str> = left.iter().map(|(u, _)| u.as_str()).collect();
    assert_eq!(users, ["u6", "u3", "u4", "u5"], "u6 was not tried; the tried ones moved to the back");
    assert!(left[1..].iter().all(|(_, at)| *at >= started), "{left:?}");
    since.sort();
    assert_eq!(since, ["u3", "u4", "u5", "u6"]);
    let seen = f.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 5);
    assert_eq!(seen[0], ("sessions/revoke/".to_owned(), json!({"user_id": "u1"}), "wjx-key".to_owned()));
}

/// Two accounts with the same wallet; only `active` has approved karma on
/// 2001-03-02, `idle` on the day after.
async fn bulk_rows(c: &mut MySqlConnection) -> (String, String, String) {
    let (active, idle) = (user(c, "WJX Bulk").await, user(c, "WJX Idle").await);
    let task: String =
        sqlx::query_scalar("SELECT id FROM task_list ORDER BY id LIMIT 1").fetch_one(&mut *c).await.unwrap();
    for (u, at) in [(&active, "2001-03-02 23:59:59"), (&idle, "2001-03-03 00:00:00")] {
        sqlx::query(
            "INSERT INTO wallet (id, user_id, karma, updated_by, updated_at, created_by, created_at) \
             VALUES (?, ?, 987654, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(id())
        .bind(u)
        .bind(u)
        .bind(u)
        .execute(&mut *c)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO karma_activity_log (id, user_id, task_id, karma, appraiser_approved, updated_by, updated_at, \
             created_by, created_at) VALUES (?, ?, ?, 5, 1, ?, ?, ?, ?)",
        )
        .bind(id())
        .bind(u)
        .bind(&task)
        .bind(u)
        .bind(at)
        .bind(u)
        .bind(at)
        .execute(&mut *c)
        .await
        .unwrap();
    }
    let badge = id();
    sqlx::query(
        "INSERT INTO achievement (id, name, description, tags, type, updated_by, updated_at, created_by, created_at) \
         VALUES (?, 'WJX Bulk', 'wjx', '[]', 'Badge', ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&badge)
    .bind(&active)
    .bind(&active)
    .execute(&mut *c)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO achievement_rule (id, achievement_id, rule_type, conditions, created_by, created_at, updated_at) \
         VALUES (?, ?, 'milestone', '{\"milestone_type\": \"total_karma\", \"required_value\": 987654}', ?, \
         UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(id())
    .bind(&badge)
    .bind(&active)
    .execute(&mut *c)
    .await
    .unwrap();
    (active, idle, badge)
}

#[tokio::test]
async fn the_bulk_check_issues_what_active_users_earned_once() {
    let Some(t) = db().await else { return };
    let core = &t.env.core;
    let mut c = core.pool.acquire().await.unwrap();
    let (active, idle, badge) = bulk_rows(&mut c).await;
    let held = "SELECT COUNT(*) FROM user_achievements_log WHERE user_id = ? AND achievement_id = ?";
    let holds =
        |u: &str| sqlx::query_scalar::<_, i64>(held).bind(u.to_owned()).bind(badge.clone()).fetch_one(&core.pool);

    // The message a producer would queue, pushed onto this test's own list.
    let consumer = t.env.consumer(super::registry().unwrap(), "w").await;
    let (trigger, stop) = crate::stop::channel();
    let running = tokio::spawn(consumer.run(stop));
    let kwargs = json!({"date_from_str": "2001-03-01", "date_to_str": "2001-03-02", "performed_by_id": active});
    t.env.push(&crate::testing::call(achievements::bulk_claim::TASK, json!([]), kwargs)).await;
    let mut issued = false;
    for _ in 0..500 {
        if holds(&active).await.unwrap() == 1 {
            issued = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    trigger.raise();
    tokio::time::timeout(Duration::from_secs(10), running).await.unwrap().unwrap().unwrap();
    t.env.cleanup().await;
    let idle_holds = holds(&idle).await.unwrap();
    let audit = number(&mut c, "SELECT COUNT(*) FROM achievement_audit_log WHERE user_id = ?", &active).await;

    let args = |from: &str, to: &str, by: Option<&str>| BulkArgs {
        date_from_str: from.into(),
        date_to_str: to.into(),
        performed_by_id: by.map(str::to_owned),
    };
    let second = check(core, &args("2001-03-01", "2001-03-02", None)).await;
    let refusals = [
        check(core, &args("2001-3-01", "2001-03-02", None)).await,
        check(core, &args("2001-03-05", "2001-03-02", None)).await,
        check(core, &args("2001-03-01", "2001-04-01", None)).await,
        check(core, &args("2001-03-01", "2001-03-02", Some("wjx-nobody"))).await,
    ]
    .map(|r| r.map(|c| c.to_string()).unwrap_err().to_string());
    for u in [&active, &idle] {
        wipe_user(&mut c, u).await;
    }
    sqlx::query("DELETE FROM achievement_rule WHERE achievement_id = ?").bind(&badge).execute(&mut *c).await.unwrap();
    sqlx::query("DELETE FROM achievement WHERE id = ?").bind(&badge).execute(&mut *c).await.unwrap();

    assert!(issued, "the worker ran the queued check");
    assert_eq!(idle_holds, 0, "only users active in the range are checked");
    assert!(audit >= 1);
    let second = second.unwrap();
    assert_eq!((second.get("users"), second.get("issued")), (1, 0), "nothing is issued twice");
    assert_eq!(refusals[0], achievements::bulk_claim::BAD_DATE);
    assert_eq!(refusals[1], achievements::bulk_claim::BAD_RANGE);
    assert_eq!(refusals[2], achievements::bulk_claim::TOO_LONG);
    assert!(refusals[3].contains("performed_by_id names no account"), "{}", refusals[3]);
    assert_eq!(iso_date("2001-03-01"), chrono::NaiveDate::from_ymd_opt(2001, 3, 1));
    assert_eq!((iso_date("2001-3-1"), iso_date("2001-03-01x")), (None, None));
}
