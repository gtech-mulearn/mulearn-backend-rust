use chrono::TimeZone;
use serde_json::{Map, json};

use super::*;

fn at(h: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2030, 1, 15, h, 0, 0).unwrap()
}

fn cand(rule: &'static str, weight: i64, urgent: bool) -> Candidate {
    let message = Message { title: rule.into(), body: String::new(), route: None, data: Map::default(), variant: None };
    Candidate { rule, weight, urgent, message, dedupe_key: format!("{rule}:k"), values: Values::new() }
}

fn config() -> Value {
    json!({"global": {"max_backoff_days": 14}, "rules": {"STREAK_RESCUE": {"cooldown_hours": 24}, "COMEBACK": {}}})
}

fn found(cands: Vec<Candidate>) -> Found {
    Found::from([("u".to_owned(), cands)])
}

fn history(hours_ago: i64, unopened: u32) -> BTreeMap<String, History> {
    let h = History { last_sent_at: Some(at(12) - Duration::hours(hours_ago)), unopened_in_a_row: unopened };
    BTreeMap::from([("u".to_owned(), h)])
}

#[test]
fn urgent_candidates_beat_any_weight_and_ignore_the_cooldown() {
    let cands = vec![cand("COMEBACK", 900, false), cand("EVENT_SOON", 80, true), cand("MEETING_SOON", 100, true)];
    let chosen = select(found(cands.clone()), &BTreeMap::new(), &config(), at(12));
    assert_eq!(chosen["u"].rule, "MEETING_SOON");
    let chosen = select(found(cands), &history(1, 5), &config(), at(12));
    assert_eq!(chosen["u"].rule, "MEETING_SOON", "a push an hour ago does not hold back an urgent one");
}

#[test]
fn the_cooldown_doubles_with_each_unopened_push() {
    let one = || found(vec![cand("STREAK_RESCUE", 70, false)]);
    // 24 h base: 30 h ago is past it with nothing unopened...
    assert!(select(one(), &history(30, 0), &config(), at(12)).contains_key("u"));
    // ...but one unopened push makes it 48 h, and two make it 96 h.
    assert!(select(one(), &history(30, 1), &config(), at(12)).is_empty());
    assert!(select(one(), &history(95, 2), &config(), at(12)).is_empty());
    assert!(select(one(), &history(97, 2), &config(), at(12)).contains_key("u"));
    // Exactly at the end of the cooldown is past it (`<`).
    assert!(select(one(), &history(24, 0), &config(), at(12)).contains_key("u"));
    // max_backoff_days caps the multiplier: 2 days at most, so 48 h.
    let capped = json!({"global": {"max_backoff_days": "2"}, "rules": {"STREAK_RESCUE": {"cooldown_hours": "24"}}});
    assert!(select(one(), &history(49, 6), &capped, at(12)).contains_key("u"));
    assert!(select(one(), &history(47, 6), &capped, at(12)).is_empty());
}

#[test]
fn a_rule_without_cooldown_hours_waits_24_hours_and_fractions_count() {
    let one = || found(vec![cand("COMEBACK", 50, false)]);
    assert!(select(one(), &history(23, 0), &config(), at(12)).is_empty());
    assert!(select(one(), &history(25, 0), &config(), at(12)).contains_key("u"));
    let half = json!({"global": {}, "rules": {"COMEBACK": {"cooldown_hours": 1.5}}});
    let h = BTreeMap::from([(
        "u".to_owned(),
        History { last_sent_at: Some(at(12) - Duration::minutes(89)), unopened_in_a_row: 0 },
    )]);
    assert!(select(one(), &h, &half, at(12)).is_empty());
    let h = BTreeMap::from([(
        "u".to_owned(),
        History { last_sent_at: Some(at(12) - Duration::minutes(91)), unopened_in_a_row: 0 },
    )]);
    assert!(select(one(), &h, &half, at(12)).contains_key("u"));
}

#[test]
fn fatigue_divides_the_weight_and_the_first_of_equals_wins() {
    let cands = vec![cand("COMEBACK", 50, false), cand("STREAK_RESCUE", 70, false)];
    assert_eq!(select(found(cands), &BTreeMap::new(), &config(), at(12))["u"].rule, "STREAK_RESCUE");
    let cands = vec![cand("COMEBACK", 70, false), cand("STREAK_RESCUE", 70, false)];
    assert_eq!(select(found(cands), &history(200, 3), &config(), at(12))["u"].rule, "COMEBACK");
    let cands = vec![cand("MEETING_SOON", 100, true), cand("MEETING_SOON", 100, true)];
    let mut second = cands.clone();
    second[1].dedupe_key = "MEETING_SOON:second".into();
    assert_eq!(select(found(second), &BTreeMap::new(), &config(), at(12))["u"].dedupe_key, "MEETING_SOON:k");
}

#[test]
fn users_without_a_candidate_left_are_not_chosen() {
    let many = Found::from([
        ("a".to_owned(), vec![cand("STREAK_RESCUE", 70, false)]),
        ("b".to_owned(), vec![]),
        ("u".to_owned(), vec![cand("STREAK_RESCUE", 70, false)]),
    ]);
    let chosen = select(many, &history(1, 0), &config(), at(12));
    assert_eq!(chosen.keys().collect::<Vec<_>>(), ["a"]);
}

#[test]
fn settings_read_as_python_floats() {
    assert_eq!((float(&json!(1.5), 0.0), float(&json!(" 2.5 "), 0.0), float(&json!(3), 0.0)), (1.5, 2.5, 3.0));
    assert_eq!((float(&json!("x"), 24.0), float(&Value::Null, 24.0), float(&json!(true), 0.0)), (24.0, 24.0, 1.0));
}

#[test]
fn the_unopened_streak_is_the_leading_run() {
    assert_eq!(unopened_streak(&[None, None, Some(1), None]), 2);
    assert_eq!(unopened_streak::<i32>(&[]), 0);
    assert_eq!(unopened_streak(&[Some(1), None]), 0);
    assert_eq!(unopened_streak::<i32>(&[None, None, None]), 3);
}

#[test]
fn a_streak_counts_the_days_before_today() {
    let d = |n: u32| NaiveDate::from_ymd_opt(2030, 1, n).unwrap();
    let days: HashSet<NaiveDate> = [d(12), d(13), d(14), d(10)].into();
    assert_eq!(streak_days(&days, d(15)), 3);
    assert_eq!(streak_days(&days, d(14)), 2, "today's own activity is not counted");
    assert_eq!(streak_days(&days, d(17)), 0);
    assert_eq!(streak_days(&HashSet::new(), d(15)), 0);
}

#[test]
fn the_comeback_tier_is_the_largest_reached() {
    let tiers = [14, 3, 30, 7];
    assert_eq!(comeback_tier(2.9, &tiers), None);
    assert_eq!(comeback_tier(3.0, &tiers), Some(3));
    assert_eq!(comeback_tier(13.99, &tiers), Some(7));
    assert_eq!(comeback_tier(400.0, &tiers), Some(30));
    assert_eq!(comeback_tier(5.0, &[]), None);
}
