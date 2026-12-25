//! The mentor's own pages: `profile/` (GET, PATCH), `profile/completion/`,
//! `analytics/personal/` (deleted sessions count nowhere, W4-MEN-14;
//! `karma_earned` stays 0, Q7) and `activity/`; and the public profile and
//! availability any signed-in user reads.

use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{M, Team, application, ig, mentor, profile, role};
use crate::common::{Fixture, TestApp, adding_accounts};
use crate::companies::{coded, fields};

/// A session `mentor` created; its id.
async fn session(pool: &MySqlPool, mentor: &Fixture, title: &str, status: &str, deleted: bool, days: i64) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO mentorship_session (id, title, starts_at, ends_at, status, is_deleted, created_by, created_at,
                                         updated_by, updated_at)
         VALUES (?, ?, UTC_TIMESTAMP() + INTERVAL ? DAY, UTC_TIMESTAMP() + INTERVAL ? DAY + INTERVAL 1 HOUR, ?, ?, ?,
                 UTC_TIMESTAMP() - INTERVAL ? MINUTE, ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(title)
    .bind(days)
    .bind(days)
    .bind(status)
    .bind(deleted)
    .bind(&mentor.id)
    .bind(10 - days)
    .bind(&mentor.id)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// A participant link of a session.
async fn joined(
    pool: &MySqlPool,
    session: &str,
    user: &Fixture,
    role: &str,
    minutes: Option<i64>,
    rating: Option<i64>,
) {
    sqlx::query(
        "INSERT INTO mentorship_session_user_link (id, session_id, user_id, participant_role, contributed_minutes,
                                                   rating, feedback, created_at)
         VALUES (UUID(), ?, ?, ?, ?, ?, IF(? IS NULL, NULL, 'Great'), UTC_TIMESTAMP())",
    )
    .bind(session)
    .bind(&user.id)
    .bind(role)
    .bind(minutes)
    .bind(rating)
    .bind(rating)
    .execute(pool)
    .await
    .unwrap();
}

/// An availability slot of `mentor`.
async fn slot(pool: &MySqlPool, mentor: &Fixture, weekday: i64, start: &str, ig: Option<&str>, active: bool) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO mentor_availability_slot (id, mentor_user_id, ig_id, weekday, start_time, end_time, is_active,
                                               created_by, created_at, updated_by, updated_at)
         VALUES (?, ?, ?, ?, ?, ADDTIME(?, '01:00:00'), ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(&mentor.id)
    .bind(ig)
    .bind(weekday)
    .bind(start)
    .bind(start)
    .bind(active)
    .bind(&mentor.id)
    .bind(&mentor.id)
    .execute(pool)
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn a_mentor_reads_and_edits_their_profile_and_its_completion() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "prf", 2).await;
    let (g, _) = ig(&t.pool, 8).await;
    mentor(&t.pool, team.user(0), "IG_MENTOR", &g, Some(true)).await;
    let tok = Some(team.tok(0));
    let res = t.get(&format!("{M}/profile/"), tok).await;
    let data = res.ok().clone();
    assert_eq!(res.general(), Some("Successfully retrieved mentor profile."));
    assert_eq!((&data["about"], &data["linkedin"]), (&json!("About me"), &json!(null)));
    assert_eq!(data["preferred_igs"], json!([{"id": g, "status": "active"}]));
    assert_eq!(data["applications"].as_array().unwrap().len(), 1);
    let completion = format!("{M}/profile/completion/");
    assert_eq!(
        t.get(&completion, tok).await.ok(),
        &json!({"percentage": 50, "checklist": {"about": true, "expertise": false, "linkedin": false,
                                                 "preferred_igs": true}})
    );
    let link = "https://www.linkedin.com/in/w4c-profile";
    let res = t
        .json("PATCH", &format!("{M}/profile/"), tok, &json!({"expertise": "Rust", "hours": "1-2", "linkedin": link}))
        .await;
    assert_eq!(res.general(), Some("Mentor profile updated successfully."), "{}", res.json);
    let data = res.ok();
    assert_eq!((&data["expertise"], &data["hours"], &data["linkedin"]), (&json!("Rust"), &json!("1-2"), &json!(link)));
    assert_eq!(t.get(&completion, tok).await.ok()["percentage"], 100);
    let path = format!("{M}/profile/");
    fields(
        &t.json("PATCH", &path, tok, &json!({"about": "<script>"})).await,
        json!({"about": [mentors::form::SCRIPT]}),
    );
    let res = t.json("PATCH", &path, tok, &json!({"expertise": "x".repeat(5001)})).await;
    fields(&res, json!({"expertise": ["Value exceeds maximum allowed length of 5000 characters."]}));
    fields(
        &t.json("PATCH", &path, tok, &json!({"hours": "9"})).await,
        json!({"hours": ["\"9\" is not a valid choice."]}),
    );
    let long = format!("https://www.linkedin.com/in/{}", "a".repeat(40));
    let res = t.json("PATCH", &path, tok, &json!({"linkedin": long})).await;
    fields(&res, json!({"linkedin": [mentors::form::linkedin(&long).unwrap_err()]}));
    // The Mentor role without a profile.
    role(&t.pool, team.user(1), "Mentor").await;
    coded(&t.get(&path, Some(team.tok(1))).await, 404, "No approved mentor profiles found.");
    coded(&t.json("PATCH", &path, Some(team.tok(1)), &json!({"about": "x"})).await, 404, "Mentor profile not found.");
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn the_public_pages_show_an_approved_mentor_and_their_active_slots() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "ppb", 3).await;
    let (g, _) = ig(&t.pool, 8).await;
    let m = team.user(0);
    mentor(&t.pool, m, "IG_MENTOR", &g, None).await;
    let id = profile(&t.pool, m, true).await;
    application(&t.pool, m, m, "COMPANY_MENTOR", "REJECTED", None, &[]).await;
    let viewer = Some(team.tok(1));
    let res = t.get(&format!("{M}/public/profile/{id}/"), viewer).await;
    let data = res.ok();
    assert_eq!(data["id"], json!(id));
    let apps = data["applications"].as_array().unwrap();
    assert_eq!(apps.len(), 1, "approved applications only: {apps:?}");
    assert_eq!(apps[0]["status"], "APPROVED");
    let with_group = slot(&t.pool, m, 2, "10:00:00", Some(&g), true).await;
    let without = slot(&t.pool, m, 1, "09:00:00", None, true).await;
    slot(&t.pool, m, 0, "08:00:00", None, false).await;
    let res = t.get(&format!("{M}/public/availability/{id}/"), viewer).await;
    let rows = res.ok().as_array().unwrap().clone();
    let ids: Vec<&Value> = rows.iter().map(|r| &r["id"]).collect();
    assert_eq!(ids, [&json!(without), &json!(with_group)]);
    assert!(rows[0].get("ig_name").is_none(), "DRF skips the group name: {}", rows[0]);
    assert_eq!((&rows[0]["start_time"], &rows[0]["end_time"]), (&json!("09:00:00"), &json!("10:00:00")));
    assert!(rows[1]["ig_name"].is_string());
    // A profile without an approved application.
    let other = profile(&t.pool, team.user(2), true).await;
    let res = t.get(&format!("{M}/public/profile/{other}/"), viewer).await;
    coded(&res, 403, "This user is not an approved mentor.");
    team.drop(&t.pool).await;
}

#[tokio::test]
async fn the_mentors_numbers_and_feed_leave_deleted_sessions_out() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "pan", 2).await;
    let (g, _) = ig(&t.pool, 8).await;
    let (m, mentee) = (team.user(0), team.user(1));
    mentor(&t.pool, m, "IG_MENTOR", &g, Some(true)).await;
    let done = session(&t.pool, m, "Done", "COMPLETED", false, -2).await;
    joined(&t.pool, &done, m, "MENTOR", Some(90), None).await;
    joined(&t.pool, &done, mentee, "MENTEE", None, Some(4)).await;
    let next = session(&t.pool, m, "Next", "SCHEDULED", false, 3).await;
    let gone = session(&t.pool, m, "Gone", "COMPLETED", true, -1).await;
    joined(&t.pool, &gone, m, "MENTOR", Some(600), None).await;
    joined(&t.pool, &gone, mentee, "MENTEE", None, Some(1)).await;
    let res = t.get(&format!("{M}/analytics/personal/"), Some(team.tok(0))).await;
    let mut data = res.ok().clone();
    let recent = data["recent_feedback"].as_array_mut().unwrap().pop().unwrap();
    assert_eq!(
        data,
        json!({"sessions": {"total": 2, "completed": 1, "upcoming": 1, "cancelled": 0}, "karma_earned": 0,
               "hours_contributed": 1.5, "profile_hours": null, "rating": {"average": 4.0, "count": 1},
               "recent_feedback": []})
    );
    assert_eq!(
        (&recent["session_id"], &recent["session_title"], &recent["rating"], &recent["feedback"]),
        (&json!(done), &json!("Done"), &json!(4), &json!("Great"))
    );
    let res = t.get(&format!("{M}/activity/"), Some(team.tok(0))).await;
    let page = res.ok();
    assert_eq!(page["pagination"]["count"], 2);
    let ids: Vec<&Value> = page["data"].as_array().unwrap().iter().map(|r| &r["id"]).collect();
    assert_eq!(ids, [&json!(next), &json!(done)], "newest first, the deleted one left out");
    team.drop(&t.pool).await;
}
