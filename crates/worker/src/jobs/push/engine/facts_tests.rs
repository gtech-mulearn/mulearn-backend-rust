use chrono::{NaiveDate, TimeZone};
use notify::push::config::defaults::{GLOBAL, RULES};
use serde_json::json;

use super::*;
use crate::jobs::push::engine::test_world::World;
use crate::jobs::push::test_rows::{device, prefs, token};
use crate::testing::Env;

fn t(d: u32, h: u32) -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2030, 1, d).unwrap().and_hms_opt(h, 0, 0).unwrap()
}

fn row(user: &str, tz: Option<&str>, seen: Option<NaiveDateTime>, src: i64) -> FactRow {
    (user.to_owned(), tz.map(str::to_owned), seen, src)
}

fn config() -> Value {
    json!({"global": GLOBAL.clone(), "rules": RULES.clone()})
}

#[test]
fn the_latest_device_s_zone_wins_then_a_set_preference() {
    let rows = vec![
        row("a", Some("America/New_York"), Some(t(14, 9)), 0),
        row("a", Some("Europe/London"), Some(t(10, 9)), 0),
        row("b", None, Some(t(12, 9)), 0),
        row("c", Some("Asia/Dubai"), Some(t(11, 9)), 0),
        row("b", Some("Asia/Tokyo"), None, 1),
        row("c", Some(""), None, 1),
        row("d", Some("UTC"), None, 1),
        row("e", Some(""), None, 1),
    ];
    let f = Facts::from_rows(rows, Some("Asia/Kolkata"));
    let tz = |u: &str| f.tz_of.get(u).cloned().flatten();
    assert_eq!(tz("a").as_deref(), Some("America/New_York"));
    assert_eq!(tz("b").as_deref(), Some("Asia/Tokyo"), "a preference overrides the device");
    assert_eq!(tz("c").as_deref(), Some("Asia/Dubai"), "an empty preference keeps the device's");
    assert_eq!(tz("d").as_deref(), Some("UTC"), "no device: the preference");
    assert_eq!((f.tz_of.get("e"), tz("e")), (Some(&None), None));
    assert_eq!(f.last_seen.get("a"), Some(&t(14, 9).and_utc()));
    assert_eq!(f.last_seen.len(), 3);
    assert_eq!((f.zone("e"), f.zone("nobody")), (chrono_tz::Asia::Kolkata, chrono_tz::Asia::Kolkata));
    let f = Facts::from_rows(vec![row("x", None, Some(t(1, 1)), 0)], Some("Europe/Paris"));
    assert_eq!(f.zone("x"), chrono_tz::Europe::Paris, "a device without a zone takes the default");
}

#[test]
fn the_slot_is_each_user_s_nudge_hour_in_their_zone() {
    let users: Vec<String> = (0..40).map(|i| format!("user-{i}")).collect();
    let utc = Facts { tz_of: users.iter().map(|u| (u.clone(), Some("UTC".to_owned()))).collect(), ..Facts::default() };
    let global = &GLOBAL;
    let mut seen = 0;
    for h in 0..24 {
        let now = Utc.with_ymd_and_hms(2030, 1, 15, h, 0, 0).unwrap();
        let slot = in_slot(&users, now, global, &utc);
        assert!(slot.iter().all(|u| policy::nudge_hour(u, 10, 20) == i64::from(h)));
        assert!((10..20).contains(&h) || slot.is_empty());
        seen += slot.len();
    }
    assert_eq!(seen, users.len(), "each user has exactly one slot a day");
    // The same users in Kolkata are 5.5 hours ahead.
    let u = &users[0];
    let hour = policy::nudge_hour(u, 10, 20) as u32;
    let ist = Facts::default();
    let now = Utc.with_ymd_and_hms(2030, 1, 15, hour, 0, 0).unwrap() - Duration::minutes(330);
    assert!(in_slot(std::slice::from_ref(u), now, global, &ist).contains(u));
}

#[tokio::test]
async fn facts_come_from_active_devices_and_preferences() {
    let Some(env) = Env::new().await else { return };
    let mut w = World::new(&env).await;
    let (ua, ub, uc) = (w.user("eng-fa").await, w.user("eng-fb").await, w.user("eng-fc").await);
    device(&env, &ua, &token("eng"), Some("Europe/London")).await;
    w.seen(&ua, t(10, 9)).await;
    device(&env, &ua, &token("eng"), Some("America/New_York")).await;
    sqlx::query("UPDATE user_push_device SET last_seen_at = ? WHERE user_id = ? AND timezone = 'America/New_York'")
        .bind(t(14, 9))
        .bind(&ua)
        .execute(&env.core.pool)
        .await
        .unwrap();
    device(&env, &ub, &token("eng"), None).await;
    w.seen(&ub, t(12, 9)).await;
    prefs(&env, &ub, 0, 0, "Asia/Tokyo", "[]").await;
    prefs(&env, &uc, 0, 0, "UTC", "[]").await;
    let off = token("eng");
    device(&env, &uc, &off, Some("Asia/Dubai")).await;
    sqlx::query("UPDATE user_push_device SET is_active = 0 WHERE token = ?")
        .bind(&off)
        .execute(&env.core.pool)
        .await
        .unwrap();
    let mut conn = env.core.pool.acquire().await.unwrap();
    let f = Facts::load(&mut conn, &[ua.clone(), ub.clone(), uc.clone()], &GLOBAL).await.unwrap();
    assert_eq!(f.zone(&ua), chrono_tz::America::New_York);
    assert_eq!(f.zone(&ub), chrono_tz::Asia::Tokyo);
    assert_eq!(f.zone(&uc), chrono_tz::UTC, "an inactive device is ignored");
    assert_eq!(
        (f.last_seen.get(&ua), f.last_seen.get(&ub), f.last_seen.get(&uc)),
        (Some(&t(14, 9).and_utc()), Some(&t(12, 9).and_utc()), None)
    );
    assert_eq!(Facts::load(&mut conn, &[], &GLOBAL).await.unwrap(), Facts::default());
    drop(conn);
    w.drop_all().await;
}

#[tokio::test]
async fn history_is_the_newest_sent_engagement_push_and_the_unopened_run() {
    let Some(env) = Env::new().await else { return };
    let mut w = World::new(&env).await;
    let (u, fresh) = (w.user("eng-hi").await, w.user("eng-hi2").await);
    let now = t(15, 12).and_utc();
    let ago = |h: i64| (now - Duration::hours(h)).naive_utc();
    w.logged(&u, ("engagement", "sent", None), ago(2), None).await;
    w.logged(&u, ("engagement", "sent", None), ago(5), None).await;
    w.logged(&u, ("engagement", "sent", None), ago(9), Some(ago(8))).await;
    w.logged(&u, ("engagement", "sent", None), ago(20), None).await;
    w.logged(&u, ("activity", "sent", None), ago(1), None).await;
    w.logged(&u, ("engagement", "skipped_cap", None), ago(1), None).await;
    w.logged(&u, ("engagement", "sent", None), ago(15 * 24), None).await;
    let mut conn = env.core.pool.acquire().await.unwrap();
    let got = history(&mut conn, &[u.clone(), fresh.clone()], now, 14).await.unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[&u], History { last_sent_at: Some(ago(2).and_utc()), unopened_in_a_row: 2 });
    assert!(history(&mut conn, &[], now, 14).await.unwrap().is_empty());
    drop(conn);
    w.drop_all().await;
}

#[tokio::test]
async fn candidates_for_runs_comeback_only_in_the_user_s_slot() {
    let Some(env) = Env::new().await else { return };
    let mut w = World::new(&env).await;
    let u = w.user("eng-cf").await;
    device(&env, &u, &token("eng"), Some("UTC")).await;
    let hour = policy::nudge_hour(&u, 10, 20) as u32;
    let now = Utc.with_ymd_and_hms(2030, 1, 15, hour, 0, 0).unwrap();
    w.seen(&u, (now - Duration::days(4)).naive_utc()).await;
    w.logged(&u, ("engagement", "sent", None), (now - Duration::days(2)).naive_utc(), None).await;
    let mut conn = env.core.pool.acquire().await.unwrap();
    let users = std::slice::from_ref(&u);
    let (found, history) = candidates_for(&mut conn, users, now, &config()).await.unwrap();
    let c = &found[&u][0];
    assert_eq!((c.rule, found[&u].len()), ("COMEBACK", 1));
    assert_eq!(c.dedupe_key, format!("COMEBACK:3:{}", (now - Duration::days(4)).format("%Y%m%d")));
    assert_eq!(history[&u].last_sent_at, Some((now - Duration::days(2)).naive_utc().and_utc()));
    // An hour later is out of the slot; COMEBACK switched off finds nothing either.
    let (found, history) = candidates_for(&mut conn, users, now + Duration::hours(1), &config()).await.unwrap();
    assert!(found.is_empty() && history.is_empty());
    let mut off = config();
    off["rules"]["COMEBACK"]["enabled"] = json!(false);
    assert!(candidates_for(&mut conn, users, now, &off).await.unwrap().0.is_empty());
    drop(conn);
    w.drop_all().await;
}
