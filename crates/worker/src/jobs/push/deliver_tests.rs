use chrono::TimeZone;
use serde_json::json;

use super::*;
use crate::jobs::push::fake_fcm::Fake;
use crate::jobs::push::test_rows::{device, logged, prefs, push_ctx, token, token_state};
use crate::jobs::test_ctx::{drop_user, new_user};
use crate::testing::Env;

fn message(title: &str) -> Message {
    Message {
        title: title.into(),
        body: "Body".into(),
        route: Some("/r".into()),
        data: Map::new(),
        variant: Some("V:a".into()),
    }
}

fn plan(user: &str, key: &str) -> Plan {
    Plan { user: user.into(), message: message("Hello"), key: key.into() }
}

const ACTIVITY: Options<'static> = Options {
    source: Source::Activity,
    kind: "LC_INVITE",
    campaign_id: None,
    checks: Checks { category: Some("LC"), respect_quiet_hours: true, defer_in_quiet_hours: true },
};

#[test]
fn skips_add_up() {
    let mut d = Delivered::default();
    d.skipped.insert("no_device", 2);
    d.skipped.insert("skipped_pref", 3);
    assert_eq!(d.skipped_total(), 5);
}

#[tokio::test]
async fn one_chunk_sends_once_per_user_and_keeps_the_books() {
    let Some(env) = Env::new().await else { return };
    let fake = Fake::start().await;
    let ctx = push_ctx(&env, &fake);
    let fcm = Fcm::new(&ctx.core.settings, ctx.core.http.clone());
    let config = super::super::config(&ctx.core).await.unwrap();
    let (ok, dead, muted, bare, quiet) = (
        new_user(&env, "py-ok").await,
        new_user(&env, "py-dead").await,
        new_user(&env, "py-muted").await,
        new_user(&env, "py-bare").await,
        new_user(&env, "py-quiet").await,
    );
    for u in [&ok, &dead, &bare] {
        prefs(&env, u, 0, 0, "Asia/Kolkata", "[]").await;
    }
    prefs(&env, &muted, 0, 0, "Asia/Kolkata", r#"["LC"]"#).await;
    // Quiet all day long but the hour after the end: quiet now whatever the hour.
    let now = Utc::now();
    let hour =
        i16::try_from(now.with_timezone(&chrono_tz::Asia::Kolkata).format("%H").to_string().parse::<u32>().unwrap())
            .unwrap();
    prefs(&env, &quiet, hour, (hour + 1) % 24, "Asia/Kolkata", "[]").await;
    let (t_ok, t_ok2, t_dead, t_soft) = (token("ok"), token("ok"), token("dead"), token("soft"));
    device(&env, &ok, &t_ok, None).await;
    device(&env, &ok, &t_ok2, None).await;
    device(&env, &dead, &t_dead, None).await;
    device(&env, &dead, &t_soft, None).await;
    device(&env, &muted, &token("ok"), None).await;
    device(&env, &quiet, &token("ok"), None).await;
    let key = format!("K:{}", env.prefix);
    let plans = vec![
        plan(&ok, &key),
        plan(&ok, &key),
        plan(&dead, &key),
        plan(&muted, &key),
        plan(&bare, &key),
        plan(&quiet, &key),
    ];

    let done = deliver(&ctx.core, &fcm, &config, plans.clone(), &ACTIVITY, now).await.unwrap();
    assert_eq!((done.sent, done.failed, done.retry_after), (1, 1, 0));
    assert_eq!(done.skipped, BTreeMap::from([("no_device", 1), ("skipped_pref", 1)]));
    assert_eq!(done.deferred.len(), 1);
    assert_eq!(done.deferred[0].0, quiet);
    let local = done.deferred[0].1.with_timezone(&chrono_tz::Asia::Kolkata);
    assert_eq!(local.format("%M:%S").to_string(), "00:00", "quiet ends on a whole local hour");
    let mut want = vec![t_ok.clone(), t_ok2.clone()];
    want.sort();
    assert_eq!(fake.tokens(), want, "both devices of the user, nobody else");
    let (_, sent) = &fake.got()[0];
    assert_eq!(sent["notification"], json!({"title": "Hello", "body": "Body"}));
    assert_eq!(sent["data"]["dedupe_key"], json!(key));
    assert_eq!((sent["data"]["kind"].as_str(), sent["data"]["source"].as_str()), (Some("LC_INVITE"), Some("activity")));
    assert_eq!(logged(&env, &ok).await, [(key.clone(), "sent".into(), "activity".into())]);
    assert_eq!(logged(&env, &dead).await, [(key.clone(), "failed".into(), "activity".into())]);
    let skip = format!("{key}~skipped_pref:{}", now.format("%Y%m%d%H"));
    assert_eq!(logged(&env, &muted).await, [(skip, "skipped_pref".into(), "activity".into())]);
    assert!(logged(&env, &quiet).await.is_empty(), "a deferral writes no row");
    assert_eq!(token_state(&env, &t_dead).await, (false, 0), "a dead token is retired");
    assert_eq!(token_state(&env, &t_soft).await, (true, 1), "another failure is counted");

    let again = deliver(&ctx.core, &fcm, &config, plans, &ACTIVITY, now).await.unwrap();
    assert_eq!((again.sent, again.failed), (0, 0), "a re-run sends nobody twice");
    assert_eq!(fake.got().len(), 2);
    for u in [ok, dead, muted, bare, quiet] {
        drop_user(&env, &u).await;
    }
}

#[tokio::test]
async fn two_deliveries_at_once_send_one_push() {
    let Some(env) = Env::new().await else { return };
    let fake = Fake::start().await;
    let ctx = push_ctx(&env, &fake);
    let fcm = Fcm::new(&ctx.core.settings, ctx.core.http.clone());
    let config = super::super::config(&ctx.core).await.unwrap();
    let user = new_user(&env, "py-race").await;
    prefs(&env, &user, 0, 0, "Asia/Kolkata", "[]").await;
    device(&env, &user, &token("ok"), None).await;
    let key = format!("R:{}", env.prefix);
    let now = Utc::now();
    let one = deliver(&ctx.core, &fcm, &config, vec![plan(&user, &key)], &ACTIVITY, now);
    let two = deliver(&ctx.core, &fcm, &config, vec![plan(&user, &key)], &ACTIVITY, now);
    let (a, b) = tokio::join!(one, two);
    assert_eq!(a.unwrap().sent + b.unwrap().sent, 1, "the claim lets one delivery win (W5-CEL-8)");
    assert_eq!(fake.got().len(), 1);
    drop_user(&env, &user).await;
}

#[tokio::test]
async fn unconfigured_push_and_empty_plans_send_nothing() {
    let Some(env) = Env::new().await else { return };
    let fake = Fake::start().await;
    let off = crate::jobs::test_ctx::ctx(&env, 0, |s| s.push_configured = false);
    let fcm = Fcm::new(&off.core.settings, off.core.http.clone());
    let config = json!({"global": notify::push::config::defaults::GLOBAL.clone()});
    let at = Utc.with_ymd_and_hms(2026, 1, 1, 6, 30, 0).unwrap();
    let done = deliver(&off.core, &fcm, &config, vec![plan("u1", "k"), plan("u2", "k"), plan("", "k")], &ACTIVITY, at)
        .await
        .unwrap();
    assert_eq!(done.skipped, BTreeMap::from([("skipped_disabled", 2)]));
    let none = deliver(&off.core, &fcm, &config, vec![plan("u1", "")], &ACTIVITY, at).await.unwrap();
    assert_eq!(none, Delivered::default());
    assert!(fake.got().is_empty(), "no FCM call");
}

#[tokio::test]
async fn a_spent_budget_sends_nothing_and_says_how_long_to_wait() {
    let Some(env) = Env::new().await else { return };
    let fake = Fake::start().await;
    let ctx = push_ctx(&env, &fake);
    let fcm = Fcm::new(&ctx.core.settings, ctx.core.http.clone());
    let mut config = super::super::config(&ctx.core).await.unwrap();
    config["global"]["max_per_minute"] = json!(3);
    config["global"]["kill_switch"] = json!(false);
    // A minute of its own, long past, so no other test shares the counter.
    let secs = 978_307_200 + i64::from(uuid::Uuid::new_v4().as_fields().1) * 60 + 50;
    let at = Utc.timestamp_opt(secs, 0).unwrap();
    let user = new_user(&env, "py-budget").await;
    prefs(&env, &user, 0, 0, "Asia/Kolkata", "[]").await;
    for _ in 0..2 {
        device(&env, &user, &token("ok"), None).await;
    }
    assert_eq!(reserve(&ctx.core, &config["global"], 0, at).await, None, "nothing to reserve");
    let first = deliver(&ctx.core, &fcm, &config, vec![plan(&user, "B:1")], &ACTIVITY, at).await.unwrap();
    assert_eq!((first.sent, first.retry_after), (1, 0));
    let second = deliver(&ctx.core, &fcm, &config, vec![plan(&user, "B:2")], &ACTIVITY, at).await.unwrap();
    assert_eq!((second.sent, second.retry_after), (0, 10), "4 of 3 sends: wait for the next minute");
    assert_eq!(logged(&env, &user).await.len(), 1, "nothing was claimed");
    assert_eq!(fake.got().len(), 2);
    let mut conn = env.redis.clone();
    let key = platform::django_cache::DjangoCache::key(&notify::push::sender::window(secs).0);
    let _: redis::RedisResult<i64> = redis::cmd("DEL").arg(key).query_async(&mut conn).await;
    drop_user(&env, &user).await;
}
