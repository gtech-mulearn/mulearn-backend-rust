//! Student session requests: a group's learner asks (IG sessions only, one
//! pending request per title and start), sees their requests, and a mentor
//! of that group approves (the session becomes theirs) or declines.

use axum::http::StatusCode;
use platform::permission::ROLE_REQUIRED_MESSAGE;
use serde_json::json;

use super::kit::{cell, ids, ig_member, seats, session_body};
use super::{M, Team, mentor};
use crate::common::{TestApp, adding_accounts};
use crate::companies::{coded, fields};
use crate::projects::assert_failure;

#[tokio::test]
async fn a_learner_asks_and_the_groups_mentor_decides() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "req", 4).await;
    let ((ig, _), (other, _)) = (super::ig(&t.pool, 6).await, super::ig(&t.pool, 7).await);
    mentor(&t.pool, team.user(0), "IG_MENTOR", &ig, Some(true)).await;
    mentor(&t.pool, team.user(3), "IG_MENTOR", &other, Some(true)).await;
    ig_member(&t.pool, team.user(1), &ig).await;
    let ask = format!("{M}/session/student/request/");
    let title = format!("{} help", team.mark);
    let body = session_body("IG_SESSION", &ig, &title, 72);
    let res = t.json("POST", &ask, Some(team.tok(2)), &body).await;
    fields(&res, json!({"entity_id": ["You are not a member of this Interest Group."]}));
    let res = t.json("POST", &ask, Some(team.tok(1)), &session_body("CAMPUS_SESSION", &ig, &title, 72)).await;
    let only = "Only Interest Group sessions can be requested. Company- and campus-scoped sessions are not supported.";
    fields(&res, json!({"session_type": [only]}));
    let mut odd = body.clone();
    odd["requested_by"] = json!(team.id(2));
    fields(&t.json("POST", &ask, Some(team.tok(1)), &odd).await, json!({"requested_by": ["Unknown field."]}));
    let res = t.json("POST", &ask, Some(team.tok(1)), &body).await;
    assert_eq!(
        res.general(),
        Some("Session request submitted successfully. A mentor will review your request shortly."),
        "{}",
        res.json
    );
    let id = res.ok()["id"].as_str().unwrap().to_owned();
    assert_eq!(cell(&t.pool, "mentorship_session", "status", &id).await.as_deref(), Some("REQUESTED"));
    assert_eq!(cell(&t.pool, "mentorship_session", "requested_by", &id).await.as_deref(), Some(team.id(1)));
    assert_eq!(seats(&t.pool, &id).await, [(team.id(1).to_owned(), "MENTEE".to_owned())]);
    let res = t.json("POST", &ask, Some(team.tok(1)), &body).await;
    let twice = "You already have a pending request for a session with the same title and start time for this entity.";
    fields(&res, json!({"non_field_errors": [twice]}));
    // Who sees it: the learner, and a mentor of the group.
    let mine = format!("{M}/session/student/my-requests/?search={}", team.mark);
    assert_eq!(ids(t.get(&mine, Some(team.tok(1))).await.ok()), [id.as_str()]);
    let inbox = format!("{M}/session/student-requests/?search={}", team.mark);
    assert_eq!(ids(t.get(&inbox, Some(team.tok(0))).await.ok()), [id.as_str()]);
    assert_eq!(t.get(&inbox, Some(team.tok(3))).await.ok()["pagination"]["count"], 0);
    assert_failure(&t.get(&inbox, Some(team.tok(1))).await, StatusCode::FORBIDDEN, ROLE_REQUIRED_MESSAGE);
    // The decision.
    let verify = |id: &str| format!("{M}/session/student-requests/{id}/verify/");
    let res = t.json("PATCH", &verify(&id), Some(team.tok(3)), &json!({"status": "APPROVED"})).await;
    coded(&res, 403, "You do not have permission to act on this session request.");
    let tok = Some(team.tok(0));
    fields(
        &t.json("PATCH", &verify(&id), tok, &json!({"status": "MAYBE"})).await,
        json!({"status": ["\"MAYBE\" is not a valid choice."]}),
    );
    fields(
        &t.json("PATCH", &verify(&id), tok, &json!({"status": "APPROVED", "title": "x"})).await,
        json!({"title": ["Unknown field."]}),
    );
    let past = (chrono::Utc::now() - chrono::Duration::hours(1)).format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let res = t.json("PATCH", &verify(&id), tok, &json!({"status": "APPROVED", "starts_at": past})).await;
    fields(&res, json!({"starts_at": ["Session start time must be in the future."]}));
    let res = t
        .json("PATCH", &verify(&id), tok, &json!({"status": "APPROVED", "meeting_link": "https://meet.example.org/r"}))
        .await;
    assert_eq!(
        res.general(),
        Some("Session request approved and scheduled. You can manage it from your sessions dashboard."),
        "{}",
        res.json
    );
    assert_eq!(cell(&t.pool, "mentorship_session", "status", &id).await.as_deref(), Some("SCHEDULED"));
    assert_eq!(cell(&t.pool, "mentorship_session", "created_by", &id).await.as_deref(), Some(team.id(0)));
    assert_eq!(cell(&t.pool, "mentorship_session", "approved_by", &id).await.as_deref(), Some(team.id(0)));
    assert_eq!(seats(&t.pool, &id).await.len(), 2);
    let res = t.json("PATCH", &verify(&id), tok, &json!({"status": "REJECTED"})).await;
    coded(&res, 404, "Session request not found or is not in REQUESTED status.");
    // A second request, declined.
    let again = session_body("IG_SESSION", &ig, &format!("{title} 2"), 96);
    let other_id = t.json("POST", &ask, Some(team.tok(1)), &again).await.ok()["id"].as_str().unwrap().to_owned();
    let res = t.json("PATCH", &verify(&other_id), tok, &json!({"status": "REJECTED"})).await;
    assert_eq!(res.general(), Some("Session request rejected."), "{}", res.json);
    assert_eq!(cell(&t.pool, "mentorship_session", "status", &other_id).await.as_deref(), Some("REJECTED"));
    assert_eq!(cell(&t.pool, "mentorship_session", "created_by", &other_id).await.as_deref(), Some(team.id(1)));
    team.drop(&t.pool).await;
}
