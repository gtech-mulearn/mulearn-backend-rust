//! Participant records: the creator's list and updates (attendance, note,
//! minutes), a mentee's feedback once attended (W4-MEN-17: a MENTEE seat
//! only), and a user's history.

use axum::http::StatusCode;
use platform::permission::ROLE_REQUIRED_MESSAGE;
use serde_json::json;

use super::kit::{cell, ids, seat, session};
use super::{M, Team, mentor};
use crate::common::{TestApp, adding_accounts};
use crate::companies::{coded, fields};
use crate::projects::assert_failure;

#[tokio::test]
async fn the_creator_records_attendance_and_mentees_give_feedback() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "par", 4).await;
    let (ig, _) = super::ig(&t.pool, 3).await;
    mentor(&t.pool, team.user(0), "IG_MENTOR", &ig, Some(true)).await;
    mentor(&t.pool, team.user(3), "IG_MENTOR", &ig, Some(true)).await;
    let title = format!("{} rec", team.mark);
    let s = session(&t.pool, team.user(0), "IG_SESSION", &ig, "COMPLETED", (-3, -2), None, &title).await;
    let link = seat(&t.pool, &s, team.user(1), "MENTEE").await;
    seat(&t.pool, &s, team.user(3), "CO_MENTOR").await;
    // The list: the creator's only.
    let list = format!("{M}/session/participant/list/{s}/");
    let res = t.get(&format!("{list}?search={}", team.user(1).muid), Some(team.tok(0))).await;
    assert_eq!(ids(res.ok()), [link.as_str()]);
    coded(
        &t.get(&list, Some(team.tok(3))).await,
        403,
        "You don't have permission to view participants for this session.",
    );
    assert_failure(&t.get(&list, Some(team.tok(1))).await, StatusCode::FORBIDDEN, ROLE_REQUIRED_MESSAGE);
    // Feedback needs an attended MENTEE seat.
    let feedback = format!("{M}/session/participant/feedback/{s}/");
    let say = |i: usize, body: serde_json::Value| {
        let (t, path, tok) = (&t, feedback.clone(), team.tok(i).to_owned());
        async move { t.json("PATCH", &path, Some(&tok), &body).await }
    };
    coded(&say(3, json!({"rating": 4})).await, 404, "You are not a participant of this session.");
    coded(&say(2, json!({"rating": 4})).await, 404, "You are not a participant of this session.");
    let res = say(1, json!({"rating": 4})).await;
    fields(&res, json!({"non_field_errors": ["You can only leave feedback for sessions you have attended."]}));
    // Records: the creator's only, strict, minutes above zero.
    let update = format!("{M}/session/participant/update/{link}/");
    let res = t.json("PATCH", &update, Some(team.tok(3)), &json!({"attendance_status": "ATTENDED"})).await;
    coded(&res, 403, "You don't have permission to update participants for this session.");
    coded(
        &t.json("PATCH", &format!("{M}/session/participant/update/nope/"), Some(team.tok(0)), &json!({})).await,
        404,
        "Participant record not found.",
    );
    let tok = Some(team.tok(0));
    let res = t.json("PATCH", &update, tok, &json!({"feedback": "mine"})).await;
    fields(&res, json!({"feedback": ["Unknown field."]}));
    let res = t.json("PATCH", &update, tok, &json!({"attendance_status": "LATE"})).await;
    fields(&res, json!({"attendance_status": ["\"LATE\" is not a valid choice."]}));
    let res = t.json("PATCH", &update, tok, &json!({"contributed_minutes": 0})).await;
    fields(&res, json!({"non_field_errors": ["Contributed minutes must be greater than zero."]}));
    let body = json!({"attendance_status": "ATTENDED", "progress_note": "Good", "contributed_minutes": 30});
    let res = t.json("PATCH", &update, tok, &body).await;
    assert_eq!(res.ok(), &body);
    assert_eq!(res.general(), Some("Participant record updated successfully."));
    // Now the mentee may rate, 1 to 5, with text that is not blank.
    fields(
        &say(1, json!({})).await,
        json!({"non_field_errors": ["At least one of 'feedback' or 'rating' must be provided."]}),
    );
    fields(&say(1, json!({"rating": 6})).await, json!({"rating": ["Rating must be between 1 and 5."]}));
    fields(&say(1, json!({"feedback": "  "})).await, json!({"feedback": ["Feedback cannot be empty."]}));
    fields(&say(1, json!({"rating": 5, "note": "x"})).await, json!({"note": ["Unknown field."]}));
    let res = say(1, json!({"feedback": "Great", "rating": 5})).await;
    assert_eq!(res.general(), Some("Feedback submitted successfully."), "{}", res.json);
    assert_eq!(res.ok()["feedback"], "Great");
    assert_eq!(cell(&t.pool, "mentorship_session_user_link", "rating", &link).await.as_deref(), Some("5"));
    // The history: the caller's seats on live sessions.
    let res = t.get(&format!("{M}/session/participant/history/?search={}", team.mark), Some(team.tok(1))).await;
    assert_eq!(ids(res.ok()), [link.as_str()]);
    assert_eq!(res.ok()["data"][0]["session_title"], title.as_str());
    sqlx::query("UPDATE mentorship_session SET is_deleted = 1 WHERE id = ?").bind(&s).execute(&t.pool).await.unwrap();
    let res = t.get(&format!("{M}/session/participant/history/?search={}", team.mark), Some(team.tok(1))).await;
    assert_eq!(res.ok()["pagination"]["count"], 0);
    team.drop(&t.pool).await;
}
