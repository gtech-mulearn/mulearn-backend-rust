//! The public company page and its jobs: verified companies only, each
//! answer kept 60 s and each client limited to 60 a minute (owner ruling
//! Q9, W4-COM-29), the impact summary only when published, and the listed
//! jobs only (active, not expired, W4-COM-8) with `rejection_reason` null
//! (W4-COM-4).

use axum::body::Body;
use axum::http::StatusCode;
use companies::public::NOT_FOUND;
use serde_json::{Value, json};

use super::{C, Crew, application, coded, company, job, mark};
use crate::common::{Res, TestApp, adding_accounts, request};

async fn from(t: &TestApp, path: &str, ip: &str) -> Res {
    t.call(request("GET", path, None).header("x-forwarded-for", ip).body(Body::empty()).unwrap()).await
}

/// 60 answers, then the 61st is throttled; another client is not.
async fn limited(t: &TestApp, path: &str, ip: &str, other: &str) {
    for _ in 0..60 {
        assert_ne!(from(t, path, ip).await.status, StatusCode::TOO_MANY_REQUESTS);
    }
    let res = from(t, path, ip).await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS, "{}", res.json);
    assert!(res.general().unwrap().starts_with("Request was throttled. Expected available in "), "{}", res.json);
    assert_ne!(from(t, path, other).await.status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn the_public_profile() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "pub", 3).await;
    let m = mark("pub");
    let (id, _) = company(&t.pool, &crew.users[0], "verified", &m).await;
    let quiet = format!("{m}q");
    company(&t.pool, &crew.users[1], "verified", &quiet).await;
    let waiting = format!("{m}w");
    let (pending, _) = company(&t.pool, &crew.users[2], "pending", &waiting).await;
    sqlx::query("UPDATE company SET publish_impact_report = 1 WHERE id = ?").bind(&id).execute(&t.pool).await.unwrap();
    let posting = job(&t.pool, &id, &crew.users[0], "Active", &m).await;
    application(&t.pool, &posting, &crew.users[1], "Selected").await;
    sqlx::query(
        "INSERT INTO company_collaboration (id, company_id, collab_type, title, status, target_type, created_by,
                                            updated_by, created_at, updated_at)
         VALUES (UUID(), ?, 'SPONSOR', ?, 'ACCEPTED', 'CAMPUS', ?, ?, UTC_TIMESTAMP(6), UTC_TIMESTAMP(6))",
    )
    .bind(&id)
    .bind(&m)
    .bind(crew.id(0))
    .bind(crew.id(0))
    .execute(&t.pool)
    .await
    .unwrap();
    let page = format!("{C}/profile/public/{m}/");
    let res = t.get(&page, None).await;
    let p = res.ok().clone();
    let keys: Vec<&str> = p.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "id",
            "name",
            "slug",
            "logo",
            "description",
            "short_pitch",
            "industry_sector",
            "website_link",
            "email",
            "location",
            "district_name",
            "state_name",
            "country_name",
            "company_size",
            "linkedin_url",
            "founded_year",
            "remote_policy",
            "culture_text",
            "tech_stack",
            "perks",
            "testimonials",
            "gallery",
            "verified_since",
            "collaboration_summary",
            "impact_summary",
        ]
    );
    assert_eq!(
        p["collaboration_summary"],
        json!({"total_partnerships": 1, "campus_partnerships": 1, "ig_partnerships": 0})
    );
    assert_eq!(
        p["impact_summary"],
        json!({
            "company": {"id": id, "name": m},
            "reach": {"total_learners_touched": 1, "job_applicants": 1, "task_completers": 0, "event_attendees": 0,
                      "session_mentees": 0},
            "quality_signal": {"average_rating": null, "total_ratings": 0, "feedback_average_rating": null,
                               "feedback_count": 0, "session_average_rating": null, "session_rating_count": 0},
            "outcome_signal": {"hires": 1, "karma_distributed": 0},
        })
    );
    let res = t.get(&format!("{C}/profile/public/{quiet}/"), None).await;
    assert_eq!(res.ok()["impact_summary"], Value::Null, "not published");
    let waiting_page = format!("{C}/profile/public/{waiting}/");
    coded(&t.get(&waiting_page, None).await, 404, NOT_FOUND);
    sqlx::query("UPDATE company SET short_pitch = 'Changed', status = 'verified' WHERE id IN (?, ?)")
        .bind(&id)
        .bind(&pending)
        .execute(&t.pool)
        .await
        .unwrap();
    assert_eq!(t.get(&page, None).await.ok(), &p, "kept 60 s");
    coded(&t.get(&waiting_page, None).await, 404, NOT_FOUND);
    let fresh = TestApp::start().await.unwrap();
    assert_eq!(fresh.get(&page, None).await.ok()["short_pitch"], json!("Changed"));
    assert_eq!(fresh.get(&waiting_page, None).await.ok()["name"], json!(waiting));
    limited(&t, &page, "198.51.100.71", "198.51.100.72").await;
    crate::projects::assert_405(&t, None, &[("POST", page.clone()), ("PATCH", page)]).await;
    crew.drop(&t.pool).await;
}

fn ids(res: &Value) -> Vec<String> {
    res["data"].as_array().unwrap().iter().map(|j| j["id"].as_str().unwrap().to_owned()).collect()
}

#[tokio::test]
async fn the_public_job_list() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "pubj", 1).await;
    let m = mark("pubj");
    let (id, _) = company(&t.pool, &crew.users[0], "verified", &m).await;
    let owner = &crew.users[0];
    let listed = job(&t.pool, &id, owner, "Active", &format!("{m} listed")).await;
    let older = job(&t.pool, &id, owner, "Active", &format!("{m} older")).await;
    let expired = job(&t.pool, &id, owner, "Active", &format!("{m} expired")).await;
    let deleted = job(&t.pool, &id, owner, "Active", &format!("{m} deleted")).await;
    job(&t.pool, &id, owner, "Draft", &format!("{m} draft")).await;
    job(&t.pool, &id, owner, "Needs Revision", &format!("{m} revision")).await;
    sqlx::query(
        "UPDATE company_jobs SET rejection_reason = 'An old note', created_at = created_at - INTERVAL 1 DAY
          WHERE id = ?",
    )
    .bind(&older)
    .execute(&t.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE company_jobs SET expires_at = UTC_TIMESTAMP(6) - INTERVAL 1 MINUTE WHERE id = ?")
        .bind(&expired)
        .execute(&t.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE company_jobs SET is_deleted = 1 WHERE id = ?").bind(&deleted).execute(&t.pool).await.unwrap();
    let path = format!("{C}/profile/public/{m}/jobs/");
    let res = t.get(&path, None).await;
    let body = res.ok().clone();
    assert_eq!(ids(&body), [listed.clone(), older.clone()], "listed only, newest first");
    assert_eq!(body["pagination"]["count"], 2);
    for j in body["data"].as_array().unwrap() {
        assert_eq!((&j["rejection_reason"], &j["eligibility"]), (&Value::Null, &Value::Null), "W4-COM-4");
        assert_eq!(j["company_name"], json!(m));
    }
    assert_eq!(ids(t.get(&format!("{path}?search=older"), None).await.ok()), [older.as_str()]);
    assert_eq!(ids(t.get(&format!("{path}?sortBy=title"), None).await.ok()), [listed.clone(), older.clone()]);
    assert_eq!(ids(t.get(&format!("{path}?sortBy=-title"), None).await.ok()), [older.clone(), listed.clone()]);
    let newer = job(&t.pool, &id, owner, "Active", &format!("{m} newer")).await;
    assert_eq!(t.get(&path, None).await.ok(), &body, "kept 60 s per query");
    let res = t.get(&format!("{path}?perPage=10"), None).await;
    assert_eq!(res.ok()["pagination"]["count"], 3, "another query is another answer: {newer}");
    coded(&t.get(&format!("{C}/profile/public/{m}-none/jobs/"), None).await, 404, NOT_FOUND);
    limited(&t, &path, "198.51.100.73", "198.51.100.74").await;
    crate::projects::assert_405(&t, None, &[("POST", path)]).await;
    crew.drop(&t.pool).await;
}
