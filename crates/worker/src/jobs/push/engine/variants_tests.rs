use chrono::TimeZone;
use serde_json::json;

use super::*;
use crate::jobs::push::engine::test_world::World;
use crate::testing::Env;

fn values(pairs: &[(&'static str, Value)]) -> Values {
    pairs.iter().cloned().collect()
}

#[test]
fn the_clock_has_no_leading_zero() {
    let t = |h, m| Utc.with_ymd_and_hms(2030, 1, 15, h, m, 0).unwrap();
    assert_eq!(clock(&t(18, 0)), "6:00 PM");
    assert_eq!(clock(&t(0, 5)), "12:05 AM");
    assert_eq!(clock(&t(10, 30)), "10:30 AM");
    assert_eq!(clock(&t(12, 0)), "12:00 PM");
    assert_eq!(clock(&t(12, 0).with_timezone(&chrono_tz::Asia::Kolkata)), "5:30 PM");
}

#[test]
fn templates_fill_like_str_format() {
    let v = values(&[("days", json!(3)), ("circle", json!("Rust {Club}"))]);
    assert_eq!(fmt("{days} days in {circle}", &v), "3 days in Rust {Club}");
    assert_eq!(fmt("{{literal}} {days}}}{{", &v), "{literal} 3}{");
    assert_eq!(fmt("{days:} left", &v), "3 left", "an empty spec formats as is");
    assert_eq!(fmt("no fields", &v), "no fields");
    assert_eq!(fmt("", &v), "");
}

#[test]
fn a_template_that_cannot_be_filled_is_sent_as_written() {
    let v = values(&[("days", json!(3))]);
    for raw in
        ["{count} new", "{} days", "{0} days", "{days!r}", "{days:>4}", "stray { brace", "stray } brace", "{days"]
    {
        assert_eq!(fmt(raw, &v), raw);
    }
    assert_eq!(fmt("{days[0]}", &v), "{days[0]}");
}

#[test]
fn comeback_uses_its_no_tasks_body_when_nothing_is_new() {
    let v =
        json!({"key": "k", "title": "{days} days", "body": "{count} new tasks", "body_no_tasks": "Away {days} days"});
    let with = values(&[("count", json!(4)), ("days", json!(9))]);
    let without = values(&[("count", json!(0)), ("days", json!(9))]);
    assert_eq!(render_variant("COMEBACK", &v, &with), ("9 days".into(), "4 new tasks".into()));
    assert_eq!(render_variant("COMEBACK", &v, &without), ("9 days".into(), "Away 9 days".into()));
    let bare = json!({"key": "k", "title": "t", "body": "{count} new"});
    assert_eq!(render_variant("COMEBACK", &bare, &without).1, "0 new", "no body_no_tasks: the body");
    // Other rules never switch bodies.
    assert_eq!(render_variant("STREAK_RESCUE", &v, &without).1, "0 new tasks");
    assert_eq!(render_variant("STREAK_RESCUE", &json!({"key": "k"}), &without), (String::new(), String::new()));
}

#[test]
fn rotation_skips_the_versions_seen_last() {
    let vs: Vec<Value> = ["a", "b", "c", "d", "e"].iter().map(|k| json!({"key": k})).collect();
    let recent = |keys: &[&str]| keys.iter().map(|k| (*k).to_owned()).collect::<Vec<_>>();
    let mut seen_n = 0;
    let mut first = |n: usize| {
        seen_n = n;
        0
    };
    let got = pick_variant(&vs, &recent(&["a", "b", "c", "d"]), &mut first).unwrap();
    assert_eq!((got["key"].as_str(), seen_n), (Some("e"), 1));
    // Only the last len - 1 count: "e" four nudges ago is open again.
    let got = pick_variant(&vs, &recent(&["b", "c", "d", "a", "e"]), &mut |n| n - 1).unwrap();
    assert_eq!(got["key"], "e");
    // Two versions: the other one.
    let two = &vs[..2];
    assert_eq!(pick_variant(two, &recent(&["a"]), &mut |_| 0).unwrap()["key"], "b");
    assert_eq!(pick_variant(two, &[], &mut |_| 1).unwrap()["key"], "b");
    // One version: always it; none: nothing.
    assert_eq!(pick_variant(&vs[..1], &recent(&["a"]), &mut |_| 0).unwrap()["key"], "a");
    assert!(pick_variant(&[], &[], &mut |_| 0).is_none());
    // Every version blocked (keys repeated): any of them.
    let dup = vec![json!({"key": "a"}), json!({"key": "a"}), json!({"key": "b"})];
    assert_eq!(pick_variant(&dup, &recent(&["a", "b"]), &mut |n| n - 1).unwrap(), &dup[2]);
    // A pick past the end wraps instead of panicking.
    assert!(pick_variant(&vs, &[], &mut |_| 99).is_some());
}

#[test]
fn old_single_copy_rows_become_one_legacy_version() {
    let cfg = json!({"title": "Hi {circle}", "variants": [{"key": "x", "title": "X", "body": "Y"}]});
    let first = &RULES["MEETING_SOON"]["variants"][0];
    assert_eq!(
        rule_variants("MEETING_SOON", &cfg),
        vec![json!({"key": "legacy", "title": "Hi {circle}", "body": first["body"], "body_no_tasks": null})]
    );
    let cb = json!({"body_with_tasks": "{count} more", "body_default": "  ", "title": 5});
    let first = &RULES["COMEBACK"]["variants"][0];
    assert_eq!(
        rule_variants("COMEBACK", &cb),
        vec![
            json!({"key": "legacy", "title": first["title"], "body": "{count} more", "body_no_tasks": first["body_no_tasks"]})
        ]
    );
    assert_eq!(rule_variants("STREAK_RESCUE", &json!({"body": null}))[0]["key"], "legacy", "a present key counts");
    let plain = json!({"variants": [{"key": "x"}]});
    assert_eq!(rule_variants("EVENT_SOON", &plain), vec![json!({"key": "x"})]);
    assert_eq!(rule_variants("EVENT_SOON", &json!({"variants": "bad"})), Vec::<Value>::new());
}

#[test]
fn the_first_message_is_the_default_version() {
    let cfg = &RULES["STREAK_RESCUE"];
    let m = first_message("STREAK_RESCUE", cfg, &values(&[("days", json!(4))]), "/tasks".into()).unwrap();
    assert_eq!(
        (m.title.as_str(), m.body.as_str(), m.route.as_deref()),
        ("Keep your 4-day streak", "One task today keeps it going.", Some("/tasks"))
    );
    assert_eq!(m.variant, None);
    assert!(first_message("STREAK_RESCUE", &json!({"variants": []}), &Values::new(), String::new()).is_none());
}

#[test]
fn chosen_candidates_get_a_rotated_version() {
    let config = json!({"rules": {"STREAK_RESCUE": RULES["STREAK_RESCUE"].clone(), "COMEBACK": {"variants": []}}});
    let v = values(&[("days", json!(2)), ("days_plus_one", json!(3))]);
    let m = first_message("STREAK_RESCUE", &RULES["STREAK_RESCUE"], &v, "/tasks".into()).unwrap();
    let c =
        Candidate { rule: "STREAK_RESCUE", weight: 70, urgent: false, message: m, dedupe_key: "k".into(), values: v };
    let mut none = c.clone();
    none.rule = "COMEBACK";
    let mut chosen = BTreeMap::from([("u".to_owned(), c), ("w".to_owned(), none)]);
    let recent =
        Recent::from([(("u".to_owned(), "STREAK_RESCUE".to_owned()), vec!["keep".to_owned(), "ctrl_s".to_owned()])]);
    apply_variants(&mut chosen, &config, &recent, &mut |_| 0);
    let got = &chosen["u"].message;
    assert_eq!(got.variant.as_deref(), Some("STREAK_RESCUE:not_found"));
    assert_eq!(
        (got.title.as_str(), got.body.as_str()),
        ("404: today's task not found", "Find one in 10 minutes and keep your 2-day streak alive.")
    );
    assert_eq!(chosen["w"].message.variant, None, "a rule without versions keeps its message");
}

#[test]
fn random_indexes_stay_below_n() {
    assert!((0..200).all(|_| random_index(3) < 3));
    assert_eq!(random_index(1), 0);
    assert_eq!(random_index(0), 0);
}

#[tokio::test]
async fn recent_versions_come_from_sent_engagement_rows_newest_first() {
    let Some(env) = Env::new().await else { return };
    let mut w = World::new(&env).await;
    let (u, other) = (w.user("eng-rv").await, w.user("eng-rv2").await);
    let now = Utc.with_ymd_and_hms(2030, 1, 15, 12, 0, 0).unwrap();
    let ago = |h: i64| (now - Duration::hours(h)).naive_utc();
    w.logged(&u, ("engagement", "sent", Some("MEETING_SOON:bugs")), ago(1), None).await;
    w.logged(&u, ("engagement", "sent", Some("MEETING_SOON:seat")), ago(30), None).await;
    w.logged(&u, ("engagement", "sent", Some("COMEBACK:restart")), ago(2), None).await;
    w.logged(&u, ("engagement", "sent", Some("broken")), ago(3), None).await;
    w.logged(&u, ("engagement", "sent", Some("MEETING_SOON:")), ago(3), None).await;
    w.logged(&u, ("engagement", "sent", None), ago(3), None).await;
    w.logged(&u, ("engagement", "skipped_cap", Some("MEETING_SOON:nudge")), ago(4), None).await;
    w.logged(&u, ("campaign", "sent", Some("MEETING_SOON:camp")), ago(4), None).await;
    w.logged(&u, ("engagement", "sent", Some("MEETING_SOON:old")), ago(36 * 24), None).await;
    w.logged(&other, ("engagement", "sent", Some("EVENT_SOON:ready")), ago(5), None).await;
    let mut conn = env.core.pool.acquire().await.unwrap();
    let got = recent_variant_keys(&mut conn, &[u.clone(), other.clone()], now, ROTATION_LOOKBACK_DAYS).await.unwrap();
    let want = Recent::from([
        ((u.clone(), "COMEBACK".to_owned()), vec!["restart".to_owned()]),
        ((u.clone(), "MEETING_SOON".to_owned()), vec!["bugs".to_owned(), "seat".to_owned()]),
        ((other.clone(), "EVENT_SOON".to_owned()), vec!["ready".to_owned()]),
    ]);
    assert_eq!(got, want);
    assert!(recent_variant_keys(&mut conn, &[], now, 35).await.unwrap().is_empty());
    drop(conn);
    w.drop_all().await;
}
