//! Claiming: `eligible/`, `progress/`, `claim/{id}/`, and the managers'
//! `simulate/{muid}/` and `debug/{muid}/{id}/`.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{Ach, MARK};
use crate::common::{Fixture, pick};

const NEVER: f64 = 1e12;

fn mine<'a>(list: &'a Value, achievement: &str) -> Option<&'a Value> {
    list.as_array().unwrap().iter().find(|o| o["achievement_id"] == json!(achievement))
}

async fn karma(t: &Ach, user: &Fixture) -> i64 {
    sqlx::query_scalar("SELECT CAST(COALESCE(SUM(karma), 0) AS SIGNED) FROM wallet WHERE user_id = ?")
        .bind(&user.id)
        .fetch_one(&t.t.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_met_rule_is_claimed_once() {
    let Some(t) = Ach::start().await else { return };
    let met = t.achievement("met", true).await;
    t.rule(&met, 1, "milestone", &json!({"milestone_type": "total_karma", "required_value": 0}), false).await;
    t.rule(&met, 2, "milestone", &json!({"milestone_type": "total_karma", "required_value": 0}), true).await;
    let far = t.achievement("far", false).await;
    t.rule(&far, 1, "milestone", &json!({"milestone_type": "total_karma", "required_value": NEVER}), true).await;
    let res = t.get(&t.plain_token, "eligible/").await;
    let open = mine(res.ok(), &met).expect("an eligible achievement");
    assert_eq!(open["reason"], json!(format!("total_karma: {}/0", karma(&t, &t.plain).await)));
    assert!(mine(res.ok(), &far).is_none() && open.get("claimed").is_none());
    let path = format!("claim/{far}/");
    let res = t.as_(&t.plain_token, "POST", &path, &json!({})).await;
    res.assert_bad(&format!("Not eligible: total_karma: {}/1000000000000.0", karma(&t, &t.plain).await));
    assert_eq!(res.response()["progress"]["percentage"], 0);
    let res = t.as_(&t.plain_token, "POST", &format!("claim/{met}/"), &json!({})).await;
    assert_eq!(res.general(), Some("Achievement claimed successfully!"), "{}", res.json);
    assert_eq!(res.response(), &json!({"achievement_name": format!("{MARK}met"), "vc_pending": true}));
    let res = t.as_(&t.plain_token, "POST", &format!("claim/{met}/"), &json!({})).await;
    res.assert_bad("Achievement already claimed");
    assert_eq!(res.response(), &json!({"progress": null}));
    assert_eq!(t.holdings(&t.plain, &met).await, 1);
    assert_eq!(t.audits(&t.plain, &met).await, [("issued".to_owned(), Some(2), json!({"source": "user_claim"}))]);
    let version: i32 =
        sqlx::query_scalar("SELECT rule_version FROM user_achievements_log WHERE user_id = ? AND achievement_id = ?")
            .bind(&t.plain.id)
            .bind(&met)
            .fetch_one(&t.t.pool)
            .await
            .unwrap();
    assert_eq!(version, 2);
    let res = t.get(&t.plain_token, "progress/").await;
    let done = mine(res.ok(), &met).unwrap();
    assert_eq!((&done["claimed"], &done["reason"]), (&json!(true), &json!("Already claimed")));
    assert!(mine(t.get(&t.plain_token, "eligible/").await.ok(), &met).is_none());
    t.done().await;
}

#[tokio::test]
async fn grants_cover_achievements_without_rules() {
    let Some(t) = Ach::start().await else { return };
    let granted = t.achievement("granted", true).await;
    let bare = t.achievement("bare", false).await;
    t.as_(&t.plain_token, "POST", &format!("claim/{bare}/"), &json!({}))
        .await
        .assert_bad("No active rule for this achievement");
    let res =
        t.as_(&t.admin_token, "POST", "manual-issue/", &json!({"muid": t.plain.muid, "achievement_id": granted})).await;
    assert_eq!(res.general(), Some(&*format!("Eligibility granted for '{MARK}granted'")), "{}", res.json);
    let res = t.get(&t.holder_token, "eligible/").await;
    assert_eq!(mine(res.ok(), &granted), None, "another user's grant");
    let res = t.get(&t.plain_token, "eligible/").await;
    let open = mine(res.ok(), &granted).unwrap();
    assert_eq!(
        (&open["eligible"], &open["reason"], &open["progress"]),
        (&json!(true), &json!("Manually granted"), &json!({}))
    );
    let res = t.as_(&t.plain_token, "POST", &format!("claim/{granted}/"), &json!({})).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json);
    assert_eq!(t.grant_status(&t.plain, &granted).await.as_deref(), Some("claimed"));
    assert_eq!(
        t.audits(&t.plain, &granted).await,
        [("issued".to_owned(), Some(0), json!({"source": "manual_grant_claim"}))]
    );
    t.done().await;
}

#[tokio::test]
async fn managers_simulate_and_debug_a_users_standing() {
    let Some(t) = Ach::start().await else { return };
    let a = t.achievement("sim", false).await;
    t.rule(&a, 1, "event", &json!({"event_name": "W2A no such event", "required_attendance": 2}), true).await;
    let path = format!("simulate/{}/", t.plain.muid);
    assert_eq!(t.get(&t.plain_token, &path).await.status, StatusCode::FORBIDDEN);
    let res = t.get(&t.holder_token, &path).await;
    let row = mine(res.ok(), &a).unwrap();
    assert_eq!(
        row,
        &json!({
            "achievement_id": a, "achievement_name": format!("{MARK}sim"), "eligible": false, "claimed": false,
            "reason": "Event Attendance: 0/2",
            "progress": {"current": 0, "required": 2, "percentage": 0, "event_name": "W2A no such event"},
        })
    );
    t.get(&t.holder_token, "simulate/no-such-muid/").await.assert_bad("User not found");
    let suspended = pick(&t.t.pool, "u.suspended_at IS NOT NULL", 0).await;
    let path = format!("simulate/{}/", suspended.muid);
    t.get(&t.holder_token, &path).await.assert_bad("User not found");
    let res = t.get(&t.holder_token, &format!("debug/{}/{a}/", t.plain.muid)).await;
    assert_eq!(res.ok()["evaluation"]["reason"], "Event Attendance: 0/2");
    assert!(res.ok()["user_data"]["streaks"].is_array());
    t.get(&t.holder_token, &format!("debug/{}/no-such-achievement/", t.plain.muid))
        .await
        .assert_bad("No active rule found for this achievement");
    t.done().await;
}
