//! Who sees and joins a session (D-Q6): an IG session its group's
//! learners, a campus session its college's members, a company session the
//! company's verified members and its mentors. A deactivated mentor's
//! sessions leave the list (Q5). Seats: capacity, one per user, ended
//! sessions, and the creator adding a participant.

use axum::http::StatusCode;
use serde_json::json;

use super::kit::{ids, ig_member, member, seats, session, set_active};
use super::{M, Team, mentor};
use crate::common::{Pending, TestApp, adding_accounts, at_once, reset};
use crate::companies::fields;

fn join(id: &str) -> String {
    format!("{M}/session/participation/join/{id}/")
}

#[tokio::test]
async fn each_kind_reaches_its_own_audience() {
    let _accounts = adding_accounts().await;
    let Some(pending) = Pending::new(&[]).await else { return };
    // A second core on the same Redis: its role-version bump reaches the app's cache.
    let core = pending.core().await;
    let t = pending.start().await;
    let team = Team::new(&t.pool, "aud", 6).await;
    let (ig, _) = super::ig(&t.pool, 0).await;
    let college = team.org(&t.pool, "College", "college").await;
    let (_, company) = team.company(&t.pool, 0, "verified", "co").await;
    mentor(&t.pool, team.user(0), "IG_MENTOR", &ig, Some(true)).await;
    mentor(&t.pool, team.user(1), "CAMPUS_MENTOR", &college, Some(true)).await;
    mentor(&t.pool, team.user(2), "COMPANY_MENTOR", &company, Some(true)).await;
    ig_member(&t.pool, team.user(3), &ig).await;
    member(&t.pool, team.user(3), &college).await;
    member(&t.pool, team.user(4), &company).await;
    let title = format!("{} open", team.mark);
    let s_ig = session(&t.pool, team.user(0), "ig_session", &ig, "SCHEDULED", (24, 25), None, &title).await;
    let s_campus =
        session(&t.pool, team.user(1), "CAMPUS_SESSION", &college, "SCHEDULED", (24, 25), None, &title).await;
    let s_company =
        session(&t.pool, team.user(2), "COMPANY_SESSION", &company, "SCHEDULED", (24, 25), None, &title).await;
    session(&t.pool, team.user(0), "IG_SESSION", &ig, "CANCELLED", (24, 25), None, &title).await;
    session(&t.pool, team.user(0), "IG_SESSION", &ig, "SCHEDULED", (-3, -2), None, &title).await;
    let seen = |i: usize| {
        let path = format!("{M}/session/available/?search={}&perPage=50", team.mark);
        let t = &t;
        let tok = team.tok(i).to_owned();
        async move {
            let mut got = ids(t.get(&path, Some(&tok)).await.ok());
            got.sort();
            got
        }
    };
    let sorted = |mut v: Vec<String>| {
        v.sort();
        v
    };
    assert_eq!(seen(3).await, sorted(vec![s_ig.clone(), s_campus.clone()]));
    assert_eq!(seen(4).await, [s_company.as_str()]);
    // An inactive IG link and an unverified company link reach nothing.
    ig_member(&t.pool, team.user(5), &ig).await;
    member(&t.pool, team.user(5), &company).await;
    for sql in [
        "UPDATE user_ig_link SET is_active = 0 WHERE user_id = ?",
        "UPDATE user_organization_link SET verified = 0 WHERE user_id = ?",
    ] {
        sqlx::query(sql).bind(team.id(5)).execute(&t.pool).await.unwrap();
    }
    assert_eq!(seen(5).await, Vec::<String>::new());
    // The company's owner and its mentor are in its audience too.
    assert_eq!(seen(0).await, [s_company.as_str()]);
    assert_eq!(seen(2).await, [s_company.as_str()]);
    // A meeting link only for the sessions one is seated in.
    let path = format!("{M}/session/available/?search={}", team.mark);
    let row = |res: &crate::common::Res, id: &str| {
        res.ok()["data"].as_array().unwrap().iter().find(|r| r["id"] == id).cloned().unwrap()
    };
    let res = t.get(&path, Some(team.tok(3))).await;
    assert_eq!(row(&res, &s_ig)["meeting_link"], json!(null), "{}", res.json);
    t.json("POST", &join(&s_company), Some(team.tok(3)), &json!({}))
        .await
        .assert_bad("You are not eligible to join this session.");
    t.json("POST", &join(&s_ig), Some(team.tok(5)), &json!({}))
        .await
        .assert_bad("You are not eligible to join this session.");
    let res = t.json("POST", &join(&s_ig), Some(team.tok(3)), &json!({})).await;
    assert_eq!(res.general(), Some("Successfully joined the session."), "{}", res.json);
    assert_eq!(res.ok()["participant_role"], "MENTEE");
    let res = t.get(&path, Some(team.tok(3))).await;
    assert_eq!(row(&res, &s_ig)["meeting_link"], "https://meet.example.org/x");
    // Every link for mentor.view_session_links (Admins), seated or not.
    let res = t.get(&path, Some(team.tok(4))).await;
    assert_eq!(row(&res, &s_company)["meeting_link"], json!(null), "{}", res.json);
    super::role(&t.pool, team.user(4), "Admins").await;
    core.permissions.invalidate(team.id(4)).await;
    let res = t.get(&path, Some(team.tok(4))).await;
    assert_eq!(row(&res, &s_company)["meeting_link"], "https://meet.example.org/x", "{}", res.json);
    reset(&t.pool, team.user(4)).await;
    core.permissions.invalidate(team.id(4)).await;
    t.json("POST", &join(&s_company), Some(team.tok(4)), &json!({})).await.ok();
    // A deactivated mentor's sessions are not offered, nor joinable.
    set_active(&t.pool, team.user(1), false).await;
    assert_eq!(seen(3).await, [s_ig.as_str()]);
    t.json("POST", &join(&s_campus), Some(team.tok(3)), &json!({}))
        .await
        .assert_bad("You are not eligible to join this session.");
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn seats_are_capped_once_per_user_and_only_ahead() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "cap", 6).await;
    let (ig, _) = super::ig(&t.pool, 1).await;
    mentor(&t.pool, team.user(0), "IG_MENTOR", &ig, Some(true)).await;
    for i in 1..6 {
        ig_member(&t.pool, team.user(i), &ig).await;
    }
    let title = format!("{} cap", team.mark);
    let full = session(&t.pool, team.user(0), "IG_SESSION", &ig, "SCHEDULED", (24, 25), Some(2), &title).await;
    let all: Vec<(String, serde_json::Value)> = (1..5).map(|i| (team.tok(i).to_owned(), json!({}))).collect();
    let codes = at_once(&t, "POST", &join(&full), all).await;
    assert_eq!(codes.iter().filter(|c| **c == StatusCode::OK).count(), 2, "{codes:?}");
    let mentees = seats(&t.pool, &full).await.into_iter().filter(|(_, r)| r == "MENTEE").count();
    assert_eq!(mentees, 2);
    t.json("POST", &join(&full), Some(team.tok(5)), &json!({}))
        .await
        .assert_bad("Session has reached its maximum participant limit.");
    // One seat however often a user asks at once.
    let open = session(&t.pool, team.user(0), "IG_SESSION", &ig, "SCHEDULED", (24, 25), None, &title).await;
    let codes = at_once(&t, "POST", &join(&open), vec![(team.tok(5).to_owned(), json!({})); 3]).await;
    assert_eq!(codes.iter().filter(|c| **c == StatusCode::OK).count(), 1, "{codes:?}");
    assert_eq!(seats(&t.pool, &open).await.len(), 2);
    t.json("POST", &join(&open), Some(team.tok(5)), &json!({}))
        .await
        .assert_bad("You have already joined this session.");
    fields(
        &t.json("POST", &join(&open), Some(team.tok(4)), &json!({"role": "MENTOR"})).await,
        json!({"role": ["Unknown field."]}),
    );
    let ended = session(&t.pool, team.user(0), "IG_SESSION", &ig, "SCHEDULED", (-3, -2), None, &title).await;
    t.json("POST", &join(&ended), Some(team.tok(4)), &json!({})).await.assert_bad("This session has already ended.");
    let done = session(&t.pool, team.user(0), "IG_SESSION", &ig, "COMPLETED", (24, 25), None, &title).await;
    t.json("POST", &join(&done), Some(team.tok(4)), &json!({}))
        .await
        .assert_bad("Only scheduled sessions can be joined.");
    t.json("POST", &join("nope"), Some(team.tok(4)), &json!({})).await.assert_bad("Session not found.");
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn the_creator_adds_an_eligible_participant_by_muid() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "add", 4).await;
    let (ig, _) = super::ig(&t.pool, 2).await;
    mentor(&t.pool, team.user(0), "IG_MENTOR", &ig, Some(true)).await;
    mentor(&t.pool, team.user(3), "IG_MENTOR", &ig, Some(true)).await;
    ig_member(&t.pool, team.user(1), &ig).await;
    let title = format!("{} add", team.mark);
    let s = session(&t.pool, team.user(0), "IG_SESSION", &ig, "SCHEDULED", (24, 25), None, &title).await;
    let path = format!("{M}/session/participant/add/{s}/");
    let body = |i: usize| json!({"muid": team.user(i).muid});
    t.json("POST", &path, Some(team.tok(3)), &body(1))
        .await
        .assert_bad("You do not have permission to add participants to this session.");
    let tok = Some(team.tok(0));
    fields(&t.json("POST", &path, tok, &json!({})).await, json!({"muid": ["This field is required."]}));
    fields(&t.json("POST", &path, tok, &json!({"muid": "x", "role": "y"})).await, json!({"role": ["Unknown field."]}));
    t.json("POST", &path, tok, &json!({"muid": "nobody@mulearn"}))
        .await
        .assert_bad("User with this muid not found or is suspended.");
    t.json("POST", &path, tok, &body(2)).await.assert_bad("This user is not eligible to join this session.");
    let res = t.json("POST", &path, tok, &body(1)).await;
    assert_eq!(res.general(), Some("Successfully added participant to the session."), "{}", res.json);
    assert_eq!(res.ok()["mu_id"], team.user(1).muid.as_str(), "{}", res.json);
    t.json("POST", &path, tok, &body(1)).await.assert_bad("This user is already a participant of this session.");
    team.drop(&t.pool).await;
}
