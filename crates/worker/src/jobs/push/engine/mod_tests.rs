use chrono::{Duration as Span, TimeZone};
use serde_json::Map;

use super::variants::{clock, render_variant, rule_variants};
use super::*;
use crate::jobs::push::fake_fcm::Fake;
use crate::jobs::push::test_rows::{device, logged, prefs, push_ctx, queued, token};
use crate::jobs::test_ctx::ctx;
use crate::registry::bind;
use crate::testing::Env;
use test_world::World;

#[test]
fn run_times_read_and_write_as_python_isoformat() {
    let t = Utc.with_ymd_and_hms(2026, 12, 26, 10, 5, 0).unwrap();
    assert_eq!(iso(t), "2026-12-26T10:05:00+00:00");
    let fine = t + Span::microseconds(123_456);
    assert_eq!(iso(fine), "2026-12-26T10:05:00.123456+00:00");
    assert_eq!(iso(t + Span::microseconds(5)), "2026-12-26T10:05:00.000005+00:00");
    assert_eq!(parse_iso(&iso(fine)), Some(fine));
    assert_eq!(parse_iso(&iso(t)), Some(t));
    for text in
        ["2026-12-26T10:05:00Z", "2026-12-26T10:05:00", "2026-12-26 10:05:00+00:00", " 2026-12-26T15:35:00+05:30 "]
    {
        assert_eq!(parse_iso(text), Some(t), "{text}");
    }
    assert_eq!(parse_iso("2026-12-26T10:05:00.123456"), Some(fine));
    for bad in ["", "yesterday", "2026-12-26", "2026-13-26T10:05:00+00:00"] {
        assert_eq!(parse_iso(bad), None, "{bad}");
    }
}

#[test]
fn the_kill_switch_stops_the_run() {
    assert!(stopped(&json!({"kill_switch": true})));
    assert!(stopped(&json!({"kill_switch": 1})));
    assert!(!stopped(&json!({"kill_switch": false})));
    assert!(!stopped(&json!({"kill_switch": ""})));
    assert!(!stopped(&json!({})));
}

#[test]
fn chunks_bind_the_producer_s_arguments() {
    let task = chunk_task(&["a".into(), "b".into()], "2026-12-26T10:05:00+00:00");
    assert_eq!((task.name, task.args.clone()), (CHUNK, vec![json!(["a", "b"]), json!("2026-12-26T10:05:00+00:00")]));
    let args: ChunkArgs = bind(EngagementChunk::PARAMS, task.args, Map::new()).unwrap();
    assert_eq!(
        (args.user_ids, args.now_iso.as_str()),
        (vec!["a".to_owned(), "b".to_owned()], "2026-12-26T10:05:00+00:00")
    );
    assert!(bind::<ChunkArgs>(EngagementChunk::PARAMS, vec![json!("a"), json!("t")], Map::new()).is_err());
    assert_eq!((OPTIONS.source, OPTIONS.kind, OPTIONS.campaign_id), (Source::Engagement, "ENGAGEMENT", None));
    assert!(
        OPTIONS.checks.respect_quiet_hours && !OPTIONS.checks.defer_in_quiet_hours && OPTIONS.checks.category.is_none()
    );
    assert_eq!((RunEngagement::RETRY, RunEngagement::EXCLUSIVE), (Retry::NEVER, true));
}

#[tokio::test]
async fn a_run_queues_pages_of_users_five_seconds_apart() {
    let Some(env) = Env::new().await else { return };
    let mut w = World::new(&env).await;
    let mut mine = Vec::new();
    for tag in ["eng-q1", "eng-q2", "eng-q3"] {
        let u = w.user(tag).await;
        device(&env, &u, &token("eng"), None).await;
        mine.push(u);
    }
    let total: i64 = sqlx::query_scalar("SELECT COUNT(DISTINCT user_id) FROM user_push_device WHERE is_active = 1")
        .fetch_one(&env.core.pool)
        .await
        .unwrap();
    let size = usize::try_from(total).unwrap().div_ceil(3).max(1);
    let c = ctx(&env, 0, |_| {});
    let now = Utc::now();
    let n = queue_chunks(&c, size, now).await.unwrap();
    let mut chunks = queued(&env, CHUNK).await;
    chunks.sort_by_key(|m| m.eta);
    assert_eq!(chunks.len(), n);
    assert!(n >= 2, "{total} users in pages of {size}");
    let mut all: Vec<String> = Vec::new();
    for (i, m) in chunks.iter().enumerate() {
        let wait = m.eta.map(|t| (t - now).num_milliseconds());
        assert!(wait.is_none() == (i == 0), "only the first page runs at once");
        assert!(wait.is_none_or(|ms| (ms - 5000 * i as i64).abs() <= 1), "page {i} waits 5 s more: {wait:?}");
        assert_eq!(m.args[1], json!(iso(now)));
        let page: Vec<String> = serde_json::from_value(m.args[0].clone()).unwrap();
        assert!(page.len() == size || i == n - 1, "only the last page is short");
        all.extend(page);
    }
    let distinct: std::collections::HashSet<&String> = all.iter().collect();
    assert_eq!(distinct.len(), all.len(), "no user is in two pages");
    assert!(mine.iter().all(|u| all.contains(u)));
    w.drop_all().await;
    env.cleanup().await;
}

#[tokio::test]
async fn a_meeting_in_90_minutes_is_pushed_once() {
    let Some(env) = Env::new().await else { return };
    let fake = Fake::start().await;
    let c = push_ctx(&env, &fake);
    let mut w = World::new(&env).await;
    let u = w.user("eng-e2e").await;
    let tok = token("eng");
    device(&env, &u, &tok, Some("UTC")).await;
    prefs(&env, &u, 0, 0, "UTC", "[]").await;
    let circle = w.circle("E2E Circle").await;
    w.member(&u, &circle, Some(true)).await;
    let now = Utc::now();
    let starts = now + Span::minutes(90);
    let meeting = w.meeting(&circle, "Standup", starts.naive_utc()).await;
    let job = EngagementChunk { fcm: SharedFcm::default() };
    let args = || ChunkArgs { user_ids: vec![u.clone()], now_iso: iso(now) };
    job.run(&c, args()).await.unwrap();
    let key = format!("MEETING_SOON:{meeting}");
    assert_eq!(fake.tokens(), std::slice::from_ref(&tok));
    assert_eq!(logged(&env, &u).await, [(key.clone(), "sent".to_owned(), "engagement".to_owned())]);
    let (variant, title, route): (String, String, String) =
        sqlx::query_as("SELECT variant, title, route FROM push_delivery_log WHERE user_id = ? AND dedupe_key = ?")
            .bind(&u)
            .bind(&key)
            .fetch_one(&env.core.pool)
            .await
            .unwrap();
    assert_eq!(route, format!("/meetings/{meeting}"));
    let version = variant.strip_prefix("MEETING_SOON:").expect("a MEETING_SOON version");
    let versions = rule_variants("MEETING_SOON", &notify::push::config::defaults::RULES["MEETING_SOON"]);
    let v = versions.iter().find(|v| v["key"] == version).expect("a default version");
    let time = clock(&starts.with_timezone(&chrono_tz::UTC));
    let values =
        select::Values::from([("circle", json!("E2E Circle")), ("meeting", json!("Standup")), ("time", json!(time))]);
    assert_eq!(title, render_variant("MEETING_SOON", v, &values).0);
    let (_, sent) = &fake.got()[0];
    assert_eq!(
        (sent["notification"]["title"].as_str(), sent["data"]["dedupe_key"].as_str()),
        (Some(title.as_str()), Some(key.as_str()))
    );
    // The next run of the same chunk sends nothing new.
    job.run(&c, args()).await.unwrap();
    assert_eq!(fake.got().len(), 1);
    assert_eq!(logged(&env, &u).await.len(), 1);
    w.drop_all().await;
    env.cleanup().await;
}

#[tokio::test]
async fn a_chunk_with_nothing_to_say_plans_nothing_and_a_bad_time_fails() {
    let Some(env) = Env::new().await else { return };
    let mut w = World::new(&env).await;
    let u = w.user("eng-quiet").await;
    device(&env, &u, &token("eng"), Some("UTC")).await;
    let config = json!({"global": notify::push::config::defaults::GLOBAL.clone(),
                        "rules": notify::push::config::defaults::RULES.clone()});
    let plans = plan(&env.core, &config, std::slice::from_ref(&u), Utc::now(), &mut |_| 0).await.unwrap();
    assert!(plans.is_empty(), "a user seen just now with nothing coming up");
    let c = ctx(&env, 0, |_| {});
    let job = EngagementChunk { fcm: SharedFcm::default() };
    let err = job.run(&c, ChunkArgs { user_ids: vec![u.clone()], now_iso: "soon".into() }).await.unwrap_err();
    assert!(!err.retryable());
    w.drop_all().await;
}
