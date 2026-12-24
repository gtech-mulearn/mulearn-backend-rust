//! `change-student-type/<member_id>/` (W3-CMP-3: an unknown member is a 400, `is_alumni` is required, only
//! that column changes) and `assign-mentor/` (one pending nomination, its mentor profile and notification in
//! one transaction, audited).

use axum::http::StatusCode;
use campus::manage::mentor::{ALREADY, NO_MUID, NO_STUDENT, NOT_MEMBER};
use campus::manage::student::NO_STUDENT as NO_MEMBER;
use chrono::NaiveDateTime;
use serde_json::json;

use super::{at, audits};
use crate::campus::World;
use crate::common::TestApp;

#[tokio::test]
async fn the_student_type_is_set_on_the_member_link_only() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "mst").await;
    let college = w.lone_college("c", "W3MST").await;
    let elsewhere = w.lone_college("e", "W3MSU").await;
    let (_, tok) = w.campus_lead("Lead", &college).await;
    let student = w.member("Student", &college).await;
    let outsider = w.member("Outsider", &elsewhere).await;
    let path = |id: &str| at(&format!("change-student-type/{id}/"));
    let res = t.json("PATCH", &path(&student.id), Some(&tok), &json!({})).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.json["message"]["is_alumni"], json!(["This field is required."]), "{}", res.json);
    let res = t.json("PATCH", &path(&student.id), Some(&tok), &json!({"is_alumni": true, "muid": "x"})).await;
    assert_eq!(res.json["message"]["muid"], json!(["Unknown field."]), "{}", res.json);
    assert!(res.json["message"].get("is_alumni").is_none(), "unknown keys first");
    for id in [outsider.id.as_str(), "w3zd-nobody"] {
        t.json("PATCH", &path(id), Some(&tok), &json!({"is_alumni": true})).await.assert_bad(NO_MEMBER);
    }
    let alumni = || async {
        let flags: Vec<(Option<bool>,)> =
            sqlx::query_as("SELECT is_alumni FROM user_organization_link WHERE user_id = ? ORDER BY created_at")
                .bind(&student.id)
                .fetch_all(&t.pool)
                .await
                .unwrap();
        flags.into_iter().map(|(f,)| f).collect::<Vec<_>>()
    };
    let res = t.json("PATCH", &path(&student.id), Some(&tok), &json!({"is_alumni": "true"})).await;
    assert_eq!((res.ok(), res.general()), (&json!({}), Some("Student Type updated successfully")));
    assert_eq!(alumni().await, [Some(true)]);
    let res =
        t.waits_for_user(&student.id, "PATCH", &path(&student.id), Some(&tok), &json!({"is_alumni": false})).await;
    res.ok();
    assert_eq!(alumni().await, [Some(false)]);
    w.done().await;
}

/// A nomination's id, tier, status, reason, expiry and creation time.
type Application = (String, String, String, Option<String>, Option<NaiveDateTime>, NaiveDateTime);

#[tokio::test]
async fn a_nomination_is_one_pending_application_with_its_notification() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "mmn").await;
    let college = w.lone_college("c", "W3MMN").await;
    let elsewhere = w.lone_college("e", "W3MMO").await;
    let (lead, tok) = w.campus_lead("Lead", &college).await;
    let student = w.member("Student", &college).await;
    let outsider = w.member("Outsider", &elsewhere).await;
    let post = |muid: &str| json!({ "muid": muid });
    t.json("POST", &at("assign-mentor/"), Some(&tok), &post("")).await.assert_bad(NO_MUID);
    t.json("POST", &at("assign-mentor/"), Some(&tok), &post("rs-tmp-w3zd-none")).await.assert_bad(NO_STUDENT);
    t.json("POST", &at("assign-mentor/"), Some(&tok), &post(&outsider.muid)).await.assert_bad(NOT_MEMBER);
    let res = t.json("POST", &at("assign-mentor/"), Some(&tok), &post(&student.muid)).await;
    assert_eq!(res.general(), Some("Student successfully nominated as a Campus Mentor"), "{}", res.json);
    let apps: Vec<Application> = sqlx::query_as(
        "SELECT id, mentor_tier, status, reason, nomination_expires_at, created_at FROM mentor_application
          WHERE user_id = ? AND org_id = ?",
    )
    .bind(&student.id)
    .bind(&college)
    .fetch_all(&t.pool)
    .await
    .unwrap();
    assert_eq!(apps.len(), 1);
    let (id, tier, status, reason, expires, created) = &apps[0];
    assert_eq!((tier.as_str(), status.as_str()), ("CAMPUS_MENTOR", "PENDING"));
    assert_eq!(reason.as_deref(), Some(format!("Nominated by campus lead {}.", lead.id).as_str()));
    assert_eq!(*expires, Some(*created + chrono::Duration::days(14)));
    let profiles: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_mentor WHERE user_id = ? AND is_active = 1")
        .bind(&student.id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(profiles, 1);
    let notes: Vec<(String, String, Option<String>)> =
        sqlx::query_as("SELECT title, description, button FROM notification WHERE user_id = ? AND created_by = ?")
            .bind(&student.id)
            .bind(&lead.id)
            .fetch_all(&t.pool)
            .await
            .unwrap();
    let text = "You have been nominated as a Campus Mentor for W3ZD W3MMN. Awaiting admin approval.";
    assert_eq!(notes, [("Campus Mentor Nomination Received".to_owned(), text.to_owned(), Some("View".to_owned()))]);
    let rows = audits(&t.pool, "CAMPUS_ROLE_GRANT", &lead).await;
    assert_eq!(
        (rows.len(), rows[0].entity_name.as_str(), rows[0].entity_id.as_str()),
        (1, "mentor_application", id.as_str())
    );
    t.json("POST", &at("assign-mentor/"), Some(&tok), &post(&student.muid)).await.assert_bad(ALREADY);
    w.done().await;
}
