use chrono::TimeZone;
use notify::push::config::defaults::RULES;

use super::*;
use crate::jobs::push::engine::test_world::World;
use crate::testing::Env;

/// The tests' clock: 15 Jan 2030, 10:00 UTC.
fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2030, 1, 15, 10, 0, 0).unwrap()
}

fn facts(zones: &[(&str, Option<&str>)]) -> Facts {
    Facts { tz_of: zones.iter().map(|(u, z)| ((*u).to_owned(), z.map(str::to_owned))).collect(), ..Facts::default() }
}

fn names(users: &[&str]) -> Vec<String> {
    users.iter().map(|u| (*u).to_owned()).collect()
}

fn keys(found: &Found, user: &str) -> Vec<String> {
    found.get(user).into_iter().flatten().map(|c| c.dedupe_key.clone()).collect()
}

#[test]
fn routes_fill_the_id() {
    assert_eq!(route("MEETING_SOON", "m1"), "/meetings/m1");
    assert_eq!(route("EVENT_SOON", "e1"), "/events/e1");
    assert_eq!((route("STREAK_RESCUE", ""), route("COMEBACK", "x")), ("/tasks".to_owned(), "/tasks".to_owned()));
    assert_eq!(route("NOPE", "x"), "");
}

#[test]
fn the_evening_window_is_local() {
    let f =
        facts(&[("utc", Some("UTC")), ("ist", Some("Asia/Kolkata")), ("ny", Some("America/New_York")), ("none", None)]);
    let users = names(&["utc", "ist", "ny", "none"]);
    // 13:00 UTC is 18:30 in Kolkata (also the zone of a user without one).
    let at = Utc.with_ymd_and_hms(2030, 1, 15, 13, 0, 0).unwrap();
    assert_eq!(in_window(&users, at, &RULES["STREAK_RESCUE"], &f), names(&["ist", "none"]));
    let all = serde_json::json!({"local_hour_start": 0, "local_hour_end": 24});
    assert_eq!(in_window(&users, at, &all, &f).len(), 4);
    // 23:00 UTC is 18:00 in New York; 20:00 is outside (end exclusive).
    assert_eq!(in_window(&users, at + Duration::hours(10), &RULES["STREAK_RESCUE"], &f), names(&["ny"]));
    assert_eq!(in_window(&users, at + Duration::hours(12), &RULES["STREAK_RESCUE"], &f), Vec::<String>::new());
}

#[test]
fn away_users_get_their_tier_and_a_zero_tier_is_none() {
    let seen = |days: i64| now() - Duration::days(days) + Duration::minutes(1);
    let last = BTreeMap::from([
        ("a".to_owned(), seen(10)),
        ("b".to_owned(), seen(2)),
        ("c".to_owned(), now() - Duration::days(3)),
        ("d".to_owned(), seen(1)),
    ]);
    let users = names(&["a", "b", "c", "d", "unknown"]);
    let got = away(&users, now(), &[3, 7, 14, 30], &last);
    assert_eq!(got, vec![("a".to_owned(), 7, seen(10)), ("c".to_owned(), 3, now() - Duration::days(3))]);
    assert!(away(&users, now(), &[0, 30], &last).is_empty(), "tier 0 is falsy in Django");
    assert!((days_since(now(), now() - Duration::hours(36)) - 1.5).abs() < 1e-9);
}

#[tokio::test]
async fn meeting_soon_finds_accepted_members_of_a_circle_meeting_in_the_window() {
    let Some(env) = Env::new().await else { return };
    let mut w = World::new(&env).await;
    let (member, pending, outsider) = (w.user("eng-ms").await, w.user("eng-ms2").await, w.user("eng-ms3").await);
    let circle = w.circle("Rust Circle").await;
    w.member(&member, &circle, Some(true)).await;
    w.member(&pending, &circle, None).await;
    let at = |m: i64| (now() + Duration::minutes(m)).naive_utc();
    let first = w.meeting(&circle, "Week 3", at(90)).await;
    w.meeting(&circle, "Week 3 again", at(100)).await;
    w.meeting(&circle, "Too soon", at(30)).await;
    w.meeting(&circle, "Too late", at(120)).await;
    let other = w.circle("Quiet Circle").await;
    w.member(&outsider, &other, Some(true)).await;
    let f = facts(&[(member.as_str(), Some("UTC"))]);
    let mut conn = env.core.pool.acquire().await.unwrap();
    let users = vec![member.clone(), pending.clone(), outsider.clone()];
    let found = meeting_soon(&mut conn, &users, now(), &RULES["MEETING_SOON"], &f).await.unwrap();
    assert_eq!(found.keys().collect::<Vec<_>>(), [&member]);
    let c = &found[&member][0];
    assert_eq!(
        (c.rule, c.urgent, c.weight, c.dedupe_key.clone()),
        ("MEETING_SOON", true, 100, format!("MEETING_SOON:{first}"))
    );
    assert_eq!(c.message.route, Some(format!("/meetings/{first}")));
    assert_eq!(c.values["time"], "11:30 AM");
    assert_eq!((c.values["circle"].as_str(), c.values["meeting"].as_str()), (Some("Rust Circle"), Some("Week 3")));
    assert_eq!(
        (c.message.title.as_str(), c.message.body.as_str()),
        ("Rust Circle meets soon", "Week 3 starts at 11:30 AM. See you there.")
    );
    // The clock is the member's own (Kolkata when unknown).
    let found = meeting_soon(&mut conn, &users, now(), &RULES["MEETING_SOON"], &Facts::default()).await.unwrap();
    assert_eq!(found[&member][0].values["time"], "5:00 PM");
    drop(conn);
    w.drop_all().await;
}

#[tokio::test]
async fn event_soon_finds_live_events_people_are_interested_in() {
    let Some(env) = Env::new().await else { return };
    let mut w = World::new(&env).await;
    let (fan, ist) = (w.user("eng-es").await, w.user("eng-es2").await);
    let at = |h: i64| (now() + Duration::hours(h)).naive_utc();
    let today = w.event("Hack Night", at(2), "draft", false).await;
    let tomorrow = w.event("Demo Day", at(22), "published", false).await;
    let cancelled = w.event("Called Off", at(3), "cancelled", false).await;
    let deleted = w.event("Gone", at(4), "published", true).await;
    let later = w.event("Next Week", at(30), "published", false).await;
    for e in [&today, &tomorrow, &cancelled, &deleted, &later] {
        w.interest(e, &fan).await;
    }
    w.interest(&today, &ist).await;
    let f = facts(&[(fan.as_str(), Some("UTC")), (ist.as_str(), Some("Asia/Kolkata"))]);
    let mut conn = env.core.pool.acquire().await.unwrap();
    let found = event_soon(&mut conn, &[fan.clone(), ist.clone()], now(), &RULES["EVENT_SOON"], &f).await.unwrap();
    assert_eq!(keys(&found, &fan), [format!("EVENT_SOON:{today}"), format!("EVENT_SOON:{tomorrow}")]);
    let whens: Vec<&Value> = found[&fan].iter().map(|c| &c.values["when"]).collect();
    assert_eq!(whens, ["today at 12:00 PM", "tomorrow at 8:00 AM"]);
    let c = &found[&ist][0];
    assert_eq!(
        (c.values["when"].as_str(), c.message.route.clone()),
        (Some("today at 5:30 PM"), Some(format!("/events/{today}")))
    );
    assert_eq!((c.weight, c.urgent), (80, true));
    assert_eq!(c.message.title, "Hack Night is coming up");
    drop(conn);
    w.drop_all().await;
}

#[tokio::test]
async fn streak_rescue_finds_a_streak_that_ends_yesterday() {
    let Some(env) = Env::new().await else { return };
    let mut w = World::new(&env).await;
    let (keeper, done, short) = (w.user("eng-sr").await, w.user("eng-sr2").await, w.user("eng-sr3").await);
    let task = w.task(true, now().naive_utc()).await;
    let ago = |h: i64| (now() - Duration::hours(h)).naive_utc();
    for (user, hours) in [(&keeper, vec![24, 48]), (&done, vec![1, 24, 48]), (&short, vec![24, 72])] {
        for h in hours {
            w.karma(user, &task, ago(h)).await;
        }
    }
    let users = vec![keeper.clone(), done.clone(), short.clone()];
    let f = facts(&[(keeper.as_str(), Some("UTC")), (done.as_str(), Some("UTC")), (short.as_str(), Some("UTC"))]);
    let all_day = serde_json::json!({"min_streak_days": 2, "local_hour_start": 0, "local_hour_end": 24, "weight": 70,
                                     "variants": RULES["STREAK_RESCUE"]["variants"].clone()});
    let mut conn = env.core.pool.acquire().await.unwrap();
    let found = streak_rescue(&mut conn, &users, now(), &all_day, &f).await.unwrap();
    assert_eq!(found.keys().collect::<Vec<_>>(), [&keeper]);
    let c = &found[&keeper][0];
    assert_eq!((c.dedupe_key.as_str(), c.urgent, c.weight), ("STREAK_RESCUE:2030-01-15", false, 70));
    assert_eq!(
        (c.values["days"].clone(), c.values["days_plus_one"].clone()),
        (serde_json::json!(2), serde_json::json!(3))
    );
    assert_eq!(c.message.route.as_deref(), Some("/tasks"));
    // 10:00 UTC is outside the default 18-20 window.
    assert!(streak_rescue(&mut conn, &users, now(), &RULES["STREAK_RESCUE"], &f).await.unwrap().is_empty());
    drop(conn);
    w.drop_all().await;
}

#[tokio::test]
async fn comeback_counts_new_active_tasks_in_the_user_s_groups() {
    let Some(env) = Env::new().await else { return };
    let mut w = World::new(&env).await;
    let (member, loner, recent) = (w.user("eng-cb").await, w.user("eng-cb2").await, w.user("eng-cb3").await);
    w.join_group(&member).await;
    w.join_group(&recent).await;
    let ago = |d: i64| (now() - Duration::days(d)).naive_utc();
    for (active, days) in [(true, 5), (true, 3), (false, 2), (true, 12)] {
        w.task(active, ago(days)).await;
    }
    let seen = BTreeMap::from([
        (member.clone(), now() - Duration::days(10)),
        (loner.clone(), now() - Duration::days(10) - Duration::hours(5)),
        (recent.clone(), now() - Duration::days(1)),
    ]);
    let users = vec![member.clone(), loner.clone(), recent.clone()];
    let mut conn = env.core.pool.acquire().await.unwrap();
    let found = comeback(&mut conn, &users, now(), &RULES["COMEBACK"], &seen).await.unwrap();
    assert_eq!(found.len(), 2, "one day away is no tier");
    let c = &found[&member][0];
    assert_eq!((c.dedupe_key.as_str(), c.urgent, c.weight), ("COMEBACK:7:20300105", false, 50));
    assert_eq!((c.values["count"].clone(), c.values["days"].clone()), (serde_json::json!(2), serde_json::json!(10)));
    assert_eq!(c.message.body, "2 new tasks since you left. Pick one up.");
    let c = &found[&loner][0];
    assert_eq!((c.dedupe_key.as_str(), c.values["count"].clone()), ("COMEBACK:7:20300105", serde_json::json!(0)));
    assert_eq!(c.message.body, "It's been 10 days. Your next task is waiting.");
    assert!(comeback(&mut conn, &users, now(), &RULES["COMEBACK"], &BTreeMap::new()).await.unwrap().is_empty());
    drop(conn);
    w.drop_all().await;
}
