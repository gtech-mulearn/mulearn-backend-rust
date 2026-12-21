use serde_json::json;

use super::*;

fn rule(rule_type: &str, conditions: Value) -> Rule {
    Rule {
        achievement_id: "a1".into(),
        achievement_name: "Builder".into(),
        version: 3,
        rule_type: rule_type.into(),
        conditions: platform::json_text::JsonText(conditions),
    }
}

fn facts() -> Facts {
    Facts {
        karma: 250,
        logs: vec![
            (Some("#WebDev".into()), None, 2),
            (Some("#talk".into()), Some("DevFest".into()), 3),
            (None, None, 1),
        ],
        orphans: 0,
        ig_karma: HashMap::from([("ig1".into(), 40)]),
        skills: HashMap::from([("s1".into(), 2)]),
        streaks: HashMap::from([("daily_task".into(), 7)]),
    }
}

fn judged(rule_type: &str, conditions: Value) -> (bool, String, String) {
    let o = evaluate(&rule(rule_type, conditions), &facts());
    (o.eligible, o.reason, o.progress.to_string())
}

#[test]
fn milestones_read_the_wallet_or_the_approved_logs() {
    let (ok, reason, progress) = judged("milestone", json!({"milestone_type": "total_karma", "required_value": 200}));
    assert!(ok);
    assert_eq!(reason, "total_karma: 250/200");
    assert_eq!(progress, r#"{"current":250,"required":200,"percentage":100,"milestone_type":"total_karma"}"#);
    let (ok, reason, _) = judged("milestone", json!({"milestone_type": "total_tasks", "required_value": 10}));
    assert!(!ok && reason == "total_tasks: 6/10");
    let (ok, reason, progress) = judged("milestone", json!({"milestone_type": "badges", "required_value": 2.5}));
    assert!(!ok && reason == "badges: 0/2.5", "an unknown milestone counts nothing");
    assert_eq!(progress, r#"{"current":0,"required":2.5,"percentage":0,"milestone_type":"badges"}"#);
    let (ok, reason, _) = judged("milestone", json!({}));
    assert!(ok && reason == "total_karma: 250/0", "Django's defaults");
}

#[test]
fn events_and_hashtags_compare_case_insensitively() {
    let (ok, reason, progress) = judged("event", json!({"event_name": "devfest", "required_attendance": 4}));
    assert!(!ok && reason == "Event Attendance: 3/4");
    assert_eq!(progress, r#"{"current":3,"required":4,"percentage":75,"event_name":"devfest"}"#);
    let (ok, reason, _) = judged("event", json!({}));
    assert!(ok && reason == "Event Attendance: 3/1", "no event name counts the logs of tasks without one");
    let (ok, reason, progress) = judged("task_completion", json!({"task_hashtag": "#webdev"}));
    assert!(ok && reason == "Task Completion: #webdev");
    assert_eq!(progress, r##"{"current":1,"required":1,"percentage":100,"task_hashtag":"#webdev"}"##);
    let (ok, reason, _) = judged("task_completion", json!({"task_hashtag": "#none"}));
    assert!(!ok && reason == "Task Completion: #none");
    let (ok, reason, _) = judged("task_completion", json!({}));
    assert!(ok && reason == "Task Completion: None", "None matches a log of a task without a hashtag");
}

#[test]
fn the_unfed_types_read_their_tables() {
    let (ok, reason, progress) = judged("ig_karma", json!({"ig_id": "ig1", "required_karma": 50}));
    assert!(!ok && reason == "IG Karma: 40/50");
    assert_eq!(progress, r#"{"current":40,"required":50,"percentage":80,"ig_id":"ig1"}"#);
    assert_eq!(judged("skill", json!({"skill_id": "s9", "required_tasks": 1})).1, "Skill Tasks: 0/1");
    let (ok, reason, progress) = judged("streak", json!({"required_streak": 7}));
    assert!(ok && reason == "Streak: 7/7 days");
    assert_eq!(progress, r#"{"current":7,"required":7,"percentage":100,"streak_type":"daily_task"}"#);
}

#[test]
fn unreadable_rules_are_never_eligible() {
    for (rule_type, conditions) in [
        ("milestone", json!([1])),
        ("milestone", json!({"required_value": "10"})),
        ("event", json!({"required_attendance": null})),
        ("streak", json!({"required_streak": true})),
    ] {
        let o = evaluate(&rule(rule_type, conditions), &facts());
        assert_eq!((o.eligible, o.reason.as_str(), o.progress), (false, BAD_CONDITIONS, json!({})), "{rule_type}");
    }
    let o = evaluate(&rule("badge", json!("x")), &facts());
    assert_eq!((o.eligible, o.reason.as_str()), (false, "Unknown rule type: badge"), "the type is read first");
    assert_eq!((o.rule_version, o.claimed, o.achievement_name.as_str()), (3, false, "Builder"));
}

#[test]
fn a_grant_is_eligible_with_no_progress() {
    let g = Outcome::granted("a2".into(), "Badge".into());
    assert!(g.eligible && g.rule_version == 0 && g.reason == "Manually granted" && g.progress == json!({}));
    assert_eq!(facts().total_tasks(), 6);
    assert_eq!(Facts { orphans: 4, ..facts() }.total_tasks(), 10, "logs of a deleted task count in the total");
}
