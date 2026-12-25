//! A mentor's own sessions: create (grant, fields, strict keys, a weekly
//! series, a double submit), list, edit, complete and delete (by status,
//! with the participants' notices), and the Admin's list and moderation.

use axum::http::StatusCode;
use platform::permission::ROLE_REQUIRED_MESSAGE;
use serde_json::json;

use super::kit::{cell, ids, seat, session, session_body, set_active};
use super::{M, Team, mentor, notes};
use crate::common::{TestApp, adding_accounts, admin, token};
use crate::companies::{coded, fields};
use crate::projects::assert_failure;

#[tokio::test]
async fn a_mentor_creates_sessions_in_their_scope_once() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "ses", 3).await;
    let ((ig, _), (other, _)) = (super::ig(&t.pool, 10).await, super::ig(&t.pool, 11).await);
    mentor(&t.pool, team.user(0), "IG_MENTOR", &ig, Some(true)).await;
    mentor(&t.pool, team.user(1), "IG_MENTOR", &ig, Some(false)).await;
    let path = format!("{M}/session/create/");
    let title = format!("{} talk", team.mark);
    let body = session_body("IG_SESSION", &ig, &title, 48);
    let res = t.json("POST", &path, Some(team.tok(2)), &body).await;
    assert_failure(&res, StatusCode::FORBIDDEN, ROLE_REQUIRED_MESSAGE);
    let res = t.json("POST", &path, Some(team.tok(1)), &body).await;
    assert_failure(&res, StatusCode::FORBIDDEN, companies::actor::MENTOR_INACTIVE);
    let tok = Some(team.tok(0));
    let mut odd = body.clone();
    odd["status"] = json!("COMPLETED");
    fields(&t.json("POST", &path, tok, &odd).await, json!({"status": ["Unknown field."]}));
    let res = t.json("POST", &path, tok, &json!({"session_type": "IG_SESSION", "entity_id": ig})).await;
    fields(
        &res,
        json!({"title": ["This field is required."], "starts_at": ["This field is required."],
               "ends_at": ["This field is required."]}),
    );
    let res = t.json("POST", &path, tok, &session_body("IG_SESSION", &other, &title, 48)).await;
    fields(&res, json!({"non_field_errors": ["You do not have an active mentor grant for this ig."]}));
    let res = t.json("POST", &path, tok, &session_body("IG_SESSION", &ig, &title, -2)).await;
    fields(&res, json!({"starts_at": ["Session start time must be in the future."]}));
    let mut offline = body.clone();
    offline["mode"] = json!("OFFLINE");
    offline["meeting_link"] = json!("https://meet.example.org/y");
    let res = t.json("POST", &path, tok, &offline).await;
    fields(&res, json!({"meeting_link": ["Meeting link must not be provided for an offline session."]}));
    // A weekly series of three: the parent and two children, each with its MENTOR seat.
    let mut series = body.clone();
    let end = (chrono::Utc::now() + chrono::Duration::days(16)).format("%Y-%m-%d").to_string();
    series["is_recurring"] = json!(true);
    series["recurrence_type"] = json!("WEEKLY");
    series["recurrence_interval"] = json!(1);
    series["recurrence_end_date"] = json!(end);
    let res = t.json("POST", &path, tok, &series).await;
    let made = res.ok().clone();
    assert_eq!(res.general(), Some("Session created successfully."));
    assert_eq!(made["child_session_ids"].as_array().unwrap().len(), 2, "{made}");
    assert_eq!(made["recurrence_truncated"], false);
    let parent = made["id"].as_str().unwrap().to_owned();
    let children: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM mentorship_session WHERE parent_session_id = ?")
        .bind(&parent)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(children, 2);
    assert_eq!(super::kit::seats(&t.pool, &parent).await, [(team.id(0).to_owned(), "MENTOR".to_owned())]);
    assert_eq!(cell(&t.pool, "mentorship_session", "approved_by", &parent).await.as_deref(), Some(team.id(0)));
    // The same title and start again: refused, whether in turn or at once.
    let res = t.json("POST", &path, tok, &series).await;
    fields(&res, json!({"non_field_errors": ["A session with this exact title and start time already exists."]}));
    let twice = session_body("IG_SESSION", &ig, &format!("{title} 2"), 50);
    let codes = crate::common::at_once(&t, "POST", &path, vec![(team.tok(0).into(), twice.clone()); 3]).await;
    assert_eq!(codes.iter().filter(|c| **c == StatusCode::OK).count(), 1, "{codes:?}");
    // The list: the caller's live sessions only.
    let res = t.get(&format!("{M}/session/list/?search={}&perPage=50", team.mark), tok).await;
    assert_eq!(res.ok()["pagination"]["count"], 4, "{}", res.json);
    let res = t.get(&format!("{M}/session/list/{parent}/"), tok).await;
    assert_eq!(res.ok()["id"], parent.as_str());
    coded(&t.get(&format!("{M}/session/list/{parent}/"), Some(team.tok(1))).await, 404, "Session not found.");
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn edits_completion_and_deletion_follow_the_status() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "sed", 3).await;
    let (ig, _) = super::ig(&t.pool, 12).await;
    mentor(&t.pool, team.user(0), "IG_MENTOR", &ig, Some(true)).await;
    mentor(&t.pool, team.user(1), "IG_MENTOR", &ig, Some(true)).await;
    let title = format!("{} edit", team.mark);
    let ahead = session(&t.pool, team.user(0), "IG_SESSION", &ig, "SCHEDULED", (48, 49), None, &title).await;
    let started = session(&t.pool, team.user(0), "IG_SESSION", &ig, "SCHEDULED", (-2, -1), None, &title).await;
    seat(&t.pool, &ahead, team.user(2), "MENTEE").await;
    let tok = Some(team.tok(0));
    let edit = |id: &str| format!("{M}/session/update/{id}/");
    coded(&t.json("PATCH", &edit(&ahead), Some(team.tok(1)), &json!({"title": "x"})).await, 404, "Session not found.");
    let res = t.json("PATCH", &edit(&ahead), tok, &json!({"title": "x", "created_by": "y"})).await;
    fields(&res, json!({"created_by": ["Unknown field."]}));
    // An online session keeps no venue.
    let res = t.json("PATCH", &edit(&ahead), tok, &json!({"title": format!("{title} new"), "venue": "Hall"})).await;
    assert_eq!(res.ok()["title"], format!("{title} new"));
    assert_eq!(cell(&t.pool, "mentorship_session", "venue", &ahead).await.as_deref(), Some(""));
    let done = |id: &str| format!("{M}/session/complete/{id}/");
    t.json("POST", &done(&ahead), tok, &json!({}))
        .await
        .assert_bad("A session cannot be marked completed before it starts.");
    let res = t.json("POST", &done(&started), tok, &json!({})).await;
    assert_eq!(res.general(), Some("Session marked as completed."), "{}", res.json);
    assert_eq!(cell(&t.pool, "mentorship_session", "status", &started).await.as_deref(), Some("COMPLETED"));
    t.json("POST", &done(&started), tok, &json!({}))
        .await
        .assert_bad("Only a scheduled session can be marked completed (current status: COMPLETED).");
    let res = t.json("PATCH", &edit(&started), tok, &json!({"title": "late"})).await;
    res.assert_bad("Cannot edit a session that is completed.");
    // Deletion: never a completed session; a scheduled one tells its participants.
    t.json("DELETE", &edit(&started), tok, &json!({})).await.assert_bad("A completed session cannot be deleted.");
    let res = t.json("DELETE", &edit(&ahead), tok, &json!({})).await;
    assert_eq!(res.general(), Some("Session deleted successfully."), "{}", res.json);
    assert_eq!(cell(&t.pool, "mentorship_session", "is_deleted", &ahead).await.as_deref(), Some("1"));
    let got = notes(&t.pool, team.id(2)).await;
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0].0, "Session Cancelled");
    assert!(got[0].1.starts_with(&format!("The session \"{title} new\" on ")), "{got:?}");
    assert_eq!(notes(&t.pool, team.id(0)).await, Vec::<(String, String)>::new());
    coded(&t.json("DELETE", &edit(&ahead), tok, &json!({})).await, 404, "Session not found.");
    // A deactivated mentor can no longer act on their sessions.
    set_active(&t.pool, team.user(0), false).await;
    let res = t.json("POST", &done(&started), tok, &json!({})).await;
    assert_failure(&res, StatusCode::FORBIDDEN, companies::actor::MENTOR_INACTIVE);
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn admins_list_and_moderate_sessions() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "sad", 1).await;
    let (ig, _) = super::ig(&t.pool, 13).await;
    mentor(&t.pool, team.user(0), "IG_MENTOR", &ig, Some(true)).await;
    let title = format!("{} mod", team.mark);
    let pending = session(&t.pool, team.user(0), "IG_SESSION", &ig, "PENDING_APPROVAL", (24, 25), None, &title).await;
    let boss = admin(&t.pool).await;
    let tok = token(&boss);
    let res = t.get(&format!("{M}/session/admin/list/?search={}", team.mark), Some(team.tok(0))).await;
    assert_failure(&res, StatusCode::FORBIDDEN, ROLE_REQUIRED_MESSAGE);
    let res = t.get(&format!("{M}/session/admin/list/?search={}", team.mark), Some(&tok)).await;
    assert_eq!(ids(res.ok()), [pending.as_str()]);
    let verify = format!("{M}/session/admin/verify/{pending}/");
    let res = t.json("PATCH", &verify, Some(&tok), &json!({"status": "CANCELLED"})).await;
    res.assert_bad("Invalid status transition for this session.");
    let res = t.json("PATCH", &verify, Some(&tok), &json!({"status": "SCHEDULED", "note": "x"})).await;
    fields(&res, json!({"note": ["Unknown field."]}));
    let res = t.json("PATCH", &verify, Some(&tok), &json!({"status": "SCHEDULED"})).await;
    assert_eq!(res.general(), Some("Session status updated to SCHEDULED successfully."), "{}", res.json);
    assert_eq!(cell(&t.pool, "mentorship_session", "approved_by", &pending).await, Some(boss.id.clone()));
    let res = t.json("PATCH", &verify, Some(&tok), &json!({"status": "CANCELLED"})).await;
    assert_eq!(res.general(), Some("Session status updated to CANCELLED successfully."), "{}", res.json);
    coded(
        &t.json("PATCH", &format!("{M}/session/admin/verify/nope/"), Some(&tok), &json!({})).await,
        404,
        "Session not found.",
    );
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn the_global_scope_still_needs_a_real_entity() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "sgl", 1).await;
    let app = super::application(&t.pool, team.user(0), team.user(0), "MENTOR", "APPROVED", None, &[]).await;
    super::grant_row(&t.pool, &app, "MENTOR", None, team.user(0)).await;
    super::profile(&t.pool, team.user(0), true).await;
    super::role(&t.pool, team.user(0), "Mentor").await;
    let body = session_body("IG_SESSION", "no-such-ig", &format!("{} talk", team.mark), 48);
    let res = t.json("POST", &format!("{M}/session/create/"), Some(team.tok(0)), &body).await;
    fields(&res, json!({"entity_id": ["Invalid pk \"no-such-ig\" - object does not exist."]}));
    team.drop(&t.pool).await;
}
