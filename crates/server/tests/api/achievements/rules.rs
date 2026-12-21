//! Rules: `rules/`, `rules/create/`, `rules/{id}/` (GET, PATCH),
//! `rules/{id}/activate/`, `rules/{id}/deactivate/`.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::Ach;

const KARMA: &str = r#"{"milestone_type": "total_karma", "required_value": 10}"#;

/// `(version, is_active)` of every rule of `achievement`, by version.
async fn versions(t: &Ach, achievement: &str) -> Vec<(i32, bool)> {
    sqlx::query_as("SELECT version, is_active FROM achievement_rule WHERE achievement_id = ? ORDER BY version")
        .bind(achievement)
        .fetch_all(&t.t.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_new_rule_is_the_next_version_and_the_only_active_one() {
    let Some(t) = Ach::start().await else { return };
    let a = t.achievement("rules", false).await;
    t.rule(&a, 1, "streak", &json!({}), true).await;
    t.rule(&a, 2, "milestone", &serde_json::from_str::<Value>(KARMA).unwrap(), true).await;
    let body = json!({"achievement_id": a, "rule_type": "event", "conditions": {"event_name": "Hack", "required_attendance": 2}});
    let res = t.as_(&t.plain_token, "POST", "rules/create/", &body).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = t.holder("POST", "rules/create/", &body).await;
    assert_eq!(res.general(), Some("Rule v3 created successfully"), "{}", res.json);
    assert_eq!(res.response()["version"], 3);
    assert_eq!(versions(&t, &a).await, [(1, false), (2, false), (3, true)]);
    let id = res.response()["rule_id"].as_str().unwrap().to_owned();
    let one = t.get(&t.holder_token, &format!("rules/{id}/")).await;
    let shown = one.ok();
    assert_eq!(
        (&shown["rule_type"], &shown["conditions"], &shown["is_active"], &shown["achievement_name"]),
        (&json!("event"), &json!({"event_name": "Hack", "required_attendance": 2}), &json!(true), &json!("W2A rules"))
    );
    assert!(shown["created_at"].as_str().unwrap().ends_with("+00:00"));
    t.done().await;
}

#[tokio::test]
async fn rules_are_written_only_with_readable_types_and_conditions() {
    let Some(t) = Ach::start().await else { return };
    let a = t.achievement("checks", false).await;
    let create = |rule_type: Value, conditions: Value| json!({"achievement_id": a, "rule_type": rule_type, "conditions": conditions});
    t.holder("POST", "rules/create/", &json!({"rule_type": "event"}))
        .await
        .assert_bad("Missing required fields: achievement_id, conditions");
    t.holder("POST", "rules/create/", &create(json!("streak"), json!({})))
        .await
        .assert_bad("Invalid rule_type 'streak'. Valid choices: milestone, event, task_completion");
    t.holder("POST", "rules/create/", &create(json!("event"), json!("{}")))
        .await
        .assert_bad("conditions must be a JSON object.");
    t.holder("POST", "rules/create/", &create(json!("milestone"), json!({"milestone_type": "x"})))
        .await
        .assert_bad("Invalid conditions for milestone: milestone_type must be total_karma or total_tasks");
    let mut unknown = create(json!("task_completion"), json!({"task_hashtag": "#x"}));
    unknown["achievement_id"] = json!("no-such-achievement");
    t.holder("POST", "rules/create/", &unknown).await.assert_bad("Achievement not found");
    assert_eq!(versions(&t, &a).await, Vec::<(i32, bool)>::new());
    t.done().await;
}

#[tokio::test]
async fn edits_change_type_and_conditions_only() {
    let Some(t) = Ach::start().await else { return };
    let a = t.achievement("patch", false).await;
    let id = t.rule(&a, 1, "milestone", &serde_json::from_str::<Value>(KARMA).unwrap(), true).await;
    let path = format!("rules/{id}/");
    t.holder("PATCH", "rules/no-such-rule/", &json!({"rule_type": "event"})).await.assert_bad("Rule not found");
    t.holder("PATCH", &path, &json!({"version": 9, "is_active": false, "conditions": {}}))
        .await
        .assert_bad("Fields not editable: is_active, version. Only rule_type and conditions can be updated.");
    t.holder("PATCH", &path, &json!({}))
        .await
        .assert_bad("No editable fields provided. Supply at least one of: rule_type, conditions.");
    t.holder("PATCH", &path, &json!({"rule_type": "skill"}))
        .await
        .assert_bad("Invalid rule_type 'skill'. Valid choices: milestone, event, task_completion");
    t.holder("PATCH", &path, &json!({"rule_type": "task_completion"}))
        .await
        .assert_bad("Invalid conditions for task_completion: task_hashtag is required");
    let sent = json!({"task_hashtag": "#cl", "b": 1, "a": 2});
    let res = t.holder("PATCH", &path, &json!({"rule_type": "task_completion", "conditions": sent})).await;
    assert_eq!(res.general(), Some("Rule v1 updated successfully"), "{}", res.json);
    let shown = res.response();
    assert_eq!((&shown["rule_type"], &shown["conditions"]), (&json!("task_completion"), &sent));
    assert!(shown.get("created_at").is_none());
    let (rule_type, active): (String, bool) =
        sqlx::query_as("SELECT rule_type, is_active FROM achievement_rule WHERE id = ?")
            .bind(&id)
            .fetch_one(&t.t.pool)
            .await
            .unwrap();
    assert_eq!((rule_type.as_str(), active), ("task_completion", true));
    t.done().await;
}

#[tokio::test]
async fn activating_a_rule_turns_the_others_off() {
    let Some(t) = Ach::start().await else { return };
    let a = t.achievement("toggle", false).await;
    let v1 = t.rule(&a, 1, "milestone", &serde_json::from_str::<Value>(KARMA).unwrap(), false).await;
    let v2 = t.rule(&a, 2, "milestone", &serde_json::from_str::<Value>(KARMA).unwrap(), true).await;
    t.holder("POST", &format!("rules/{v2}/activate/"), &json!({})).await.assert_bad("Rule v2 is already active");
    let res = t.holder("POST", &format!("rules/{v1}/activate/"), &json!({})).await;
    assert_eq!(res.general(), Some("Rule v1 activated"), "{}", res.json);
    assert_eq!(versions(&t, &a).await, [(1, true), (2, false)]);
    let res = t.holder("POST", &format!("rules/{v1}/deactivate/"), &json!({})).await;
    assert_eq!(res.general(), Some("Rule v1 deactivated"));
    let res = t.holder("POST", &format!("rules/{v1}/deactivate/"), &json!({})).await;
    assert_eq!(res.general(), Some("Rule v1 deactivated"), "deactivating twice answers as Django");
    assert_eq!(versions(&t, &a).await, [(1, false), (2, false)]);
    t.holder("POST", "rules/nope/activate/", &json!({})).await.assert_bad("Rule not found");
    let list = t.get(&t.holder_token, "rules/").await;
    let mine: Vec<&Value> = list.ok().as_array().unwrap().iter().filter(|r| r["achievement_id"] == json!(a)).collect();
    let mut seen: Vec<i64> = mine.iter().map(|r| r["version"].as_i64().unwrap()).collect();
    seen.sort_unstable();
    assert_eq!(seen, [1, 2]);
    assert_eq!(t.get(&t.plain_token, "rules/").await.status, StatusCode::FORBIDDEN);
    t.done().await;
}
