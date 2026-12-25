//! Applying, on both mounts (owner ruling Q10): not while suspended, only to
//! a listed posting (W4-COM-8), the strict fields with an `http(s)` resume
//! link, once (two at once leave one, W4-COM-13), never to one's own
//! company, and only when the posting's rules are met.

use axum::http::StatusCode;
use companies::applications::NO_OPEN_JOB;
use companies::applications::apply::{ALREADY, OWN_COMPANY};
use serde_json::{Value, json};

use super::{C, Crew, coded, company, done, fields, job, link, mark, mentor};
use crate::common::{TestApp, adding_accounts, at_once, suspended};

#[tokio::test]
async fn applying_to_a_posting() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "app", 7).await;
    let m = mark("app");
    let owner = &crew.users[0];
    let (id, org) = company(&t.pool, owner, "verified", &m).await;
    link(&t.pool, &id, &crew.users[1], owner, "Accepted").await;
    mentor(&t.pool, &crew.users[2], &org, true).await;
    mentor(&t.pool, &crew.users[3], &org, false).await;
    let open = job(&t.pool, &id, owner, "Active", &format!("{m} open")).await;
    let draft = job(&t.pool, &id, owner, "Draft", &format!("{m} draft")).await;
    let expired = job(&t.pool, &id, owner, "Active", &format!("{m} expired")).await;
    let strict = job(&t.pool, &id, owner, "Active", &format!("{m} strict")).await;
    sqlx::query("UPDATE company_jobs SET expires_at = UTC_TIMESTAMP(6) - INTERVAL 1 MINUTE WHERE id = ?")
        .bind(&expired)
        .execute(&t.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO company_job_rules (id, job_id, rule_type, rule_value, created_at, updated_at)
         VALUES (UUID(), ?, 'min_karma', '1000000', UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(&strict)
    .execute(&t.pool)
    .await
    .unwrap();
    let cv = json!({"resume_link": "https://cv.example.com/me", "cover_letter": "Hello."});
    let apply = |i: usize, j: &str, mount: &str, body: Value| {
        let (t, tok, path) = (&t, crew.tok(i).to_owned(), format!("{C}/jobs/{j}/{mount}/"));
        async move { t.json("POST", &path, Some(&tok), &body).await }
    };
    t.get(&format!("{C}/applications/me/"), Some(crew.tok(6))).await.ok();
    suspended(&t.pool, crew.id(6), true).await;
    coded(&apply(6, &open, "apply", cv.clone()).await, 403, "Suspended accounts cannot apply to jobs.");
    suspended(&t.pool, crew.id(6), false).await;
    for j in [&draft, &expired] {
        coded(&apply(4, j, "apply", cv.clone()).await, 404, NO_OPEN_JOB);
    }
    coded(&apply(4, "no-such-job", "apply", cv.clone()).await, 404, NO_OPEN_JOB);
    let res = apply(4, &open, "apply", json!({"resume_link": "https://cv.example.com/me", "phone": "1"})).await;
    fields(&res, json!({"phone": ["Unknown field."]}));
    let required = "A resume link is required to apply for this job.";
    fields(&apply(4, &open, "apply", json!({"cover_letter": "Hi"})).await, json!({"resume_link": [required]}));
    let res = apply(4, &open, "apply", json!({"resume_link": "ftp://cv.example.com/me"})).await;
    fields(&res, json!({"resume_link": ["Enter a valid URL."]}));
    fields(
        &apply(4, &open, "apply", json!({"resume_link": ""})).await,
        json!({"resume_link": ["This field may not be blank."]}),
    );
    done(&apply(4, &open, "apply", cv.clone()).await, "Application submitted successfully.");
    let (resume, cover, status): (String, String, String) = sqlx::query_as(
        "SELECT resume_link, cover_letter, CAST(status AS CHAR) FROM user_job_application WHERE job_id = ? AND user_id = ?",
    )
    .bind(&open)
    .bind(crew.id(4))
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!((resume.as_str(), cover.as_str(), status.as_str()), ("https://cv.example.com/me", "Hello.", "Pending"));
    fields(&apply(4, &open, "apply", cv.clone()).await, json!({"non_field_errors": [ALREADY]}));
    fields(&apply(4, &open, "applications", cv.clone()).await, json!({"non_field_errors": [ALREADY]}));
    done(&apply(5, &open, "applications", cv.clone()).await, "Application submitted successfully.");
    for i in [0, 1, 2, 3] {
        fields(&apply(i, &open, "apply", cv.clone()).await, json!({"non_field_errors": [OWN_COMPANY]}));
    }
    let unmet = "Insufficient Karma. Minimum 1000000 required.";
    fields(&apply(4, &strict, "apply", cv.clone()).await, json!({"non_field_errors": [unmet]}));
    let tok = crew.tok(6).to_owned();
    let path = format!("{C}/jobs/{open}/apply/");
    // The job row is held, so both requests pass the "already applied" read
    // and meet at the insert's foreign-key check: the unique key decides.
    let mut held = t.pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM company_jobs WHERE id = ? FOR UPDATE").bind(&open).execute(&mut *held).await.unwrap();
    let both = at_once(&t, "POST", &path, vec![(tok.clone(), cv.clone()), (tok, cv.clone())]);
    let release = async move {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        held.rollback().await.unwrap();
    };
    let (mut statuses, ()) = tokio::join!(both, release);
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::BAD_REQUEST], "two at once leave one");
    let mine: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_job_application WHERE job_id = ? AND user_id = ?")
        .bind(&open)
        .bind(crew.id(6))
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(mine, 1);
    crate::projects::assert_405(
        &t,
        Some(crew.tok(4)),
        &[("PUT", format!("{C}/jobs/{open}/apply/")), ("DELETE", format!("{C}/jobs/{open}/applications/"))],
    )
    .await;
    crew.drop(&t.pool).await;
}
