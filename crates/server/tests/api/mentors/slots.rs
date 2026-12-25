//! Availability slots: the group check on create and on edit (W4-MEN-18),
//! Django's rules, the overlap refusal (W4-MEN-37), the owner-only reads,
//! the hard delete, and the public page that hides a deactivated mentor
//! (Q5, W4-MEN-10).

use serde_json::json;

use super::kit::{ids, set_active};
use super::{M, Team, mentor};
use crate::common::{TestApp, adding_accounts};
use crate::companies::{coded, fields};

const NOT_ASSIGNED: &str = "You are not assigned as a mentor for this Interest Group.";

#[tokio::test]
async fn a_mentor_keeps_slots_that_do_not_overlap() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "slo", 3).await;
    let ((ig, _), (other, _)) = (super::ig(&t.pool, 4).await, super::ig(&t.pool, 5).await);
    mentor(&t.pool, team.user(0), "IG_MENTOR", &ig, Some(true)).await;
    mentor(&t.pool, team.user(1), "IG_MENTOR", &ig, Some(true)).await;
    let path = format!("{M}/availability/");
    let tok = Some(team.tok(0));
    let slot = |day: i64, from: &str, to: &str| json!({"weekday": day, "start_time": from, "end_time": to, "timezone": "Asia/Kolkata"});
    let mut elsewhere = slot(1, "09:00", "10:00");
    elsewhere["ig"] = json!(other);
    coded(&t.json("POST", &path, tok, &elsewhere).await, 403, NOT_ASSIGNED);
    let mut odd = slot(1, "09:00", "10:00");
    odd["mentor_user_id"] = json!(team.id(1));
    fields(&t.json("POST", &path, tok, &odd).await, json!({"mentor_user_id": ["Unknown field."]}));
    let mut mine = slot(1, "09:00", "10:00");
    mine["ig"] = json!(ig);
    let res = t.json("POST", &path, tok, &mine).await;
    assert_eq!(res.general(), Some("Availability slot created successfully."), "{}", res.json);
    // Django answers the serializer fields, the id not among them.
    assert_eq!(res.ok()["ig"], ig.as_str());
    assert!(res.ok().get("id").is_none());
    let id: String = sqlx::query_scalar("SELECT id FROM mentor_availability_slot WHERE mentor_user_id = ?")
        .bind(team.id(0))
        .fetch_one(&t.pool)
        .await
        .unwrap();
    for (body, text) in [
        (slot(1, "09:30", "10:30"), "This slot overlaps another of your active slots."),
        (slot(8, "09:00", "10:00"), "Weekday must be between 1 (Mon) and 7 (Sun)."),
        (slot(2, "10:00", "09:00"), "Start time must be before end time."),
    ] {
        fields(&t.json("POST", &path, tok, &body).await, json!({"non_field_errors": [text]}));
    }
    let res = t.json("POST", &path, tok, &slot(2, "9am", "10:00")).await;
    assert!(res.json["message"]["start_time"].is_array(), "{}", res.json);
    // Back to back is no overlap, nor is another mentor's slot.
    t.json("POST", &path, tok, &slot(1, "10:00", "11:00")).await.ok();
    t.json("POST", &path, Some(team.tok(1)), &slot(1, "09:00", "10:00")).await.ok();
    let res = t.get(&format!("{path}?ig_id={ig}"), tok).await;
    assert_eq!(ids(res.ok()), [id.as_str()]);
    assert_eq!(t.get(&path, tok).await.ok()["pagination"]["count"], 2);
    let one = format!("{path}{id}/");
    assert_eq!(t.get(&one, tok).await.ok()["id"], id.as_str());
    coded(&t.get(&one, Some(team.tok(1))).await, 404, "Availability slot not found.");
    // An edit is checked like a create, the group included.
    coded(&t.json("PATCH", &one, tok, &json!({"ig": other})).await, 403, NOT_ASSIGNED);
    let res = t.json("PATCH", &one, tok, &json!({"end_time": "10:30"})).await;
    fields(&res, json!({"non_field_errors": ["This slot overlaps another of your active slots."]}));
    let res = t.json("PATCH", &one, tok, &json!({"end_time": "09:45:00"})).await;
    assert_eq!(res.general(), Some("Availability slot updated successfully."), "{}", res.json);
    assert_eq!(res.ok()["end_time"], "09:45:00");
    coded(&t.json("PATCH", &one, Some(team.tok(1)), &json!({})).await, 404, "Availability slot not found.");
    // The public page lists active slots of an active mentor only.
    let profile: String = sqlx::query_scalar("SELECT id FROM user_mentor WHERE user_id = ?")
        .bind(team.id(0))
        .fetch_one(&t.pool)
        .await
        .unwrap();
    let public = format!("{M}/public/availability/{profile}/");
    assert_eq!(t.get(&public, Some(team.tok(2))).await.ok().as_array().unwrap().len(), 2);
    set_active(&t.pool, team.user(0), false).await;
    let res = t.get(&public, Some(team.tok(2))).await;
    assert_eq!(res.json["statusCode"], 404, "{}", res.json);
    set_active(&t.pool, team.user(0), true).await;
    // A delete removes the row.
    let res = t.json("DELETE", &one, tok, &json!({})).await;
    assert_eq!(res.general(), Some("Availability slot deleted successfully."), "{}", res.json);
    coded(&t.json("DELETE", &one, tok, &json!({})).await, 404, "Availability slot not found.");
    team.drop(&t.pool).await;
}
